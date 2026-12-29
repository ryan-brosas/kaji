use super::*;
#[cfg(feature = "deepseek")]
use crate::model::deepseek::Route;
use crate::{
    actions::{Inspector, Ledger, Page, Repository},
    context::for_turn,
    model::{Failure, recorded::Recorded, stream::Terminal},
    session::{
        Change, ContextFold, ContextProjection, DeliveryReport, InspectorGrant, ModelProfile,
        Recall, RecallPage, RecallQuery, RequestFormat, Response, SessionOptions, Target, TurnId,
    },
};
use std::path::PathBuf;

// An unsent projection may be rebuilt once. Keep the selected command
// withdrawable until its exact request is reserved.
#[derive(Default)]
struct Steering {
    selected: Option<CommandId>,
    rebuilt: bool,
}

pub(super) enum Completion {
    PairUnavailable,
    #[cfg(feature = "guest")]
    Yielded(Box<crate::guest::vm::Vm>, Arc<crate::journal::Turn>),
    #[cfg(feature = "guest")]
    Guest(Vec<(crate::guest::execute::Advance, Ledger)>),
    Prepared(ContextProjection, Ledger),
    Tool(Page, Ledger),
    ReadSlot(String, Page, Ledger),
    Duplicates(crate::inspector::Duplicates, Ledger),
    Failure(String, Ledger),
    Model(Result<Terminal, Failure>),
}

// The owner runs one effect at a time. Paired reads must drain even after
// cancellation, before another owner can acquire the journal.
#[derive(Default)]
pub(super) struct Work {
    tasks: JoinSet<Completion>,
    first: Option<oneshot::Receiver<Completion>>,
    pair: Option<std::pin::Pin<Box<dyn Future<Output = Option<Completion>> + Send>>>,
}

impl Work {
    async fn next(&mut self) -> Option<Completion> {
        if let Some(pair) = &mut self.pair {
            let result = if let Some(first) = &mut self.first {
                tokio::select! {
                    biased;
                    result = &mut *pair => result,
                    early = first => {
                        self.first = None;
                        if let Ok(receipt) = early {
                            return Some(receipt);
                        }
                        pair.await
                    }
                }
            } else {
                pair.await
            };
            // Both can be ready after a command. The final snapshot already
            // includes the first lane, so consume the earlier receipt first.
            if let Some(mut first) = self.first.take()
                && let Ok(receipt) = first.try_recv()
            {
                self.pair = Some(Box::pin(std::future::ready(result)));
                return Some(receipt);
            }
            self.pair = None;
            return result;
        }
        self.tasks.join_next().await?.ok()
    }

    pub(super) async fn shutdown(&mut self) -> Vec<Completion> {
        self.tasks.abort_all();
        let mut drained = Vec::new();
        while self.pair.is_some() || !self.tasks.is_empty() {
            drained.extend(self.next().await);
        }
        drained
    }
}

fn spawn_pair(
    task: impl FnOnce() + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    #[cfg(all(test, target_os = "linux"))]
    if std::env::var_os("KAJI_TEST_DENY_PAIR").is_some() {
        return Err(std::io::ErrorKind::WouldBlock.into());
    }
    std::thread::Builder::new()
        .name("kaji-pair".into())
        .spawn(task)
}

async fn paired_read(
    cancel: CancellationToken,
    prepare: impl FnOnce() -> Completion + Send + 'static,
) -> Option<Completion> {
    // Reserve capacity before starting the coordinator and its two scoped
    // workers. Leave the host blocking pool free for other owners' reads.
    static PAIRS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let _permit = tokio::select! {
        biased;
        _ = cancel.cancelled() => return None,
        permit = PAIRS.acquire() => permit.ok()?,
    };
    let (send, receive) = oneshot::channel();
    let Ok(worker) = spawn_pair(move || {
        let _ = send.send(prepare());
    }) else {
        return Some(Completion::PairUnavailable);
    };
    let result = receive.await.ok();
    tokio::task::spawn_blocking(move || worker.join())
        .await
        .ok()?
        .ok()?;
    result
}

impl Session {
    /// Run a trusted recorded non-thinking profile. An optional private state
    /// directory outside the repository enables fenced recovery.
    pub async fn recorded(
        root: PathBuf,
        allowed: Vec<String>,
        responses: Vec<Response>,
        state: Option<PathBuf>,
    ) -> Result<Self, Error> {
        let bound = Self::bind(
            root,
            allowed,
            ModelProfile::Recorded(responses),
            state.clone(),
            true,
            Default::default(),
        )
        .await?;
        Self::workspace(bound, state, None, false).await
    }

    /// Open a new session or recover the specified incarnation without sending.
    pub async fn open(options: impl Into<SessionOptions>) -> Result<Self, Error> {
        let SessionOptions { options, grants } = options.into();
        if options.pause_after_tool {
            let supported = match &options.profile {
                ModelProfile::Recorded(_) | ModelProfile::Fixture { .. } => true,
                #[cfg(feature = "deepseek")]
                ModelProfile::Zro(_) => true,
                #[cfg(feature = "deepseek")]
                ModelProfile::DeepSeek(_) => false,
            };
            if !matches!(options.target, Target::New) || !supported {
                return Err(Error::Denied);
            }
        }
        let bound = Self::bind(
            options.root,
            options.allowed,
            options.profile,
            Some(options.state_dir.clone()),
            options.allow_directories,
            grants,
        )
        .await?;
        Self::workspace(
            bound,
            Some(options.state_dir),
            Some(options.target),
            options.pause_after_tool,
        )
        .await
    }

    /// Check a resident owner's session, repository, grants and model binding
    /// without taking the writer lock, migrating state or submitting work.
    #[cfg(feature = "daemon")]
    pub async fn check_binding(options: crate::session::OpenOptions) -> Result<(), Error> {
        let Target::Existing(id) = options.target else {
            return Err(Error::Denied);
        };
        let (_, binding, _) = Self::bind(
            options.root,
            options.allowed,
            options.profile,
            Some(options.state_dir.clone()),
            options.allow_directories,
            Default::default(),
        )
        .await?;
        Writer::view(options.state_dir, id, Some(binding), None, |_| Ok(())).await
    }

    /// Load a snapshot without activating a workspace, model, or writer.
    pub async fn inspect(dir: PathBuf, id: SessionId) -> Result<Snapshot, Error> {
        Writer::view(dir, id, None, None, |journal| Ok(journal.snapshot())).await
    }

    /// Look up an admission without opening a workspace, model or writer.
    /// Absence applies only to the committed prefix read by this call.
    pub async fn receipt(
        dir: PathBuf,
        id: SessionId,
        command: CommandId,
    ) -> Result<Option<Receipt>, Error> {
        Writer::view(dir, id, None, None, move |journal| {
            Ok(journal.receipt(command))
        })
        .await
    }

    /// Read the snapshot and the admission that most recently started or
    /// resumed execution together. A promoted follow-up retains its original
    /// turnless receipt. Only an idle session has no execution receipt.
    pub async fn reconnect(
        dir: PathBuf,
        id: SessionId,
    ) -> Result<(Snapshot, Option<Receipt>), Error> {
        Writer::view(dir, id, None, None, |journal| {
            Ok((journal.snapshot(), journal.execution_receipt()))
        })
        .await
    }

    /// Replay the retained session from its origin and compare with checkpoint
    /// recovery. Never starts an owner, reopens files or resends a request.
    pub async fn verify(
        dir: PathBuf,
        id: SessionId,
    ) -> Result<crate::session::Verification, Error> {
        Writer::verified(dir, id, |summary, _| Ok(summary)).await
    }

    /// Validate up to 256 observed event cursors against a single verified
    /// snapshot. Pass the cursors in delivery order, including redeliveries
    /// after reconnect. An invalid cursor invalidates the entire report.
    pub async fn deliveries(
        dir: PathBuf,
        id: SessionId,
        observed: Vec<Cursor>,
    ) -> Result<DeliveryReport, Error> {
        if observed.len() > 256 {
            return Err(Error::Denied);
        }
        Writer::verified(dir, id, move |_, journal| journal.deliveries(&observed)).await
    }

    /// Export structural JSON for at most 256 events after an exclusive
    /// cursor through an inclusive cursor. Both default to the full range.
    /// Verifies one complete snapshot before projecting. The output omits
    /// payloads and identifiers but still reveals activity and ordering.
    pub async fn trace_json(
        dir: PathBuf,
        id: SessionId,
        after: Option<Cursor>,
        through: Option<Cursor>,
    ) -> Result<Vec<u8>, Error> {
        Writer::verified(dir, id, move |_, journal| {
            journal.trace_json(after.as_ref(), through.as_ref())
        })
        .await
    }

    /// Read up to 32 structural events immediately after a cursor from one
    /// verified snapshot. Returns `None` at the head. Continue from `through`.
    /// The `older` cursor is the input cursor unless it is the origin.
    /// JSON is limited to 64 KiB and omits payloads and identifiers.
    /// Keep the cursors private to the host. An invalid cursor returns
    /// [`Error::ExpiredCursor`]. An event too large to fit returns [`Error::Denied`].
    pub async fn trace_updates(
        dir: PathBuf,
        id: SessionId,
        after: Cursor,
    ) -> Result<Option<crate::session::TracePage>, Error> {
        Writer::verified(dir, id, move |_, journal| journal.trace_updates(&after)).await
    }

    /// Export the newest bounded structural trace through an inclusive cursor,
    /// or through the current head when omitted. One complete snapshot is
    /// verified before paging. Keep the returned cursors private to the host.
    /// Pages reserve space for the head flag to change after an append.
    /// An event that cannot fit on its own is denied.
    pub async fn trace_page(
        dir: PathBuf,
        id: SessionId,
        through: Option<Cursor>,
    ) -> Result<crate::session::TracePage, Error> {
        Writer::verified(dir, id, move |_, journal| {
            journal.trace_page(through.as_ref())
        })
        .await
    }

    /// Capture and verify a private SQLite snapshot, including committed WAL
    /// entries. The destination must be new and on operator-protected storage.
    /// A successful copy is for diagnosis only and cannot start an owner.
    pub async fn backup(
        dir: PathBuf,
        id: SessionId,
        destination: PathBuf,
    ) -> Result<crate::session::Backup, Error> {
        #[cfg(target_os = "linux")]
        return Writer::backup(dir, id, Some(destination)).await;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (dir, id, destination);
            Err(Error::Denied)
        }
    }

    /// Audit a diagnostic copy without access to the original session.
    /// Compare the returned digest and cursor against an independent record.
    pub async fn verify_backup(
        dir: PathBuf,
        id: SessionId,
    ) -> Result<crate::session::Backup, Error> {
        #[cfg(target_os = "linux")]
        return Writer::backup(dir, id, None).await;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (dir, id);
            Err(Error::Denied)
        }
    }

    /// Compare a Linux diagnostic backup with a snapshot of the live journal.
    /// Every saved commit must match the live prefix byte for byte. The live
    /// head may advance immediately. This never acquires writer authority.
    pub async fn compare_backup(
        backup: PathBuf,
        id: SessionId,
        live: PathBuf,
    ) -> Result<crate::session::BackupComparison, Error> {
        #[cfg(target_os = "linux")]
        return Writer::compare_backup(backup, id, live).await;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (backup, id, live);
            Err(Error::Denied)
        }
    }

    /// Read one page from a fully verified Linux diagnostic backup.
    ///
    /// Pass the backup directory, the original session ID and an optional
    /// exclusive cursor. This never activates an owner or follows the live
    /// journal. The page can contain private prompts and source excerpts.
    pub async fn backup_history(
        dir: PathBuf,
        id: SessionId,
        after: Option<Cursor>,
    ) -> Result<crate::session::HistoryPage, Error> {
        #[cfg(target_os = "linux")]
        return Writer::backup_history(dir, id, after).await;
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (dir, id, after);
            Err(Error::Denied)
        }
    }

    /// Inspect the outstanding model reservation in one fully verified
    /// snapshot. Does not activate an owner, contact a provider or authorize
    /// another send. The returned position can become stale immediately.
    pub async fn outstanding(
        dir: PathBuf,
        id: SessionId,
    ) -> Result<crate::session::AttemptView, Error> {
        Writer::verified(dir, id, |summary, journal| {
            Ok(crate::session::AttemptView {
                revision: summary.revision,
                cursor: summary.cursor,
                outstanding: journal.outstanding()?,
            })
        })
        .await
    }

    /// Check the binding and show the cost of replacing an uncertain request.
    /// Does not take ownership, use provider credentials or send a request.
    pub async fn review_replacement(
        options: impl Into<SessionOptions>,
    ) -> Result<crate::session::ReplacementReview, Error> {
        let SessionOptions { options, grants } = options.into();
        let Target::Existing(id) = options.target else {
            return Err(Error::Denied);
        };
        let (_, binding, model) = Self::bind(
            options.root,
            options.allowed,
            options.profile,
            Some(options.state_dir.clone()),
            options.allow_directories,
            grants,
        )
        .await?;
        Writer::view(options.state_dir, id, Some(binding), None, move |journal| {
            let attempt = journal
                .outstanding()?
                .filter(|a| a.reconciliation_required)
                .ok_or(Error::Conflict)?;
            let view = journal.snapshot();
            let (bound, remaining) = model.budget_after(attempt.attempt).ok_or(Error::Conflict)?;
            let remaining_attempts =
                crate::journal::Turn::MAX_ATTEMPTS.saturating_sub(journal.turn.attempts);
            Ok(crate::session::ReplacementReview {
                revision: view.revision,
                cursor: view.cursor,
                turn: attempt.turn,
                attempt: attempt.attempt,
                route: model.label(),
                guest: model.guest(),
                remaining_attempts,
                http_429: attempt.http_429,
                request_bound_microusd: bound,
                remaining_microusd: remaining,
            })
        })
        .await
    }

    /// Sum recorded token counts across all turns and branches in a single
    /// read-only journal view. Never resumes a turn or accesses a provider.
    pub async fn usage(dir: PathBuf, id: SessionId) -> Result<crate::session::UsageSummary, Error> {
        Writer::view(dir, id, None, None, |journal| journal.usage()).await
    }

    /// Attach operator-reviewed counts without recovering or starting an owner.
    /// The caller must independently verify the report and its attribution.
    /// This never authorizes a retry or changes the amount reserved.
    pub async fn record_usage(
        options: impl Into<SessionOptions>,
        id: CommandId,
        report: crate::session::ReviewedUsage,
    ) -> Result<Receipt, Error> {
        let SessionOptions { options, grants } = options.into();
        if !matches!(options.target, Target::Existing(_)) || options.pause_after_tool {
            return Err(Error::Denied);
        }
        let (_, binding, _) = Self::bind(
            options.root,
            options.allowed,
            options.profile,
            Some(options.state_dir.clone()),
            options.allow_directories,
            grants,
        )
        .await?;
        let (writer, mut journal) =
            Writer::acquire(options.state_dir, binding, Some(options.target)).await?;
        let command = Command::RecordUsage(report);
        let result = if let Some(receipt) = journal.lookup(id, &command) {
            receipt
        } else if journal.needs_hold() {
            Err(Error::Busy)
        } else {
            writer
                .append(&mut journal, Mutation::Submit(id, command))
                .await
                .and_then(|receipt| receipt.ok_or(Error::Unconfirmed))
        };
        writer.close().await?;
        result
    }

    /// Inspect both queues at one committed revision without opening the
    /// workspace, admitting input, or activating a model.
    pub async fn pending_inputs(
        dir: PathBuf,
        id: SessionId,
    ) -> Result<crate::session::PendingInputs, Error> {
        Writer::view(dir, id, None, None, |journal| Ok(journal.pending_inputs())).await
    }

    /// Read up to 32 committed events in order, starting after an optional
    /// cursor. This uses the same private, read-only store as [Self::inspect].
    /// It never opens a workspace, dispatches a tool or resumes a turn.
    pub async fn history(
        dir: PathBuf,
        id: SessionId,
        after: Option<Cursor>,
    ) -> Result<crate::session::HistoryPage, Error> {
        Writer::view(dir, id, None, None, move |journal| {
            journal.history(after.as_ref())
        })
        .await
    }

    /// Rebuild the active turn's private context without reserving or sending
    /// a model request. Supply the original profile, grants and Existing ID.
    /// With a fold, return the full original projection or fail if the cut,
    /// permissions or evidence changed, or if it exceeds the new budget.
    /// The host budget is 1 to 262,144 bytes. Provider formatting and
    /// optional navigation hints are excluded. This never raises a live limit.
    pub async fn context(
        options: impl Into<SessionOptions>,
        max_bytes: usize,
        expand: Option<ContextFold>,
    ) -> Result<ContextProjection, Error> {
        Self::project_context(options, None, max_bytes, expand).await
    }

    /// Rebuild the context used for a completed answer, including applied
    /// steering, under the same binding and evidence checks as [Self::context].
    /// The cursor must identify the answer event, even if a queued follow-up
    /// started at the same revision. Never resumes the selected or latest turn.
    pub async fn context_at(
        options: impl Into<SessionOptions>,
        answer: Cursor,
        max_bytes: usize,
        expand: Option<ContextFold>,
    ) -> Result<ContextProjection, Error> {
        Self::project_context(options, Some(answer), max_bytes, expand).await
    }

    /// Preview one complete turn's provider-visible input without advancing it.
    /// As with context_at, a cursor selects a completed answer. None uses
    /// the active turn. Fail if the encoded input would exceed max_bytes.
    /// The bytes include untrusted tool output and must be kept private.
    pub async fn preview_request(
        options: impl Into<SessionOptions>,
        answer: Option<Cursor>,
        format: RequestFormat,
        max_bytes: usize,
    ) -> Result<Vec<u8>, Error> {
        if !(1..=256 * 1024).contains(&max_bytes) {
            return Err(Error::Denied);
        }
        Self::read_context(options, answer, move |journal, _, prompt, guest, grant| {
            crate::context::preview(
                &journal.input_turn(),
                prompt,
                guest,
                grant,
                format,
                max_bytes,
            )
            .map_err(|_| Error::Conflict)
        })
        .await
    }

    /// Read one omitted exchange, numbered from one in chronological order.
    /// Returns the assistant call and all replies as a bounded private JSON
    /// array. The answer cursor selects the original turn when inspecting history.
    pub async fn context_exchange(
        options: impl Into<SessionOptions>,
        answer: Option<Cursor>,
        fold: ContextFold,
        exchange: usize,
        max_bytes: usize,
    ) -> Result<Vec<u8>, Error> {
        if !(1..=256 * 1024).contains(&max_bytes) || !(1..=fold.exchanges).contains(&exchange) {
            return Err(Error::Denied);
        }
        Self::read_context(options, answer, move |journal, owner, prompt, _, _| {
            let turn = &journal.turn;
            if turn
                .fold(owner, prompt, fold.exchanges)
                .map_err(|_| Error::Conflict)?
                != fold
            {
                return Err(Error::Conflict);
            }
            turn.exchange(exchange - 1)?
                .render(max_bytes)
                .map_err(|_| Error::Conflict)
        })
        .await
    }

    async fn project_context(
        options: impl Into<SessionOptions>,
        answer: Option<Cursor>,
        max_bytes: usize,
        expand: Option<ContextFold>,
    ) -> Result<ContextProjection, Error> {
        if !(1..=256 * 1024).contains(&max_bytes) {
            return Err(Error::Denied);
        }
        Self::read_context(
            options,
            answer,
            move |journal, owner, prompt, guest, grant| {
                for_turn(
                    owner,
                    &journal.input_turn(),
                    prompt,
                    guest,
                    max_bytes,
                    expand.as_ref(),
                    grant,
                )
                .map_err(|_| Error::Conflict)
            },
        )
        .await
    }

    /// Search returned file reads from the active turn, even those omitted
    /// from the model request. Match a nonblank literal up to 128 UTF-8 bytes.
    /// Each page or follow reopens the original binding and validates the
    /// entire turn. An old link fails after the head or query changes.
    pub async fn recall(
        options: impl Into<SessionOptions>,
        query: &str,
        action: Recall,
    ) -> Result<RecallPage, Error> {
        Self::recall_at(options, None, query, action).await
    }

    /// Search or follow within one completed answer's input. Pass the same
    /// answer cursor for every page. None selects the active turn.
    pub async fn recall_at(
        options: impl Into<SessionOptions>,
        answer: Option<Cursor>,
        query: &str,
        action: Recall,
    ) -> Result<RecallPage, Error> {
        Self::recall_matching(options, answer, RecallQuery::Literal(query), action).await
    }

    /// Search or follow returned reads with one matching rule. Keep the same
    /// query text, rule and answer selection on subsequent pages and follows.
    pub async fn recall_matching(
        options: impl Into<SessionOptions>,
        answer: Option<Cursor>,
        query: RecallQuery<'_>,
        action: Recall,
    ) -> Result<RecallPage, Error> {
        let matcher = action.validate(query)?;
        Self::read_context(options, answer.clone(), move |journal, owner, _, _, _| {
            action.read(owner, journal, &matcher, answer.as_ref())
        })
        .await
    }

    /// Read part of one matching read. The offset and optional next offset
    /// count UTF-8 bytes from the start of that read. The hit keeps absolute
    /// file coordinates. The budget (1–8,192 bytes) must fit one character.
    pub async fn recall_slice(
        options: impl Into<SessionOptions>,
        answer: Option<Cursor>,
        query: &str,
        link: &str,
        offset: usize,
        max_bytes: usize,
    ) -> Result<(RecallPage, Option<usize>), Error> {
        Self::recall_slice_matching(
            options,
            answer,
            RecallQuery::Literal(query),
            link,
            offset,
            max_bytes,
        )
        .await
    }

    /// Read a byte slice using the matching rule that produced the link.
    pub async fn recall_slice_matching(
        options: impl Into<SessionOptions>,
        answer: Option<Cursor>,
        query: RecallQuery<'_>,
        link: &str,
        offset: usize,
        max_bytes: usize,
    ) -> Result<(RecallPage, Option<usize>), Error> {
        if !(1..=8192).contains(&max_bytes) || offset >= 8192 {
            return Err(Error::Denied);
        }
        if link.len() != 64 {
            return Err(Error::ExpiredCursor);
        }
        // Follow revalidates the turn and returns at most one bounded read.
        let follow = Recall::Follow {
            link: link.to_owned(),
            max_bytes: 8192,
        };
        let mut page = Self::recall_matching(options, answer, query, follow).await?;
        let [hit] = page.hits.as_mut_slice() else {
            return Err(Error::Conflict);
        };
        let next = hit.slice(offset, max_bytes)?;
        Ok((page, next))
    }

    async fn read_context<T: Send + 'static>(
        options: impl Into<SessionOptions>,
        answer: Option<Cursor>,
        read: impl FnOnce(
            &Journal,
            (SessionId, TurnId),
            &str,
            bool,
            &crate::inspector::Grants,
        ) -> Result<T, Error>
        + Send
        + 'static,
    ) -> Result<T, Error> {
        let SessionOptions { options, grants } = options.into();
        let Target::Existing(id) = options.target else {
            return Err(Error::Denied);
        };
        let (mut inspector, binding, model) = Self::bind(
            options.root,
            options.allowed,
            options.profile,
            Some(options.state_dir.clone()),
            options.allow_directories,
            grants,
        )
        .await?;
        let guest = model.guest();
        Writer::view(
            options.state_dir,
            id,
            Some(binding),
            answer,
            move |journal| {
                let (turn, prompt) = journal.context()?;
                inspector
                    .restore(journal.turn.ledger.clone())
                    .map_err(|_| Error::Denied)?;
                inspector
                    .revalidate(journal.turn.pages())
                    .map_err(|_| Error::Denied)?;
                if let Some(grant) = &inspector.grants.inspector {
                    grant.trace()?;
                }
                read(journal, (id, turn), prompt, guest, &inspector.grants)
            },
        )
        .await
    }

    /// Check an exact-file repository profile without opening a journal,
    /// running an action, fetching credentials or sending a model request.
    pub async fn explain_tool(
        root: PathBuf,
        allowed: Vec<String>,
        profile: ModelProfile,
        name: &str,
    ) -> Result<crate::session::ToolExplanation, Error> {
        let tool = crate::actions::CATALOG
            .into_iter()
            .chain(["fabric_exec"])
            .find(|&known| known == name)
            .ok_or(Error::Denied)?;
        let (_, _, model) =
            Self::bind(root, allowed, profile, None, false, Default::default()).await?;
        let guest = model.guest();
        let entry = if guest { "fabric_exec" } else { tool };
        let catalog = crate::context::initial_catalog(guest).map_err(|_| Error::Denied)?;
        let declared = catalog.iter().any(|item| item["function"]["name"] == entry);
        Ok(crate::session::ToolExplanation {
            model: model.label(),
            guest,
            tool,
            model_tool: declared.then_some(entry),
        })
    }

    async fn bind(
        root: PathBuf,
        allowed: Vec<String>,
        profile: ModelProfile,
        state: Option<PathBuf>,
        allow_directories: bool,
        grants: crate::inspector::Grants,
    ) -> Result<(Inspector, String, Arc<dyn crate::model::Model>), Error> {
        let (script, model): (Vec<u8>, Arc<dyn crate::model::Model>) = match profile {
            ModelProfile::Fixture {
                responses,
                excerpts,
            } => {
                if excerpts.is_empty() {
                    return Err(Error::Denied);
                }
                (
                    serde_json::to_vec(&(&responses, &excerpts)).map_err(|_| Error::Denied)?,
                    Arc::new(Recorded(responses, excerpts)),
                )
            }
            ModelProfile::Recorded(responses) => (
                serde_json::to_vec(&responses).map_err(|_| Error::Denied)?,
                Arc::new(Recorded(responses, Vec::new())),
            ),
            #[cfg(feature = "deepseek")]
            ModelProfile::DeepSeek(options) => {
                Route::Native.bind(options, grants.inspector.as_ref())?
            }
            #[cfg(feature = "deepseek")]
            ModelProfile::Zro(options) => Route::Zro.bind(options, grants.inspector.as_ref())?,
        };
        #[cfg(all(feature = "guest", feature = "deepseek", target_os = "linux"))]
        if grants.catalog.is_some() && !model.guest() {
            return Err(Error::Denied);
        }
        if model.guest() && !cfg!(feature = "guest") {
            return Err(Error::Denied);
        }
        let (inspector, binding) = tokio::task::spawn_blocking({
            move || {
                let mut digest = blake3::Hasher::new_derive_key("kaji recorded profile v1");
                let mut inspector = Inspector::open_bound(
                    &root,
                    allowed,
                    state.as_deref(),
                    allow_directories,
                    &mut digest,
                )
                .map_err(|_| Error::Denied)?;
                digest.update(&script);
                if let Some(grant) = &grants.inspector {
                    digest.update(b"\0inspector-v1:");
                    digest.update(grant.trace()?.as_bytes());
                }
                #[cfg(all(feature = "guest", feature = "deepseek", target_os = "linux"))]
                if let Some(catalog) = &grants.catalog {
                    digest.update(b"\0discovery-v1:");
                    digest.update(catalog.digest().as_bytes());
                }
                inspector.grants = grants;
                Ok::<_, Error>((
                    inspector.for_model(),
                    digest.finalize().to_hex().to_string(),
                ))
            }
        })
        .await
        .map_err(|_| Error::Closed)??;

        Ok((inspector, binding, model))
    }

    async fn workspace(
        (inspector, binding, model): (Inspector, String, Arc<dyn crate::model::Model>),
        state: Option<PathBuf>,
        target: Option<Target>,
        pause_after_tool: bool,
    ) -> Result<Self, Error> {
        let workspace = Arc::new(Repository(Mutex::new(inspector)));
        let mut profile = Profile::new(workspace.clone(), model);
        profile.pause_after_tool = pause_after_tool;
        let Some(dir) = state else {
            return Self::start(profile).await;
        };
        let profile = profile.resolve().map_err(|_| Error::Denied)?;
        let (writer, mut journal) = Writer::acquire(dir, binding, target).await?;
        if journal.needs_hold() {
            writer.append(&mut journal, Mutation::Recover).await?;
        }
        workspace
            .0
            .lock()
            .map_err(|_| Error::Denied)?
            .restore(journal.turn.ledger.clone())
            .map_err(|_| Error::Denied)?;
        Self::launch(profile, journal.clone(), Some((writer, journal))).await
    }
}

#[cfg(feature = "guest")]
fn guest_slice(
    inspector: &mut Inspector,
    turn: &Arc<crate::journal::Turn>,
    mut vm: Box<crate::guest::vm::Vm>,
) -> Completion {
    let image = turn.pending().and_then(|call| call.image.as_deref());
    match crate::guest::execute::run_slice(
        &mut vm,
        inspector,
        turn.guest.as_ref(),
        image,
        &mut None,
    ) {
        Ok(None) => Completion::Yielded(vm, Arc::clone(turn)),
        Ok(Some(changes)) => Completion::Guest(changes),
        Err(code) => Completion::Failure(code.into(), inspector.ledger()),
    }
}

fn prepare(
    inspector: &mut Inspector,
    turn: &Arc<crate::journal::Turn>,
    prompt: &str,
    model: &dyn crate::model::Model,
    owner: (SessionId, TurnId),
    first: Option<oneshot::Sender<Completion>>,
) -> Completion {
    if inspector
        .grants
        .inspector
        .as_ref()
        .is_some_and(|g| g.trace().is_err())
    {
        return Completion::Failure("evidence_revoked".into(), inspector.ledger());
    }
    if let Some(send) = first
        && let Some(pair) = turn.read_pair()
    {
        let args = pair
            .each_ref()
            .map(|call| (call.wire_id.as_str(), call.arguments.as_str()));
        let result = inspector.direct_reads(args, |index, page, ledger| {
            let _ = send.send(Completion::ReadSlot(
                pair[index].wire_id.clone(),
                page,
                ledger,
            ));
        });
        return match result {
            Ok((index, page)) => {
                Completion::ReadSlot(pair[index].wire_id.clone(), page, inspector.ledger())
            }
            Err(e) => Completion::Failure(format!("workspace_{e:?}"), inspector.ledger()),
        };
    }
    if let Some(call) = turn.pending() {
        if call.name == "duplicates" {
            return match inspector.duplicates(&call.arguments) {
                Ok(report) => Completion::Duplicates(report, inspector.ledger()),
                Err(_) => Completion::Failure("inspector_denied".into(), inspector.ledger()),
            };
        }
        #[cfg(feature = "guest")]
        if call.name == "fabric_exec" {
            return match crate::guest::execute::start(
                inspector,
                &call.arguments,
                &format!(
                    "{}:{}:{}:{}",
                    owner.0,
                    owner.1,
                    turn.batches.len(),
                    call.wire_id
                ),
                turn.guest.as_ref(),
                call.image.as_deref(),
            ) {
                Ok(vm) => guest_slice(inspector, turn, Box::new(vm)),
                Err(code) => Completion::Failure(code.into(), inspector.ledger()),
            };
        }
        #[cfg(all(test, target_os = "linux"))]
        super::restart_tests::trace(&call.wire_id);
        return match inspector.execute(&call.name, &call.arguments) {
            Ok(page) => Completion::Tool(page, inspector.ledger()),
            Err(e) => Completion::Failure(format!("workspace_{e:?}"), inspector.ledger()),
        };
    }
    if turn.attempts >= crate::journal::Turn::MAX_ATTEMPTS {
        return Completion::Failure("attempt_limit".into(), inspector.ledger());
    }
    if inspector.revalidate(turn.pages()).is_err() {
        return Completion::Failure("evidence_revoked".into(), inspector.ledger());
    }
    let limit = 6912;
    #[cfg(feature = "deepseek")]
    let limit = if model.rust_outline() && !turn.batches.is_empty() {
        crate::context::outline::PROJECTION_LIMIT
    } else {
        limit
    };
    let input = for_turn(
        owner,
        turn,
        prompt,
        model.guest(),
        limit,
        None,
        &inspector.grants,
    );
    #[cfg(feature = "deepseek")]
    let input = input.and_then(|mut view| {
        if model.rust_outline() && !turn.batches.is_empty() {
            view.input = crate::context::outline::annotate(inspector, view.input, prompt)?;
        }
        Ok(view)
    });
    match input {
        Ok(view) => Completion::Prepared(view, inspector.ledger()),
        Err(code) => Completion::Failure(code.into(), inspector.ledger()),
    }
}

impl Owner {
    fn send(
        &mut self,
        tasks: &mut JoinSet<Completion>,
        turn: TurnId,
        attempt: u64,
        prompt: String,
        input: Vec<u8>,
    ) {
        #[cfg(all(test, target_os = "linux"))]
        super::restart_tests::dispatch_started();
        let model = self.services.model.clone();
        let request = Request {
            turn,
            attempt,
            prompt,
            input,
            exchange: self.journal.borrow().turn.batches.len(),
            target: self.services.workspace.target().to_owned(),
            previews: self.previews.clone(),
            observed_usage: Default::default(),
            #[cfg(feature = "deepseek")]
            response_start: {
                let (tx, rx) = oneshot::channel();
                self.response_start = Some(rx);
                Some(tx)
            },
        };
        self.observed = Some((turn, request.observed_usage.clone()));
        tasks.spawn(async move {
            #[cfg(all(test, target_os = "linux"))]
            super::restart_tests::trace(&format!("send-{}", request.attempt));
            #[cfg(all(test, target_os = "linux"))]
            super::streaming_tests::sent(&request.input);
            Completion::Model(model.run(request).await)
        });
    }

    fn admit_batch(&self, turn: TurnId, mut terminal: Terminal) -> Mutation {
        let journal = self.journal.borrow();
        let Ok(trace) = self
            .services
            .grants
            .inspector
            .as_ref()
            .map(InspectorGrant::trace)
            .transpose()
        else {
            return Mutation::RejectBatch(turn, terminal.usage, None);
        };
        // A failed call cannot become a successful unsupported answer.
        if terminal.calls.is_empty()
            && journal.turn.repairs_left() < 2
            && !journal.turn.has_answer_evidence()
        {
            return Mutation::RejectBatch(turn, terminal.usage, None);
        }
        let rejection = |terminal: Terminal, diagnostic| {
            if journal.is_stopping()
                || journal.turn.attempts >= crate::journal::Turn::MAX_ATTEMPTS
                || journal.turn.repairs_left() == 0
                || !self
                    .services
                    .model
                    .allows_correction(journal.turn.batches.len() + 1)
            {
                return Mutation::RejectBatch(turn, terminal.usage, diagnostic);
            }
            #[cfg(feature = "guest")]
            let terminal = {
                let mut terminal = terminal;
                for call in &mut terminal.calls {
                    call.image = None;
                }
                terminal
            };
            Mutation::Feedback(turn, terminal, diagnostic)
        };
        #[cfg(feature = "guest")]
        let Ok(mut repeats) = journal.turn.repeats() else {
            return Mutation::RejectBatch(turn, terminal.usage, None);
        };
        // Finish admission before offering a correction. A terminal failure
        // in any sibling rules out another send regardless of call order.
        let mut correction = None;
        for call in &mut terminal.calls {
            #[cfg(feature = "guest")]
            if repeats.observe(&call.name, &call.arguments).is_err() {
                return Mutation::RejectBatch(turn, terminal.usage, None);
            }
            #[cfg(feature = "guest")]
            if call.name == "fabric_exec" {
                if repeats.blocked() {
                    return Mutation::RejectBatch(
                        turn,
                        terminal.usage,
                        Some(crate::session::Diagnostic {
                            code: "repeat_limit".into(),
                            start: 0,
                            end: 0,
                            expected: "new program or inputs".into(),
                            hint:
                                "The sixth consecutive identical call was blocked before dispatch."
                                    .into(),
                        }),
                    );
                }
                match crate::guest::validate_for(&call.arguments, &self.services.grants) {
                    Ok(image) => call.image = Some(Box::new(image)),
                    Err(Some(diagnostic))
                        if !matches!(
                            diagnostic.code.as_str(),
                            "A002" | "L001" | "L002" | "N003" | "T008" | "V001"
                        ) =>
                    {
                        correction.get_or_insert(Some(diagnostic));
                    }
                    Err(diagnostic) => {
                        return Mutation::RejectBatch(turn, terminal.usage, diagnostic);
                    }
                }
                continue;
            }
            if call.name == "duplicates" {
                if trace.is_none()
                    || crate::inspector::argument(&call.arguments).as_deref() != trace
                {
                    return Mutation::RejectBatch(turn, terminal.usage, None);
                }
                continue;
            }
            if journal
                .turn
                .ledger
                .validate(&call.name, &call.arguments)
                .is_err()
            {
                correction.get_or_insert(None);
            }
        }
        match correction {
            Some(diagnostic) => rejection(terminal, diagnostic),
            None => Mutation::Terminal(turn, terminal),
        }
    }
    async fn complete(
        &mut self,
        turn: TurnId,
        result: Option<Completion>,
        tools: bool,
        steering: &mut Steering,
    ) -> Result<Option<(String, Vec<u8>)>, Error> {
        let plan = std::mem::take(steering);
        if result.is_some() {
            // Normal completions carry their own usage and settlement decision.
            self.observed = None;
        }
        let mutation = match result {
            Some(Completion::PairUnavailable) => {
                // No worker was started. Keep the committed costs and queued
                // reads intact so only an explicit resume can try them again.
                let ledger = self.journal.borrow().turn.ledger.clone();
                Mutation::Failed(turn, "workspace_unavailable".into(), ledger)
            }
            #[cfg(feature = "guest")]
            Some(Completion::Guest(changes)) => {
                for (advance, ledger) in changes {
                    self.commit(Mutation::Guest(turn, advance, ledger)).await?;
                }
                return Ok(None);
            }
            #[cfg(feature = "guest")]
            None if self.journal.borrow().is_stopping()
                && self
                    .journal
                    .borrow()
                    .turn
                    .pending()
                    .is_some_and(|call| call.name == "fabric_exec") =>
            {
                // A stop can arrive at a yield or cancel the queued slice.
                // No worker is left. Keep bytes already spent revalidating
                // the last frame even though no new intent was issued.
                let ledger = self
                    .services
                    .workspace
                    .inspector()
                    .and_then(|i| i.try_lock().ok())
                    .ok_or(Error::Conflict)?
                    .ledger();
                Mutation::Failed(turn, "guest_cancelled".into(), ledger)
            }
            Some(Completion::Model(Ok(terminal))) if tools => self.admit_batch(turn, terminal),
            Some(Completion::Model(Ok(terminal))) => Mutation::Settle(turn, Ok(terminal.text)),
            Some(Completion::Model(Err(failure))) => {
                match (failure.code, failure.usage, failure.http_429) {
                    ("interrupted", None, Some(observation)) => {
                        Mutation::Http429(turn, observation)
                    }
                    (code, Some(usage), _) => Mutation::ModelFailure(turn, code.into(), usage),
                    ("interrupted", None, _) => Mutation::Recover,
                    (code, None, _) => Mutation::Settle(turn, Err(code.into())),
                }
            }
            Some(Completion::Duplicates(report, ledger)) => {
                Mutation::Duplicates(turn, report, ledger)
            }
            Some(Completion::Tool(page, ledger)) => Mutation::Tool(turn, page, ledger),
            Some(Completion::ReadSlot(wire, page, ledger)) => {
                Mutation::ReadSlot(turn, wire, page, ledger)
            }
            Some(Completion::Failure(code, ledger)) => Mutation::Failed(turn, code, ledger),
            Some(Completion::Prepared(view, ledger)) if !self.journal.borrow().is_stopping() => {
                if self
                    .services
                    .grants
                    .inspector
                    .as_ref()
                    .is_some_and(|g| g.trace().is_err())
                {
                    Mutation::Failed(turn, "evidence_revoked".into(), ledger)
                } else if self.journal.borrow().next_steer(turn).map(|s| s.0) != plan.selected {
                    if !plan.rebuilt {
                        // A crash during the rebuild must not refund the first
                        // scan or deliver an instruction before reservation.
                        let spent = self.journal.borrow().turn.ledger.recheck_bytes(&ledger);
                        if let Some(bytes) = spent {
                            self.commit(Mutation::DiscardPreparation(turn, bytes))
                                .await?;
                        }
                        steering.rebuilt = true;
                        return Ok(None);
                    }
                    Mutation::Failed(turn, "steering_changed".into(), ledger)
                } else {
                    let attempt = self.journal.borrow().attempt + 1;
                    let input = match self.services.model.prepare(attempt, view.input) {
                        Ok(bytes) => bytes,
                        Err(reason) => {
                            self.commit(Mutation::Failed(turn, reason.into(), ledger))
                                .await?;
                            return Ok(None);
                        }
                    };
                    let digest = blake3::hash(&input).to_hex().to_string();
                    let omitted = view.fold.map(|fold| fold.exchanges);
                    let mutation = match plan.selected {
                        Some(id) => Mutation::Guided(
                            turn,
                            attempt,
                            input.len(),
                            digest,
                            ledger,
                            omitted,
                            id,
                        ),
                        None => {
                            Mutation::Prepared(turn, attempt, input.len(), digest, ledger, omitted)
                        }
                    };
                    self.commit(mutation).await?;
                    let (_, prompt) = self.journal.borrow().running().ok_or(Error::Conflict)?;
                    return Ok(Some((prompt, input)));
                }
            }
            Some(Completion::Prepared(_, ledger)) => {
                Mutation::hold_check(&self.journal.borrow(), &ledger).unwrap_or(Mutation::Recover)
            }
            _ => self.interrupted(),
        };
        self.commit(mutation).await?;
        Ok(None)
    }

    // A ready completion wins the select so that we keep its receipts and
    // charges. Before launching more work, admit Stops that were already
    // queued. Include Stops arriving while stale entries are rejected,
    // bounded by one channel capacity so other work can still progress.
    async fn admit_stops(&mut self) -> Result<(), Error> {
        for _ in 0..super::STOPS {
            if self.journal.borrow().is_stopping() || self.cancel.is_cancelled() {
                break;
            }
            let Ok(stop) = self.stops.try_recv() else {
                break;
            };
            self.admit(stop).await?;
        }
        Ok(())
    }

    // The reservation itself can block on storage. Only this live owner
    // can still attest that nothing reached the provider.
    async fn hold_before_send(&mut self, turn: TurnId, attempt: u64) -> Result<bool, Error> {
        self.admit_stops().await?;
        if self.cancel.is_cancelled() || self.journal.borrow().is_stopping() {
            self.commit(Mutation::NotSent(turn, attempt)).await?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) async fn dispatch(&mut self, work: &mut Work) -> Result<(), Error> {
        let mut active = None;
        let mut steering = Steering::default();
        let mut paused = false;
        let mut previous = match self.journal.borrow().snapshot().status {
            crate::session::Status::Finished(id) | crate::session::Status::Held(id) => Some(id),
            _ => None,
        };
        let mut attempt = self.journal.borrow().attempt;
        let mut cancel = self.cancel.child_token();
        let tools = self.services.workspace.inspector().is_some();
        loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => break,
                Some(start) = Self::response_ready(&mut self.response_start) => {
                    self.bind_response(start).await?;
                }
                result = work.next(), if active.is_some() => {
                    self.drain_response().await?;
                    let turn = active.take().ok_or(Error::Conflict)?;
                    if work.pair.is_some() {
                        // The other direct read is still supervised. Commit
                        // this receipt now without admitting another dispatch.
                        self.complete(turn, result, tools, &mut steering).await?;
                        active = Some(turn);
                        continue;
                    }
                    #[cfg(feature = "guest")]
                    let result = if let Some(Completion::Yielded(vm, state)) = result {
                        // A ready completion wins the biased select. Service
                        // a queued stop or one ordinary request between slices.
                        tokio::task::yield_now().await;
                        if self.cancel.is_cancelled() {
                            break;
                        }
                        if !cancel.is_cancelled() && self.stops.is_empty()
                            && let Ok(request) = self.admissions.try_recv()
                        {
                            self.admit(request).await?;
                        }
                        self.admit_stops().await?;
                        if !self.journal.borrow().is_stopping() {
                            let workspace = self.services.workspace.clone();
                            work.tasks.spawn_blocking(move || {
                                with_inspector(workspace, |i| guest_slice(i, &state, vm))
                            });
                            #[cfg(all(test, target_os = "linux"))]
                            super::guest_tests::record_resubmission();
                            active = Some(turn);
                            continue;
                        }
                        None
                    } else {
                        result
                    };
                    if matches!(result, Some(Completion::Prepared(..))) {
                        self.admit_stops().await?;
                    }
                    if let Some((prompt,input)) = self.complete(turn, result, tools, &mut steering).await? {
                        attempt += 1;
                        if self.hold_before_send(turn, attempt).await? {
                            continue;
                        }
                        self.send(&mut work.tasks, turn, attempt, prompt, input);
                        active = Some(turn);
                    }
                }
                Some(stop) = self.stops.recv() => self.admit(stop).await?,
                Some(request) = self.admissions.recv() => self.admit(request).await?,
            }
            if active.is_none() {
                self.admit_stops().await?;
            }
            if self.journal.borrow().is_stopping() {
                cancel.cancel();
                if active.is_some() {
                    work.tasks.abort_all();
                } else {
                    self.commit(Mutation::Recover).await?;
                }
                continue;
            }
            if active.is_some() {
                continue;
            }
            let running = self.journal.borrow().running();
            let Some((turn, mut prompt)) = running else {
                continue;
            };
            // Latch the first settlement. Later admissions can push it out
            // of the snapshot before the operator issues a stop.
            if self.services.pause_after_tool
                && (paused
                    || self.journal.borrow().snapshot().recent.iter().any(|e| {
                        matches!(
                            e.change,
                            Change::ToolSettled { .. } | Change::GuestSettled { .. }
                        )
                    }))
            {
                paused = true;
                continue;
            }
            if self.services.check_active().is_err() {
                break;
            }
            cancel = self.cancel.child_token();
            active = Some(turn);
            if tools {
                let reset = previous.is_some_and(|prior| prior != turn);
                previous = Some(turn);
                let workspace = self.services.workspace.clone();
                let state = Arc::clone(&self.journal.borrow().turn);
                if state.pending().is_none()
                    && let Some((id, text)) = self.journal.borrow().next_steer(turn)
                {
                    prompt.push('\n');
                    prompt.push_str(text);
                    steering.selected = Some(id);
                }
                let token = cancel.clone();
                let model = self.services.model.clone();
                let owner = (self.journal.borrow().id(), turn);
                let first = (!self.services.pause_after_tool
                    && state.read_pair().is_some()
                    && state.ledger.can_pair())
                .then(|| {
                    let (send, receive) = oneshot::channel();
                    work.first = Some(receive);
                    send
                });
                let paired = first.is_some();
                #[cfg(feature = "guest")]
                let paired = paired || state.guest.as_ref().is_some_and(|p| p.waiting_for_pair());
                let prepare = move || {
                    with_inspector(workspace, |i| {
                        if reset {
                            i.reset()
                        }
                        i.set_cancel(token);
                        prepare(i, &state, &prompt, model.as_ref(), owner, first)
                    })
                };
                if paired {
                    work.pair = Some(Box::pin(paired_read(cancel.clone(), prepare)));
                    continue;
                }
                work.tasks.spawn_blocking(prepare);
            } else {
                attempt += 1;
                if self.disk.is_some() {
                    self.commit(Mutation::Reserve(turn, attempt)).await?;
                    if self.hold_before_send(turn, attempt).await? {
                        active = None;
                        continue;
                    }
                }
                self.send(&mut work.tasks, turn, attempt, prompt, Vec::new());
            }
        }
        Ok(())
    }
}

fn with_inspector(
    workspace: Arc<dyn crate::actions::Workspace>,
    work: impl FnOnce(&mut Inspector) -> Completion,
) -> Completion {
    match workspace.inspector().and_then(|i| i.lock().ok()) {
        Some(mut inspector) => work(&mut inspector),
        None => Completion::Failure("workspace_unavailable".into(), Ledger::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_drains_ready_pair_in_receipt_order() {
        let (send, first) = oneshot::channel();
        assert!(
            send.send(Completion::Failure("first".into(), Ledger::default()))
                .is_ok()
        );
        let second = Completion::Failure("second".into(), Ledger::default());
        let mut work = Work {
            first: Some(first),
            pair: Some(Box::pin(std::future::ready(Some(second)))),
            ..Work::default()
        };

        let drained = work.shutdown().await;
        assert!(matches!(
            drained.as_slice(),
            [Completion::Failure(first, _), Completion::Failure(second, _)]
                if first == "first" && second == "second"
        ));
    }
}
