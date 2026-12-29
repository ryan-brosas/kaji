//! Only this thread owns the connection. Closing the mailbox releases the
//! directory lock after the last acknowledged transaction.
use super::{Journal, sqlite::Store};
use crate::session::{
    Command, CommandId, Committed, Cursor, Error, Receipt, SessionId, Snapshot, TurnId,
    Verification,
};
use crate::{
    actions::{Ledger, Page},
    model::stream::{Terminal, TokenUsage},
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, thread};
use tokio::sync::{mpsc, oneshot};

const CHECKPOINT_INTERVAL: usize = 128;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) enum Mutation {
    Submit(CommandId, Command),
    Reserve(TurnId, u64),
    NotSent(TurnId, u64),
    ResponseBound(TurnId, u64, [u8; 32]),
    Settle(TurnId, Result<String, String>),
    Prepared(
        TurnId,
        u64,
        usize,
        String,
        Ledger,
        // Legacy records cite every read. Only a fold extends the tuple.
        #[serde(default, skip_serializing_if = "Option::is_none")] Option<usize>,
    ),
    Guided(TurnId, u64, usize, String, Ledger, Option<usize>, CommandId),
    DiscardPreparation(TurnId, usize),
    Terminal(TurnId, Terminal),
    Feedback(TurnId, Terminal, Option<crate::session::Diagnostic>),
    ModelFailure(TurnId, String, TokenUsage),
    Http429(TurnId, crate::session::Http429),
    RejectBatch(
        TurnId,
        Option<TokenUsage>,
        Option<crate::session::Diagnostic>,
    ),
    Tool(TurnId, Page, Ledger),
    ReadSlot(TurnId, String, Page, Ledger),
    Duplicates(TurnId, crate::inspector::Duplicates, Ledger),
    Steer(TurnId, Ledger),
    HoldCheck(TurnId, usize),
    Failed(TurnId, String, Ledger),
    HoldRead {
        calls: usize,
        bytes: usize,
    },
    #[cfg(feature = "guest")]
    Guest(TurnId, crate::guest::execute::Advance, Ledger),
    #[cfg(feature = "guest")]
    HoldGuest {
        calls: usize,
        bytes: usize,
    },
    Recover,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Commit {
    version: u8,
    revision: u64,
    mutation: Mutation,
    receipt: Option<Receipt>,
    events: Vec<Committed>,
    checkpoint: Option<Checkpoint>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkpoint {
    view: Snapshot,
    turn: super::Turn,
    attempt: u64,
    reserved: bool,
    stopping: bool,
    prompt: String,
    steering: std::collections::VecDeque<(CommandId, String)>,
    follow_ups: std::collections::VecDeque<(CommandId, String)>,
}
impl Checkpoint {
    fn capture(j: &Journal) -> Self {
        Self {
            view: j.snapshot(),
            turn: (*j.turn).clone(),
            attempt: j.attempt,
            reserved: j.reserved,
            stopping: j.stopping,
            prompt: j.prompt.clone(),
            steering: j.steering.clone(),
            follow_ups: j.follow_ups.clone(),
        }
    }
    fn install(self, j: &mut Journal) -> Result<(), Error> {
        j.turn = self.turn.into();
        j.status = self.view.status.clone();
        j.attempt = self.attempt;
        j.reserved = self.reserved;
        j.stopping = self.stopping;
        j.prompt = self.prompt;
        j.steering = self.steering;
        j.follow_ups = self.follow_ups;
        if j.snapshot() != self.view {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}

impl Mutation {
    pub(crate) fn hold_check(j: &Journal, after: &Ledger) -> Option<Self> {
        let crate::session::Status::Running(turn) = j.status else {
            return None;
        };
        if j.turn.pending().is_some() || j.reserved {
            return None;
        }
        j.turn
            .ledger
            .recheck_bytes(after)
            .map(|bytes| Self::HoldCheck(turn, bytes))
    }

    pub(crate) fn apply(&self, j: &mut Journal) -> Result<Option<Receipt>, Error> {
        match self {
            Self::Submit(id, cmd) => return j.submit(*id, cmd.clone()).map(Some),
            Self::Reserve(turn, attempt) => j.reserve(*turn, *attempt)?,
            Self::NotSent(turn, attempt) => j.not_sent(*turn, *attempt)?,
            Self::ResponseBound(turn, attempt, digest) => {
                j.bind_response(*turn, *attempt, *digest)?
            }
            Self::Settle(turn, result) => j.settle(*turn, result.clone()),
            Self::Prepared(turn, attempt, bytes, digest, ledger, omitted)
            | Self::Guided(turn, attempt, bytes, digest, ledger, omitted, _) => {
                let steer = match self {
                    Self::Guided(.., id) => Some(*id),
                    _ => None,
                };
                j.prepared(
                    *turn,
                    *attempt,
                    (*bytes, digest.clone()),
                    ledger.clone(),
                    *omitted,
                    steer,
                )?;
            }
            Self::ModelFailure(turn, code, usage) => j.model_failure(*turn, code, *usage)?,
            Self::Http429(turn, observation) => j.http_429(*turn, *observation)?,
            Self::RejectBatch(turn, usage, diagnostic) => {
                j.reject_batch(*turn, *usage, diagnostic.clone())?
            }
            Self::Terminal(turn, terminal) => j.terminal(*turn, terminal.clone())?,
            Self::Feedback(turn, terminal, error) => {
                j.feedback(*turn, terminal.clone(), error.clone())?
            }
            Self::Tool(turn, page, ledger) => j.tool(*turn, page.clone(), ledger.clone())?,
            Self::ReadSlot(turn, wire, page, ledger) => {
                j.read_slot(*turn, Some(wire), page.clone(), ledger.clone())?;
            }
            Self::Duplicates(turn, report, ledger) => {
                j.duplicates(*turn, report, ledger.clone())?
            }
            Self::DiscardPreparation(turn, bytes) => {
                if j.is_stopping() {
                    return Err(Error::Conflict);
                }
                j.charge_preparation(*turn, *bytes)?;
                j.append(
                    crate::session::Revision(j.head().0 + 1),
                    Some(*turn),
                    crate::session::Change::PreparationDiscarded,
                );
            }
            Self::Steer(turn, ledger) => {
                j.turn_mut().ledger = ledger.clone();
                j.apply_steering(crate::session::Revision(j.head().0 + 1), *turn);
            }
            Self::HoldCheck(turn, bytes) => {
                j.charge_preparation(*turn, *bytes)?;
                j.hold();
            }
            Self::Failed(turn, code, ledger) => {
                j.turn_mut().ledger = ledger.clone();
                j.settle(*turn, Err(code.clone()));
            }
            Self::HoldRead { calls, bytes } => {
                if j.commit_version != 2 || !j.needs_hold() || j.reserved || !j.turn.pending_read()
                {
                    return Err(Error::Conflict);
                }
                let pair = j.turn.read_pair().is_some();
                j.turn_mut()
                    .ledger
                    .hold_read(*calls, *bytes, pair)
                    .map_err(|_| Error::Conflict)?;
                j.hold();
            }
            #[cfg(feature = "guest")]
            Self::Guest(turn, change, ledger) => j.guest(*turn, change.clone(), ledger.clone())?,
            #[cfg(feature = "guest")]
            Self::HoldGuest { calls, bytes } => {
                if j.commit_version != 2
                    || !j.needs_hold()
                    || j.reserved
                    || j.turn
                        .pending()
                        .is_none_or(|call| call.name != "fabric_exec")
                {
                    return Err(Error::Conflict);
                }
                let turn = j.turn_mut();
                let saved = turn.guest.as_ref().ok_or(Error::Conflict)?;
                turn.ledger
                    .hold_guest(&saved.pending_calls(), *calls, *bytes)
                    .map_err(|_| Error::Conflict)?;
                j.hold();
            }
            Self::Recover => j.recover(),
        }
        Ok(None)
    }

    fn commit(self, j: &mut Journal) -> Result<Commit, Error> {
        let before = j.head().0;
        let offset = j.events.len();
        let receipt = self.apply(j)?;
        if j.head().0 != before + 1 {
            return Err(Error::Conflict);
        }
        Ok(Commit {
            version: j.commit_version,
            revision: before + 1,
            mutation: self,
            receipt,
            events: j.events[offset..].to_vec(),
            checkpoint: (j.head().0.is_multiple_of(CHECKPOINT_INTERVAL as u64))
                .then(|| Checkpoint::capture(j)),
        })
    }
}

fn restore(id: u128, rows: &[Vec<u8>]) -> Result<Journal, Error> {
    replay(
        id,
        rows,
        rows.len() / CHECKPOINT_INTERVAL * CHECKPOINT_INTERVAL,
    )
}

// At zero, re-executing each mutation must reproduce its complete commit,
// including any checkpoint that a normal restart would have skipped.
fn replay(id: u128, rows: &[Vec<u8>], checkpoint: usize) -> Result<Journal, Error> {
    let mut journal = Journal::persistent(SessionId(id));
    for (index, bytes) in rows.iter().enumerate() {
        let saved: Commit = serde_json::from_slice(bytes).map_err(|_| Error::Conflict)?;
        if !matches!(saved.version, 1 | 2) || saved.revision != index as u64 + 1 {
            return Err(Error::Conflict);
        }
        journal.commit_version = saved.version;
        if index < checkpoint {
            // Retained feed and receipt identities survive projection checkpoints.
            if let Mutation::Submit(id, command) = saved.mutation {
                let receipt = saved.receipt.ok_or(Error::Conflict)?;
                if receipt.command != id
                    || journal.commands.insert(id, (command, receipt)).is_some()
                {
                    return Err(Error::Conflict);
                }
            }
            journal.events.extend(saved.events);
            if index + 1 == checkpoint {
                saved
                    .checkpoint
                    .ok_or(Error::Conflict)?
                    .install(&mut journal)?;
            }
        } else if saved.mutation.clone().commit(&mut journal)? != saved {
            return Err(Error::Conflict);
        }
    }
    journal.commit_version = 2;
    Ok(journal)
}

fn verify(id: u128, rows: &[Vec<u8>]) -> Result<(Verification, Journal), Error> {
    let full = replay(id, rows, 0)?;
    let checkpoints = rows.len() / CHECKPOINT_INTERVAL;
    if checkpoints > 0 {
        let fast = restore(id, rows)?;
        if full.commands != fast.commands
            || full.events != fast.events
            || Checkpoint::capture(&full) != Checkpoint::capture(&fast)
        {
            return Err(Error::Conflict);
        }
    }
    let summary = Verification {
        revision: full.head(),
        cursor: full.cursor(full.events.len()),
        commands: full.commands.len(),
        events: full.events.len(),
        checkpoints,
    };
    Ok((summary, full))
}

// An Answer can promote a queued question in the very same commit.
// Its input belongs to the turn *before* that commit. Only expose this
// reconstruction to read-only projections, never to owner recovery.
fn before_answer(id: u128, rows: &[Vec<u8>], cursor: &Cursor) -> Result<Journal, Error> {
    let head = restore(id, rows)?;
    let (_, event) = head.answer(cursor)?;
    let end = usize::try_from(event.revision.0)
        .ok()
        .and_then(|n| n.checked_sub(1))
        .filter(|&n| n < rows.len())
        .ok_or(Error::Conflict)?;
    let prior = restore(id, &rows[..end])?;
    if !matches!(prior.status, crate::session::Status::Running(turn) if Some(turn) == event.turn) {
        return Err(Error::Conflict);
    }
    Ok(prior)
}

struct Request {
    commit: Commit,
    reply: oneshot::Sender<Result<(), Error>>,
}

pub(crate) struct Writer {
    queue: mpsc::Sender<Request>,
    thread: thread::JoinHandle<()>,
}
impl Writer {
    pub(crate) async fn open(dir: PathBuf, binding: String) -> Result<(Self, Journal), Error> {
        Self::acquire(dir, binding, None).await
    }
    pub(crate) async fn acquire(
        dir: PathBuf,
        binding: String,
        target: Option<crate::session::Target>,
    ) -> Result<(Self, Journal), Error> {
        let (queue, mut requests) = mpsc::channel::<Request>(8);
        let (ready, rx) = oneshot::channel();
        let thread = thread::Builder::new()
            .name("kaji-journal".into())
            .spawn(move || {
                let open = || -> Result<(Store, Journal), Error> {
                    let db = Store::acquire(&dir, &binding, target)?;
                    let journal = restore(db.incarnation(), &db.load()?)?;
                    Ok((db, journal))
                };
                let (mut db, journal) = match open() {
                    Ok(pair) => pair,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                if ready.send(Ok(journal)).is_err() {
                    return;
                }
                while let Some(Request { commit, reply }) = requests.blocking_recv() {
                    let result = serde_json::to_vec(&commit)
                        .map_err(|_| Error::Conflict)
                        .and_then(|bytes| db.append(commit.revision - 1, &bytes));
                    let failed = result.is_err();
                    let _ = reply.send(result);
                    if failed {
                        // Retain the lock while the owner drains active tasks.
                        while let Some(request) = requests.blocking_recv() {
                            let _ = request.reply.send(Err(Error::Closed));
                        }
                        break;
                    }
                }
            })
            .map_err(|_| Error::Closed)?;
        let journal = rx.await.map_err(|_| Error::Closed)??;
        Ok((Self { queue, thread }, journal))
    }

    pub(crate) async fn verified<T: Send + 'static>(
        dir: PathBuf,
        expected: SessionId,
        read: impl FnOnce(Verification, &Journal) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        Self::verified_rows(dir, expected, move |summary, journal, _| {
            read(summary, journal)
        })
        .await
    }

    async fn verified_rows<T: Send + 'static>(
        dir: PathBuf,
        expected: SessionId,
        read: impl FnOnce(Verification, &Journal, &[Vec<u8>]) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        tokio::task::spawn_blocking(move || {
            let (id, rows) = Store::view(&dir, None, Some(expected))?;
            let (summary, journal) = verify(id, &rows)?;
            read(summary, &journal, &rows)
        })
        .await
        .map_err(|_| Error::Closed)?
    }

    pub(crate) async fn changes(
        dir: PathBuf,
        expected: SessionId,
        after: String,
        limit: usize,
    ) -> Result<(Option<String>, String), Error> {
        Self::verified_rows(dir, expected, move |_, journal, rows| {
            // Bind each position to its entire verified prefix, including
            // private mutations. A page can stop partway through a commit.
            let mut prefix = blake3::Hasher::new_derive_key("kaji session changes v1");
            prefix.update(&expected.0.to_le_bytes());
            let mut commits = rows.iter().enumerate().peekable();
            let mut tokens = (0..=journal.events.len()).map(|position| {
                if position > 0 {
                    let revision = journal.events[position - 1].revision.0;
                    while let Some((_, row)) = commits.next_if(|(i, _)| (*i as u64) < revision) {
                        prefix.update(&(row.len() as u64).to_le_bytes());
                        prefix.update(row);
                    }
                }
                prefix
                    .clone()
                    .update(&(position as u64).to_le_bytes())
                    .finalize()
                    .to_hex()
            });
            let (start, token) = tokens
                .by_ref()
                .enumerate()
                .find(|(_, token)| after == "start" || after == token.as_str())
                .ok_or(Error::ExpiredCursor)?;
            let Some(page) = journal.updates_from(start, limit)? else {
                return Ok((None, token.to_string()));
            };
            let end = journal.position(Some(&page.through))?;
            let next = tokens.nth(end - start - 1).ok_or(Error::Conflict)?;
            let trace = String::from_utf8(page.json).map_err(|_| Error::Conflict)?;
            Ok((Some(trace), next.to_string()))
        })
        .await
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn backup(
        dir: PathBuf,
        id: SessionId,
        destination: Option<PathBuf>,
    ) -> Result<crate::session::Backup, Error> {
        tokio::task::spawn_blocking(move || {
            Store::diagnostic(&dir, id, destination.as_deref(), |rows| {
                verify(id.0, rows).map(|(summary, _)| summary)
            })
        })
        .await
        .map_err(|_| Error::Closed)?
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn compare_backup(
        dir: PathBuf,
        id: SessionId,
        live: PathBuf,
    ) -> Result<crate::session::BackupComparison, Error> {
        use crate::session::{AttemptView, BackupComparison};
        tokio::task::spawn_blocking(move || {
            let mut comparison = None;
            let backup = Store::diagnostic(&dir, id, None, |saved| {
                let (summary, journal) = verify(id.0, saved)?;
                // A cursor identifies a position. Two valid journals can
                // share positions while disagreeing on a private mutation.
                let (_, rows) = Store::view(&live, None, Some(id))?;
                let later = rows.strip_prefix(saved).ok_or(Error::Conflict)?;
                let (head, current) = verify(id.0, &rows)?;
                let view = AttemptView {
                    revision: head.revision,
                    cursor: head.cursor,
                    outstanding: current.outstanding()?,
                };
                comparison = Some((journal.outstanding()?, view, later.len()));
                Ok(summary)
            })?;
            let (outstanding, live, later_revisions) = comparison.ok_or(Error::Denied)?;
            Ok(BackupComparison {
                backup,
                outstanding,
                live,
                later_revisions,
            })
        })
        .await
        .map_err(|_| Error::Closed)?
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn backup_history(
        dir: PathBuf,
        id: SessionId,
        after: Option<Cursor>,
    ) -> Result<crate::session::HistoryPage, Error> {
        tokio::task::spawn_blocking(move || {
            // Project from the same replay we verified. Never reopen by
            // pathname between verification and reading the page.
            let mut page = None;
            Store::diagnostic(&dir, id, None, |rows| {
                let (summary, journal) = verify(id.0, rows)?;
                page = Some(journal.history(after.as_ref())?);
                Ok(summary)
            })?;
            page.ok_or(Error::Denied)
        })
        .await
        .map_err(|_| Error::Closed)?
    }

    pub(crate) async fn view<T: Send + 'static>(
        dir: PathBuf,
        expected: SessionId,
        binding: Option<String>,
        answer: Option<Cursor>,
        read: impl FnOnce(&Journal) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        tokio::task::spawn_blocking(move || {
            let (id, rows) = Store::view(&dir, binding.as_deref(), Some(expected))?;
            let journal = match answer {
                Some(at) => before_answer(id, &rows, &at)?,
                None => restore(id, &rows)?,
            };
            read(&journal)
        })
        .await
        .map_err(|_| Error::Closed)?
    }

    pub(crate) async fn inspect(dir: PathBuf, binding: String) -> Result<Snapshot, Error> {
        tokio::task::spawn_blocking(move || {
            let (id, rows) = Store::inspect(&dir, &binding)?;
            Ok(restore(id, &rows)?.snapshot())
        })
        .await
        .map_err(|_| Error::Closed)?
    }

    pub(crate) async fn append(
        &self,
        journal: &mut Journal,
        mutation: Mutation,
    ) -> Result<Option<Receipt>, Error> {
        let commit = mutation.commit(journal)?;
        let receipt = commit.receipt.clone();
        let (reply, rx) = oneshot::channel();
        self.queue
            .send(Request { commit, reply })
            .await
            .map_err(|_| Error::Closed)?;
        // Any store-level failure invalidates the speculative writer view.
        // Admission conflicts were already returned by the reducer above.
        rx.await
            .map_err(|_| Error::Unconfirmed)?
            .map_err(|_| Error::Unconfirmed)?;
        Ok(receipt)
    }

    pub(crate) async fn close(self) -> Result<(), Error> {
        drop(self.queue);
        tokio::task::spawn_blocking(move || self.thread.join())
            .await
            .map_err(|_| Error::Unconfirmed)?
            .map_err(|_| Error::Unconfirmed)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn prepare(dir: &std::path::Path, n: u64) -> Journal {
        let mut db = Store::open(dir, "benchmark").unwrap();
        let mut journal = Journal::persistent(SessionId(db.incarnation()));
        for i in 0..n {
            let mutation = match i % 3 {
                0 => Mutation::Submit(
                    CommandId(i.into()),
                    Command::Ask {
                        text: "inspect".into(),
                    },
                ),
                1 => Mutation::Reserve(journal.running().unwrap().0, i / 3 + 1),
                _ => Mutation::Settle(journal.running().unwrap().0, Ok("done".into())),
            };
            let commit = mutation.commit(&mut journal).unwrap();
            db.append(i, &serde_json::to_vec(&commit).unwrap()).unwrap();
        }
        journal
    }

    #[test]
    fn preparation_without_a_read_has_no_recheck_debit() {
        let root = tempfile::tempdir().unwrap();
        let mut journal = prepare(&root.path().join("project"), 1);
        let turn = journal.running().unwrap().0;
        let before = journal.turn.ledger.clone();
        assert!(journal.turn.pages().next().is_none());
        assert!(Mutation::hold_check(&journal, &before).is_none());
        // Even a well-formed debit cannot be replayed without saved evidence.
        assert_eq!(
            Mutation::HoldCheck(turn, 1).apply(&mut journal),
            Err(Error::Conflict)
        );
        assert_eq!(journal.turn.ledger, before);
        assert_eq!(journal.running().unwrap().0, turn);
    }

    #[test]
    fn unfolded_preparations_keep_the_legacy_tuple_and_reject_invalid_cuts() {
        let mut journal = Journal::persistent(SessionId(4));
        let turn = journal
            .submit(
                CommandId(1),
                Command::Ask {
                    text: "read".into(),
                },
            )
            .unwrap()
            .turn
            .unwrap();
        let prepared = |cut| Mutation::Prepared(turn, 1, 5, "input".into(), Ledger::default(), cut);
        let saved = serde_json::to_value(prepared(None)).unwrap();
        assert_eq!(saved["Prepared"].as_array().unwrap().len(), 5);
        assert_eq!(
            serde_json::from_value::<Mutation>(saved).unwrap(),
            prepared(None)
        );
        for invalid in [0, 1, usize::MAX] {
            assert_eq!(
                prepared(Some(invalid)).apply(&mut journal),
                Err(Error::Conflict)
            );
        }
        assert_eq!(journal.attempt, 0);
        prepared(None).apply(&mut journal).unwrap();
        assert_eq!(journal.attempt, 1);
    }

    #[test]
    fn mixed_cache_receipts_survive_checkpoints_without_changing_reported_input() {
        use crate::session::{CacheCounters, CacheSummary};
        let legacy = TokenUsage(100, 7, None);
        let bytes = serde_json::to_vec(&legacy).unwrap();
        assert_eq!(bytes, b"[100,7]");
        assert_eq!(
            serde_json::from_slice::<TokenUsage>(&bytes).unwrap(),
            legacy
        );
        let mut journal = Journal::persistent(SessionId(42));
        let mut rows = Vec::new();
        // Include reports before and after a checkpoint, a reported zero,
        // an inferred hit count, duplicate hit fields and a disagreement.
        for i in 0..50 {
            let start = Mutation::Submit(
                CommandId(i + 1),
                Command::Ask {
                    text: "inspect".into(),
                },
            )
            .commit(&mut journal)
            .unwrap();
            rows.push(serde_json::to_vec(&start).unwrap());
            let turn = journal.running().unwrap().0;
            let mut report = legacy;
            report.2 = match i % 5 {
                0 => None,
                1 => Some(CacheCounters {
                    hits: Some(0),
                    ..Default::default()
                }),
                2 => Some(CacheCounters {
                    misses: Some(10),
                    ..Default::default()
                }),
                3 => Some(CacheCounters {
                    hits: Some(50),
                    cached_tokens: Some(50),
                    misses: Some(50),
                }),
                _ => Some(CacheCounters {
                    hits: Some(80),
                    cached_tokens: Some(22),
                    misses: None,
                }),
            };
            for mutation in [
                Mutation::Prepared(
                    turn,
                    i as u64 + 1,
                    5,
                    "input".into(),
                    Ledger::default(),
                    None,
                ),
                Mutation::Terminal(
                    turn,
                    Terminal {
                        text: "answer".into(),
                        calls: vec![],
                        usage: Some(report),
                    },
                ),
            ] {
                let commit = mutation.commit(&mut journal).unwrap();
                rows.push(serde_json::to_vec(&commit).unwrap());
            }
        }
        assert_eq!(verify(42, &rows).unwrap().0.checkpoints, 1);
        let usage = restore(42, &rows).unwrap().usage().unwrap();
        assert_eq!((usage.input_tokens, usage.output_tokens), (5000, 350));
        assert_eq!(
            usage.cache,
            CacheSummary {
                classified_reports: 30,
                disputed_reports: 10,
                cached_tokens: 1400,
                uncached_tokens: 1600,
                unclassified_tokens: 2000
            }
        );
    }

    #[cfg(feature = "guest")]
    #[test]
    fn replay_rejects_a_duplicate_join_receipt_even_when_the_event_agrees() {
        use crate::guest::execute::{Advance, advance};
        use crate::session::Change;

        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let mut journal = prepare(&dir, 1);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let turn = journal.running().unwrap().0;
        std::fs::write(root.path().join("demo"), "left\nright").unwrap();
        let mut inspector =
            crate::actions::Inspector::open(root.path(), vec!["demo".into()]).unwrap();
        let source = r#"{ for r in kaji.join2(kaji.grep("left"),kaji.grep("right")).await? { r?; } Ok(true) }"#;
        let raw = serde_json::json!({"source":source}).to_string();
        let reply = Terminal {
            text: String::new(),
            usage: None,
            calls: vec![crate::model::stream::Call {
                image: Some(Box::new(crate::guest::validate(&raw).unwrap())),
                wire_id: "pair".into(),
                name: "fabric_exec".into(),
                arguments: raw,
                wire_arguments: None,
            }],
        };
        for mutation in [
            Mutation::Prepared(turn, 1, 5, "input".into(), Ledger::default(), None),
            Mutation::Terminal(turn, reply),
        ] {
            rows.push(serde_json::to_vec(&mutation.commit(&mut journal).unwrap()).unwrap());
        }
        let scope = format!("{id}:{turn}:1:pair");
        // Commit the wait, both receipts and the outer result.
        for _ in 0..3 {
            let call = journal.turn.pending().unwrap();
            let changes = advance(
                &mut inspector,
                &call.arguments,
                &scope,
                journal.turn.guest.as_ref(),
                call.image.as_deref(),
            )
            .unwrap();
            for (change, ledger) in changes {
                let commit = Mutation::Guest(turn, change, ledger)
                    .commit(&mut journal)
                    .unwrap();
                rows.push(serde_json::to_vec(&commit).unwrap());
            }
        }
        verify(id, &rows).unwrap();
        let finish: Commit = serde_json::from_slice(&rows.pop().unwrap()).unwrap();
        let mut partial = restore(id, &rows[..rows.len() - 1]).unwrap();
        let [.., wait, first, last] = rows.as_mut_slice() else {
            unreachable!()
        };
        let wait: Commit = serde_json::from_slice(wait).unwrap();
        let first: Commit = serde_json::from_slice(first).unwrap();
        let Change::GuestSettled { ordinal } = first.events[0].change else {
            panic!("missing first receipt")
        };
        let mut second: Commit = serde_json::from_slice(last).unwrap();
        let Mutation::Guest(_, Advance::Suspend(progress), _) = &mut second.mutation else {
            panic!("missing second receipt")
        };
        assert_ne!(progress.settled, Some(ordinal));
        progress.settled = Some(ordinal);
        second.events[0].change = Change::GuestSettled { ordinal };
        *last = serde_json::to_vec(&second).unwrap();
        assert!(matches!(verify(id, &rows), Err(Error::Conflict)));

        // A pending lane also rules out restarting the group or closing it
        // through either the guest or the direct tool path.
        let Mutation::Guest(_, Advance::Finish(_, pages, _), ledger) = &finish.mutation else {
            panic!("missing guest result")
        };
        let direct = Mutation::Tool(turn, pages[0].clone(), ledger.clone());
        let before = partial.snapshot();
        for mutation in [wait.mutation, finish.mutation, direct] {
            assert_eq!(mutation.apply(&mut partial), Err(Error::Conflict));
            assert_eq!(partial.snapshot(), before);
        }
    }

    #[test]
    fn folded_report_cannot_support_an_answer_after_feedback() {
        let root = tempfile::tempdir().unwrap();
        let mut journal = prepare(&root.path().join("project"), 1);
        let turn = journal.running().unwrap().0;
        let report = crate::inspector::Duplicates {
            trace: "a".repeat(64),
            repeated: vec![1],
            total: 1,
            truncated: false,
        };
        let call = |name: &str, args: serde_json::Value| Terminal {
            text: String::new(),
            usage: None,
            calls: vec![crate::model::stream::Call {
                #[cfg(feature = "guest")]
                image: None,
                wire_id: name.into(),
                name: name.into(),
                arguments: args.to_string(),
                wire_arguments: None,
            }],
        };
        let inspect = call("duplicates", serde_json::json!({"trace":report.trace}));
        let bad = call("read", serde_json::json!({"handle":"unknown","count":1}));
        let prepared = |attempt, cut| {
            Mutation::Prepared(turn, attempt, 5, "input".into(), Ledger::default(), cut)
        };
        for mutation in [
            prepared(1, None),
            Mutation::Terminal(turn, inspect),
            Mutation::Duplicates(turn, report, Ledger::default()),
            prepared(2, None),
            Mutation::Feedback(turn, bad, None),
        ] {
            mutation.apply(&mut journal).unwrap();
        }
        assert!(journal.turn.has_answer_evidence());
        assert!(journal.turn.citations().is_empty());
        prepared(3, Some(1)).apply(&mut journal).unwrap();
        assert!(!journal.turn.has_answer_evidence());
    }

    #[test]
    fn correction_replays_without_materializing_a_call_or_refunding_the_budget() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let mut journal = prepare(&dir, 1);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let turn = journal.running().unwrap().0;
        let reply = Terminal {
            text: String::new(),
            usage: Some(TokenUsage(120, 10, None)),
            calls: vec![crate::model::stream::Call {
                #[cfg(feature = "guest")]
                image: None,
                wire_id: "read-first".into(),
                name: "read".into(),
                arguments: r#"{"handle":"unissued","count":1}"#.into(),
                wire_arguments: None,
            }],
        };
        for i in 1..=2 {
            let mutations = [
                Mutation::Prepared(turn, i, 5, "input".into(), Ledger::default(), None),
                Mutation::Feedback(turn, reply.clone(), None),
            ];
            for mutation in mutations {
                let commit = mutation.commit(&mut journal).unwrap();
                rows.push(serde_json::to_vec(&commit).unwrap());
            }
            let recovered = restore(id, &rows).unwrap();
            assert_eq!(recovered.snapshot(), journal.snapshot());
            assert_eq!(recovered.turn, journal.turn);
            assert_eq!(recovered.turn.repairs_left(), 2 - i as usize);
            assert!(recovered.turn.pending().is_none());
            assert_eq!(recovered.turn.ledger, Ledger::default());
            assert_eq!(recovered.turn.attempts, i as usize);
            assert_eq!(recovered.attempt, i);
            assert!(!recovered.reserved);
        }
    }

    #[test]
    fn discarded_preparation_keeps_recheck_cost_and_queued_steering_on_reopen() {
        use crate::session::Change;

        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let text = "left\nright\n";
        std::fs::write(root.path().join("demo"), text).unwrap();
        let mut journal = prepare(&dir, 1);
        let turn = journal.running().unwrap().0;
        let mut db = Store::open(&dir, "benchmark").unwrap();
        let mut save = |journal: &mut Journal, mutation: Mutation| {
            let commit = mutation.commit(journal).unwrap();
            db.append(commit.revision - 1, &serde_json::to_vec(&commit).unwrap())
                .unwrap();
            commit
        };
        let query = r#"{"query":"left"}"#;
        let reply = Terminal {
            text: String::new(),
            usage: None,
            calls: vec![crate::model::stream::Call {
                #[cfg(feature = "guest")]
                image: None,
                wire_id: "search".into(),
                name: "grep".into(),
                arguments: query.into(),
                wire_arguments: None,
            }],
        };
        save(
            &mut journal,
            Mutation::Prepared(turn, 1, 5, "input".into(), Ledger::default(), None),
        );
        save(&mut journal, Mutation::Terminal(turn, reply));
        let mut inspector =
            crate::actions::Inspector::open(root.path(), vec!["demo".into()]).unwrap();
        let page = inspector.execute("grep", query).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(inspector.bytes_read(), text.len());
        save(
            &mut journal,
            Mutation::Tool(turn, page.clone(), inspector.ledger()),
        );
        save(
            &mut journal,
            Mutation::Submit(
                CommandId(2),
                Command::Steer {
                    turn,
                    text: "later".into(),
                },
            ),
        );
        assert!(journal.turn.pending().is_none());
        assert!(journal.outstanding().unwrap().is_none());

        let before = Checkpoint::capture(&journal);
        for bytes in [0, usize::MAX] {
            assert_eq!(
                Mutation::DiscardPreparation(turn, bytes).commit(&mut journal),
                Err(Error::Conflict)
            );
            assert_eq!(Checkpoint::capture(&journal), before);
        }
        let mut reserved = journal.clone();
        Mutation::Reserve(turn, 2).commit(&mut reserved).unwrap();
        let reserved_before = Checkpoint::capture(&reserved);
        assert_eq!(
            Mutation::DiscardPreparation(turn, 1).commit(&mut reserved),
            Err(Error::Conflict)
        );
        assert_eq!(Checkpoint::capture(&reserved), reserved_before);

        let original = inspector.ledger();
        inspector.revalidate(journal.turn.pages()).unwrap();
        let spent = inspector.bytes_read() - text.len();
        assert_eq!(spent, text.len());
        let expected = inspector.ledger();
        let old = serde_json::to_value(&original).unwrap();
        let new = serde_json::to_value(&expected).unwrap();
        assert_eq!(
            new["remaining"].as_u64().unwrap() + spent as u64,
            old["remaining"].as_u64().unwrap()
        );
        for key in ["refs", "pages", "calls"] {
            assert_eq!(new[key], old[key]);
        }
        let discarded = save(&mut journal, Mutation::DiscardPreparation(turn, spent));
        assert_eq!(discarded.events.len(), 1);
        assert_eq!(discarded.events[0].change, Change::PreparationDiscarded);
        drop(db);

        let (id, rows) = Store::inspect(&dir, "benchmark").unwrap();
        let (_, verified) = verify(id, &rows).unwrap();
        let restored = restore(id, &rows).unwrap();
        assert_eq!(restored.snapshot(), verified.snapshot());
        assert_eq!(restored.turn.ledger, expected);
        assert_eq!(restored.turn.pages().cloned().collect::<Vec<_>>(), [page]);
        assert_eq!(restored.pending_inputs().steering, [CommandId(2)]);
        assert_eq!(restored.running().unwrap().1, "inspect");
        assert_eq!(restored.attempt, 1);
        assert!(!restored.reserved);
        assert!(restored.outstanding().unwrap().is_none());
    }

    #[test]
    fn answer_navigation_survives_a_checkpoint_and_an_uncertain_head() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let mut journal = prepare(&dir, 152);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let commit = Mutation::Recover.commit(&mut journal).unwrap();
        rows.push(serde_json::to_vec(&commit).unwrap());
        assert!(matches!(
            journal.status,
            crate::session::Status::Uncertain(_)
        ));
        for index in [2, 125, 128, 149] {
            let event = &journal.events[index];
            let prior = before_answer(id, &rows, &event.cursor).unwrap();
            assert_eq!(prior.context().unwrap(), (event.turn.unwrap(), "inspect"));
            assert_eq!(prior.events.len(), index);
        }
        let foreign = Journal::persistent(SessionId(id ^ 1)).cursor(3);
        assert!(matches!(
            before_answer(id, &rows, &foreign),
            Err(Error::ExpiredCursor)
        ));
        assert_eq!(restore(id, &rows).unwrap().snapshot(), journal.snapshot());
    }

    #[test]
    fn a_checkpoint_retains_branch_parents_and_receipts() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let mut j = prepare(&dir, 126);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let ask = Command::Branch {
            from: j.events[2].cursor.clone(),
            expected: j.head(),
            text: "child".into(),
        };
        let branch = Mutation::Submit(CommandId(500), ask.clone())
            .commit(&mut j)
            .unwrap();
        let child = branch.receipt.clone().unwrap();
        let end = Mutation::Settle(child.turn.unwrap(), Ok("done".into()))
            .commit(&mut j)
            .unwrap();
        assert!(end.checkpoint.is_some());
        rows.extend([branch, end].iter().map(|c| serde_json::to_vec(c).unwrap()));
        let mut restored = restore(id, &rows).unwrap();
        assert_eq!(restored.submit(CommandId(500), ask).unwrap(), child);
        let head = restored.snapshot();
        restored
            .submit(
                CommandId(501),
                Command::Branch {
                    from: head.cursor,
                    expected: head.revision,
                    text: "next".into(),
                },
            )
            .unwrap();
        assert_eq!(restored.running().unwrap().1, "inspect\nchild\nnext");
    }

    #[test]
    fn checked_steering_replays_with_legacy_input_across_a_checkpoint() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let mut j = prepare(&dir, 125);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let turn = j.running().unwrap().0;
        let old = Command::Steer {
            turn,
            text: "old".into(),
        };
        let legacy = Mutation::Submit(CommandId(500), old.clone())
            .commit(&mut j)
            .unwrap();
        let new = Command::SteerAt {
            turn,
            expected: j.head(),
            text: "new".into(),
        };
        let checked = Mutation::Submit(CommandId(501), new.clone())
            .commit(&mut j)
            .unwrap();
        let settle = || Mutation::Settle(turn, Ok("done".into()));
        let cut = settle().commit(&mut j).unwrap();
        assert!(cut.checkpoint.is_some());
        rows.extend([&legacy, &checked, &cut].map(|c| serde_json::to_vec(c).unwrap()));
        let mut restored = restore(id, &rows).unwrap();
        assert_eq!(
            restored.submit(CommandId(500), old).unwrap(),
            legacy.receipt.unwrap()
        );
        assert_eq!(
            restored.submit(CommandId(501), new).unwrap(),
            checked.receipt.unwrap()
        );
        assert_eq!(restored.pending_inputs().steering, [CommandId(501)]);
        let tail = settle().commit(&mut restored).unwrap();
        rows.push(serde_json::to_vec(&tail).unwrap());
        assert_eq!(verify(id, &rows).unwrap().0.checkpoints, 1);
        let fresh = restore(id, &rows).unwrap();
        assert_eq!(fresh.running().unwrap().1, "inspect\nold\nnew");
        assert!(fresh.pending_inputs().steering.is_empty());
    }

    #[test]
    fn guided_preparation_replays_one_steer_at_a_time_across_a_checkpoint() {
        use crate::session::Change;

        fn save(db: &mut Store, journal: &mut Journal, mutation: Mutation) -> Commit {
            let commit = mutation.commit(journal).unwrap();
            db.append(commit.revision - 1, &serde_json::to_vec(&commit).unwrap())
                .unwrap();
            commit
        }

        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let mut journal = prepare(&dir, 124);
        let turn = journal.running().unwrap().0;
        let attempt = journal.attempt + 1;
        let mut db = Store::open(&dir, "benchmark").unwrap();
        for (id, command) in [
            (
                500,
                Command::Steer {
                    turn,
                    text: "first".into(),
                },
            ),
            (
                501,
                Command::Steer {
                    turn,
                    text: "second".into(),
                },
            ),
            (
                502,
                Command::FollowUp {
                    text: "follow-up".into(),
                },
            ),
        ] {
            save(
                &mut db,
                &mut journal,
                Mutation::Submit(CommandId(id), command),
            );
        }

        let guided = |id| {
            Mutation::Guided(
                turn,
                attempt,
                42,
                "input".into(),
                Ledger::default(),
                None,
                id,
            )
        };
        let before = Checkpoint::capture(&journal);
        assert_eq!(
            guided(CommandId(501)).commit(&mut journal),
            Err(Error::Conflict)
        );
        assert_eq!(Checkpoint::capture(&journal), before);
        let commit = save(&mut db, &mut journal, guided(CommandId(500)));
        assert_eq!(commit.revision, 128);
        assert!(commit.checkpoint.is_some());
        assert_eq!(
            commit
                .events
                .iter()
                .map(|event| event.change.clone())
                .collect::<Vec<_>>(),
            [
                Change::Reserved(attempt),
                Change::Steered(CommandId(500)),
                Change::Prepared {
                    bytes: 42,
                    digest: "input".into()
                },
            ]
        );
        assert!(
            commit
                .events
                .iter()
                .all(|event| { event.revision.0 == commit.revision && event.turn == Some(turn) })
        );
        drop(db);

        let (id, rows) = Store::inspect(&dir, "benchmark").unwrap();
        assert_eq!(verify(id, &rows).unwrap().0.checkpoints, 1);
        let mut recovered = restore(id, &rows).unwrap();
        assert_eq!(recovered.running().unwrap().1, "inspect\nfirst");
        assert_eq!(
            recovered.outstanding().unwrap().unwrap().prepared_bytes,
            Some(42)
        );
        assert_eq!(recovered.pending_inputs().steering, [CommandId(501)]);
        assert_eq!(recovered.pending_inputs().follow_ups, [CommandId(502)]);

        let mut db = Store::open(&dir, "benchmark").unwrap();
        save(
            &mut db,
            &mut recovered,
            Mutation::Settle(turn, Ok("answer".into())),
        );
        assert_eq!(recovered.running().unwrap().1, "inspect\nfirst\nsecond");
        assert!(recovered.pending_inputs().steering.is_empty());
        assert_eq!(recovered.pending_inputs().follow_ups, [CommandId(502)]);
        save(
            &mut db,
            &mut recovered,
            Mutation::Prepared(
                turn,
                attempt + 1,
                21,
                "next".into(),
                Ledger::default(),
                None,
            ),
        );
        save(
            &mut db,
            &mut recovered,
            Mutation::Settle(turn, Ok("done".into())),
        );
        drop(db);

        let (same_id, rows) = Store::inspect(&dir, "benchmark").unwrap();
        assert_eq!(same_id, id);
        let (summary, verified) = verify(id, &rows).unwrap();
        assert_eq!(summary.checkpoints, 1);
        let restored = restore(id, &rows).unwrap();
        assert_eq!(restored.snapshot(), verified.snapshot());
        assert_eq!(restored.running().unwrap().1, "follow-up");
        assert!(restored.pending_inputs().follow_ups.is_empty());
        assert_eq!(
            restored
                .events
                .iter()
                .filter_map(|event| match event.change {
                    Change::Steered(id) => Some(id),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            [CommandId(500), CommandId(501)]
        );
        assert!(matches!(
            restored.events.last().unwrap().change,
            Change::Promoted(CommandId(502))
        ));
    }

    #[test]
    fn checkpoint_and_tail_match_full_projection() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let journal = prepare(&dir, 150);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let mut record: Commit = serde_json::from_slice(&rows[127]).unwrap();
        let mut recovered = restore(id, &rows).unwrap();
        assert_eq!(recovered.snapshot(), journal.snapshot());
        assert_eq!(recovered.commands, journal.commands);
        assert_eq!(recovered.running(), journal.running());
        let follow = Mutation::Submit(
            CommandId(999),
            Command::Ask {
                text: "another".into(),
            },
        );
        assert_eq!(
            follow.clone().commit(&mut recovered).unwrap(),
            follow.commit(&mut journal.clone()).unwrap()
        );
        record.checkpoint.as_mut().unwrap().view.revision = crate::session::Revision(0);
        rows[127] = serde_json::to_vec(&record).unwrap();
        assert!(matches!(restore(id, &rows), Err(Error::Conflict)));
    }

    #[tokio::test]
    async fn diagnostic_backup_pins_the_committed_wal_without_transferring_ownership() {
        use crate::session::{Session, Target};
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("live");
        let backup = tmp.path().join("copy");
        let mut journal = prepare(&dir, 150);
        let id = journal.id();
        let mut db = Store::open(&dir, "benchmark").unwrap();
        let submit = Mutation::Submit(
            CommandId(900),
            Command::Ask {
                text: "later".into(),
            },
        );
        let cmd = submit.commit(&mut journal).unwrap();
        db.append(150, &serde_json::to_vec(&cmd).unwrap()).unwrap();
        assert!(fs::metadata(dir.join("state.sqlite3-wal")).unwrap().len() > 32);
        let expected = Session::verify(dir.clone(), id).await.unwrap();
        assert_eq!(expected.checkpoints, 1);
        assert_eq!(expected.revision.0, 151);
        assert!(
            Session::backup(dir.clone(), SessionId(id.0 ^ 1), backup.clone())
                .await
                .is_err()
        );
        assert!(!backup.exists());
        assert!(
            Session::backup(dir.clone(), id, dir.join("nested"))
                .await
                .is_err()
        );
        assert!(!dir.join("nested").exists());
        let report = Session::backup(dir.clone(), id, backup.clone())
            .await
            .unwrap();
        assert_eq!(report.verified, expected);
        let saved = journal.clone();
        let turn = journal.running().unwrap().0;
        let reserve = Mutation::Reserve(turn, 51).commit(&mut journal).unwrap();
        db.append(151, &serde_json::to_vec(&reserve).unwrap())
            .unwrap();
        assert_eq!(
            Session::verify(dir.clone(), id).await.unwrap().revision.0,
            152
        );
        drop(db);
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(
            Session::verify_backup(backup.clone(), id).await.unwrap(),
            report
        );
        let mut after = None;
        loop {
            let page = Session::backup_history(backup.clone(), id, after.clone())
                .await
                .unwrap();
            assert_eq!(page, saved.history(after.as_ref()).unwrap());
            if !page.more {
                assert_eq!(page.next, expected.cursor);
                break;
            }
            after = Some(page.next);
        }
        assert!(after.is_some());
        let later = journal.snapshot().cursor;
        assert_eq!(
            Session::backup_history(backup.clone(), id, Some(later)).await,
            Err(Error::ExpiredCursor)
        );
        let file = backup.join("diagnostic.sqlite3");
        assert_eq!(
            blake3::hash(&fs::read(&file).unwrap()).to_hex().as_str(),
            report.digest
        );
        assert!(Store::acquire(&backup, "benchmark", Some(Target::New)).is_err());
        fs::rename(file, backup.join("state.sqlite3")).unwrap();
        assert!(Store::acquire(&backup, "benchmark", Some(Target::Existing(id))).is_err());
        assert!(Session::verify(backup, id).await.is_err());
    }

    #[tokio::test]
    async fn compare_backup_preserves_the_saved_attempt_as_the_live_journal_advances() {
        use crate::session::Session;
        use std::fs;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("live");
        let backup = tmp.path().join("copy");
        let mut journal = prepare(&dir, 1);
        let id = journal.id();
        let turn = journal.running().unwrap().0;
        let mut alternate = journal.clone();
        let different = Mutation::Prepared(turn, 1, 6, "input".into(), Ledger::default(), None)
            .commit(&mut alternate)
            .unwrap();
        let mut db = Store::open(&dir, "benchmark").unwrap();
        let reserved = Mutation::Prepared(turn, 1, 5, "input".into(), Ledger::default(), None)
            .commit(&mut journal)
            .unwrap();
        db.append(1, &serde_json::to_vec(&reserved).unwrap())
            .unwrap();
        assert!(fs::metadata(dir.join("state.sqlite3-wal")).unwrap().len() > 32);
        let saved = journal.outstanding().unwrap().unwrap();
        assert_eq!(
            (saved.turn, saved.attempt, saved.prepared_bytes),
            (turn, 1, Some(5))
        );
        assert_eq!(saved.reserved_at, reserved.events[0].revision);
        assert_eq!(saved.reserved_cursor, reserved.events[0].cursor);
        let report = Session::backup(dir.clone(), id, backup.clone())
            .await
            .unwrap();
        assert_eq!(
            report.verified,
            Session::verify(dir.clone(), id).await.unwrap()
        );

        let equal = Session::compare_backup(backup.clone(), id, dir.clone())
            .await
            .unwrap();
        assert_eq!(equal.backup, report);
        assert_eq!(equal.later_revisions, 0);
        assert_eq!(equal.outstanding, Some(saved.clone()));
        assert_eq!(
            equal.live,
            Session::outstanding(dir.clone(), id).await.unwrap()
        );
        assert_eq!(equal.live.revision, report.verified.revision);
        assert_eq!(equal.live.cursor, report.verified.cursor);
        assert_eq!(equal.live.outstanding, equal.outstanding);

        let settled = Mutation::Settle(turn, Ok("done".into()))
            .commit(&mut journal)
            .unwrap();
        db.append(2, &serde_json::to_vec(&settled).unwrap())
            .unwrap();
        let advanced = Session::compare_backup(backup.clone(), id, dir.clone())
            .await
            .unwrap();
        assert_eq!(advanced.backup, report);
        assert_eq!(advanced.later_revisions, 1);
        assert_eq!(advanced.outstanding, Some(saved));
        assert_eq!(
            advanced.live,
            Session::outstanding(dir.clone(), id).await.unwrap()
        );
        assert!(advanced.live.outstanding.is_none());
        assert_eq!(advanced.live.revision, journal.head());
        assert_eq!(advanced.live.cursor, journal.snapshot().cursor);
        assert_eq!(advanced.live.revision.0, report.verified.revision.0 + 1);
        assert_ne!(advanced.live.cursor, report.verified.cursor);
        assert_eq!(
            Session::verify_backup(backup.clone(), id).await.unwrap(),
            report
        );

        // Both histories replay at the same position, but their contents differ.
        let path = backup.join("diagnostic.sqlite3");
        let original = tmp.path().join("original");
        fs::copy(&path, &original).unwrap();
        Store::replace_backup_row(&backup, 2, &serde_json::to_vec(&different).unwrap());
        let divergent = Session::verify_backup(backup.clone(), id).await.unwrap();
        assert_eq!(divergent.verified, report.verified);
        assert_ne!(divergent.digest, report.digest);
        assert_eq!(
            alternate.outstanding().unwrap().unwrap().prepared_bytes,
            Some(6)
        );
        assert!(
            Session::compare_backup(backup.clone(), id, dir)
                .await
                .is_err()
        );

        // Rotate a complete copy after replay. A report must never combine
        // one generation's attempt with the digest of its replacement.
        let swapped = Store::diagnostic(&backup, id, None, |rows| {
            let (verified, state) = verify(id.0, rows)?;
            assert_eq!(state.outstanding()?.unwrap().prepared_bytes, Some(6));
            fs::rename(original, &path).unwrap();
            Ok(verified)
        });
        assert!(swapped.is_err(), "accepted a rotated backup {swapped:?}");
    }

    #[tokio::test]
    async fn diagnostic_backup_is_visible_only_after_publication() {
        use crate::session::Session;
        use std::{env, process::Command as Process};
        if let Some(root) = env::var_os("KAJI_BACKUP_FIXTURE") {
            let root = PathBuf::from(root);
            let id = env::var("KAJI_BACKUP_SESSION").unwrap().parse().unwrap();
            Session::backup(root.join("state"), id, root.join("copy"))
                .await
                .unwrap();
            panic!("expected exit during backup");
        }
        for (phase, published) in [
            ("copied", false),
            ("verified", false),
            ("renamed", true),
            ("published", true),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().join("state");
            let copy = tmp.path().join("copy");
            let id = prepare(&dir, 6).id();
            let original = Session::verify(dir.clone(), id).await.unwrap();
            let out = Process::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "journal::writer::tests::diagnostic_backup_is_visible_only_after_publication",
                ])
                .env("KAJI_BACKUP_FIXTURE", tmp.path())
                .env("KAJI_BACKUP_SESSION", id.to_string())
                .env("KAJI_TEST_CUT", format!("backup-{phase}-0"))
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(71), "{out:?}");
            assert_eq!(copy.join("diagnostic.sqlite3").exists(), published);
            assert_eq!(copy.join("diagnostic.pending").exists(), !published);
            assert_eq!(
                Session::backup(dir.clone(), id, copy.clone()).await,
                Err(Error::Conflict)
            );
            let saved = Session::verify_backup(copy, id).await;
            if published {
                assert_eq!(saved.unwrap().verified, original);
            } else {
                assert!(saved.is_err());
            }
            assert_eq!(Session::verify(dir, id).await.unwrap(), original);
        }
    }

    #[tokio::test]
    async fn full_replay_detects_inconsistencies_before_the_latest_checkpoint() {
        use crate::session::Session;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("project");
        let journal = prepare(&dir, 300);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let checked = Session::verify(dir.clone(), journal.id()).await.unwrap();
        assert_eq!(checked.cursor, journal.snapshot().cursor);
        assert_eq!(checked.revision, journal.head());
        assert_eq!(
            (checked.checkpoints, checked.commands, checked.events),
            (2, 100, 300)
        );
        let copy = tmp.path().join("copy");
        Session::backup(dir.clone(), journal.id(), copy.clone())
            .await
            .unwrap();
        assert!(Session::verify(dir, SessionId(id ^ 1)).await.is_err());

        // Each edit is invisible to fast restore. Even a request at the
        // end of the backup must detect the earlier inconsistency.
        for index in [0, 2, 127] {
            let mut record: Commit = serde_json::from_slice(&rows[index]).unwrap();
            match index {
                0 => record.receipt.as_mut().unwrap().turn = None,
                2 => record.events[0].change = crate::session::Change::Stopped,
                _ => record.checkpoint.as_mut().unwrap().prompt.push_str("extra"),
            }
            let original =
                std::mem::replace(&mut rows[index], serde_json::to_vec(&record).unwrap());
            assert!(restore(id, &rows).is_ok());
            assert!(matches!(verify(id, &rows), Err(Error::Conflict)));
            let seq = index as i64 + 1;
            Store::replace_backup_row(&copy, seq, &rows[index]);
            assert_eq!(
                Session::backup_history(copy.clone(), journal.id(), Some(checked.cursor.clone()))
                    .await,
                Err(Error::Conflict)
            );
            Store::replace_backup_row(&copy, seq, &original);
            rows[index] = original;
        }
        assert!(
            Session::backup_history(copy, journal.id(), Some(checked.cursor.clone()))
                .await
                .unwrap()
                .events
                .is_empty()
        );
        assert_eq!(verify(id, &rows).unwrap().0, checked);
    }

    #[tokio::test]
    async fn trace_windows_cross_checkpoints_without_absolute_positions() {
        use crate::session::Session;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("project");
        let journal = prepare(&dir, 300);
        let trace = |after, through| Session::trace_json(dir.clone(), journal.id(), after, through);
        assert_eq!(trace(None, None).await, Err(Error::Denied));
        let foreign = Journal::persistent(SessionId(journal.id().0 ^ 1)).cursor(0);
        assert_eq!(trace(None, Some(foreign)).await, Err(Error::ExpiredCursor));
        let json = trace(Some(journal.cursor(44)), None).await.unwrap();
        let bundle: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(bundle["from_origin"], false);
        assert_eq!(bundle["through_head"], true);
        let rows = bundle["events"].as_array().unwrap();
        assert_eq!(rows.len(), 256);
        assert_eq!(rows[0]["commit"], 1);
        assert_eq!(rows[0]["turn"], 1);
        assert_eq!(rows[0]["kind"], "answer");
        assert_eq!(rows[255]["seq"], 256);
        let text = std::str::from_utf8(&json).unwrap();
        let (_, payload) = text.split_once("\"events\":").unwrap();
        let (bytes, _) = payload.rsplit_once(",\"blake3\":").unwrap();
        assert_eq!(
            bundle["blake3"],
            blake3::hash(bytes.as_bytes()).to_hex().as_str()
        );
        let first = trace(None, Some(journal.cursor(3))).await.unwrap();
        let last = trace(Some(journal.cursor(297)), None).await.unwrap();
        let first: serde_json::Value = serde_json::from_slice(&first).unwrap();
        let last: serde_json::Value = serde_json::from_slice(&last).unwrap();
        assert_eq!(first["events"], last["events"]);
        assert_eq!(first["blake3"], last["blake3"]);
        assert_eq!(
            Session::verify(dir, journal.id()).await.unwrap().events,
            300
        );
    }

    #[test]
    fn stop_at_checkpoint_needs_live_confirmation_of_an_unsent_attempt() {
        use crate::session::Status;

        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let mut journal = prepare(&dir, 124);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let turn = journal.running().unwrap().0;
        for mutation in [
            Mutation::Submit(CommandId(200), Command::FollowUp { text: "one".into() }),
            Mutation::Submit(CommandId(201), Command::FollowUp { text: "two".into() }),
            Mutation::Prepared(turn, 42, 5, "input".into(), Ledger::default(), None),
            Mutation::Submit(CommandId(202), Command::Stop { turn }),
        ] {
            rows.push(serde_json::to_vec(&mutation.commit(&mut journal).unwrap()).unwrap());
        }
        assert_eq!(rows.len(), 128);
        let mut crashed = restore(id, &rows).unwrap();
        crashed.recover();
        assert_eq!(crashed.snapshot().status, Status::Uncertain(turn));

        let confirmed = Mutation::NotSent(turn, 42).commit(&mut journal).unwrap();
        rows.push(serde_json::to_vec(&confirmed).unwrap());
        assert_eq!(journal.snapshot().status, Status::Held(turn));
        assert_eq!(restore(id, &rows).unwrap().snapshot(), journal.snapshot());
        assert_eq!(verify(id, &rows).unwrap().1.snapshot(), journal.snapshot());
    }

    #[test]
    fn late_usage_crosses_a_checkpoint_without_changing_the_execution_receipt() {
        use crate::session::ReviewedUsage;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let mut journal = prepare(&dir, 121);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let turn = journal.running().unwrap().0;
        let mut save = |journal: &mut Journal, mutation: Mutation| {
            let commit = mutation.commit(journal).unwrap();
            rows.push(serde_json::to_vec(&commit).unwrap());
        };
        let prepared = |n| Mutation::Prepared(turn, n, 5, "input".into(), Ledger::default(), None);
        let mut bare = journal.clone();
        bare.reserve(turn, 41).unwrap();
        bare.recover();
        save(&mut journal, prepared(41));
        let report = ReviewedUsage {
            turn,
            attempt: 41,
            reserved_cursor: journal.outstanding().unwrap().unwrap().reserved_cursor,
            report_digest: "b".repeat(64),
            input: 7,
            output: 2,
            cache: None,
        };
        assert_eq!(journal.check_report(&report), Err(Error::Conflict));
        assert_eq!(bare.check_report(&report), Err(Error::Conflict));
        let mut stopped = journal.clone();
        stopped.not_sent(turn, 41).unwrap();
        assert_eq!(stopped.check_report(&report), Err(Error::Conflict));
        let mut inline = journal.clone();
        inline
            .model_failure(turn, "interrupted", TokenUsage(7, 2, None))
            .unwrap();
        assert_eq!(inline.check_report(&report), Err(Error::Conflict));

        save(&mut journal, Mutation::ResponseBound(turn, 41, [0xab; 32]));
        save(&mut journal, Mutation::Recover);
        let expected = journal.head();
        save(
            &mut journal,
            Mutation::Submit(
                CommandId(201),
                Command::ReplaceUncertain {
                    turn,
                    attempt: 41,
                    expected,
                },
            ),
        );
        save(&mut journal, prepared(42));
        save(
            &mut journal,
            Mutation::Terminal(
                turn,
                Terminal {
                    text: "done".into(),
                    calls: vec![],
                    usage: Some(TokenUsage(10, 3, None)),
                },
            ),
        );
        let execution = journal.execution_receipt();
        for invalid in [
            ReviewedUsage {
                attempt: 42,
                ..report.clone()
            },
            ReviewedUsage {
                turn: TurnId(1),
                ..report.clone()
            },
            ReviewedUsage {
                report_digest: "A".repeat(64),
                ..report.clone()
            },
            ReviewedUsage {
                reserved_cursor: Journal::persistent(SessionId(99)).cursor(1),
                ..report.clone()
            },
        ] {
            assert!(journal.check_report(&invalid).is_err());
        }
        let command = Command::RecordUsage(report);
        let request = CommandId(202);
        save(&mut journal, Mutation::Submit(request, command.clone()));
        assert_eq!(journal.execution_receipt(), execution);
        assert!(journal.outstanding().unwrap().is_none());
        save(
            &mut journal,
            Mutation::Submit(
                CommandId(203),
                Command::Ask {
                    text: "next".into(),
                },
            ),
        );
        let next = journal.running().unwrap().0;
        save(&mut journal, Mutation::Settle(next, Ok("next".into())));

        let (summary, verified) = verify(id, &rows).unwrap();
        assert_eq!(summary.checkpoints, 1);
        let mut restored = restore(id, &rows).unwrap();
        assert_eq!(
            restored.submit(request, command).unwrap(),
            journal.receipt(request).unwrap()
        );
        assert_eq!(restored.snapshot(), verified.snapshot());
        assert!(restored.events.iter().any(|event| event.change
            == crate::session::Change::ResponseBound {
                attempt: 41,
                digest: [0xab; 32]
            }));
        let totals = restored.usage().unwrap();
        assert_eq!(totals, verified.usage().unwrap());
        assert_eq!((totals.input_tokens, totals.output_tokens), (17, 5));
        assert_eq!((totals.reports, totals.reviewed_reports), (2, 1));
        assert!(totals.reconciliation_required);
    }

    #[test]
    fn checked_follow_up_keeps_its_guard_and_receipt_across_a_checkpoint() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let mut journal = prepare(&dir, 127);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let turn = journal.running().unwrap().0;
        let command = Command::FollowUpAt {
            turn,
            expected: journal.head(),
            text: "next".into(),
        };
        let key = CommandId(500);
        let admission = Mutation::Submit(key, command.clone())
            .commit(&mut journal)
            .unwrap();
        rows.push(serde_json::to_vec(&admission).unwrap());
        let (summary, mut restored) = verify(id, &rows).unwrap();
        assert_eq!(summary.checkpoints, 1);
        assert_eq!(
            restored.submit(key, command).unwrap(),
            admission.receipt.unwrap()
        );
        let changed = Command::FollowUpAt {
            turn,
            expected: restored.head(),
            text: "next".into(),
        };
        assert_eq!(restored.submit(key, changed), Err(Error::Conflict));
        assert_eq!(restored.pending_inputs(), journal.pending_inputs());
        assert_eq!(restored.pending_inputs().follow_ups, [key]);
    }

    #[test]
    fn legacy_http_429_preserves_approved_receipts_across_a_checkpoint() {
        use crate::session::Http429;
        use std::time::{Duration, UNIX_EPOCH};
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let mut journal = prepare(&dir, 124);
        let (id, mut rows) = Store::inspect(&dir, "benchmark").unwrap();
        let turn = journal.running().unwrap().0;
        let legacy = r#"{"retry_after_seconds":17}"#;
        let rate: Http429 = serde_json::from_str(legacy).unwrap();
        assert_eq!(serde_json::to_string(&rate).unwrap(), legacy);
        for m in [
            Mutation::Prepared(turn, 42, 5, "input".into(), Ledger::default(), None),
            Mutation::Submit(CommandId(500), Command::FollowUp { text: "one".into() }),
            Mutation::Submit(CommandId(501), Command::FollowUp { text: "two".into() }),
            Mutation::Http429(turn, rate),
        ] {
            rows.push(serde_json::to_vec(&m.commit(&mut journal).unwrap()).unwrap());
        }
        let (summary, restored) = verify(id, &rows).unwrap();
        assert_eq!(summary.checkpoints, 1);
        let hold = restored.outstanding().unwrap().unwrap();
        assert!(
            !hold
                .http_429
                .unwrap()
                .delay_elapsed(UNIX_EPOCH + Duration::from_secs(500))
        );

        // A historical approval remains a fact even though a new one
        // would need timing evidence that the old record cannot provide.
        let cmd = Command::ReplaceUncertain {
            turn,
            attempt: 42,
            expected: restored.head(),
        };
        let approval = Mutation::Submit(CommandId(502), cmd.clone())
            .commit(&mut journal)
            .unwrap();
        rows.push(serde_json::to_vec(&approval).unwrap());
        let (_, mut reopened) = verify(id, &rows).unwrap();
        assert_eq!(
            reopened.submit(CommandId(502), cmd).unwrap(),
            approval.receipt.unwrap()
        );
        assert_eq!(reopened.snapshot(), journal.snapshot());
    }

    #[tokio::test]
    async fn http_429_survives_reopen_without_releasing_the_reservation() {
        use crate::session::{Change, Http429, Session, Status};
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let id = prepare(&dir, 1).id();
        let (writer, mut journal) = Writer::open(dir.clone(), "benchmark".into()).await.unwrap();
        let turn = journal.running().unwrap().0;
        use std::time::{Duration, UNIX_EPOCH};
        let observed = UNIX_EPOCH + Duration::from_millis(100_001);
        let rate = Http429::observed(Some(17), observed);
        assert_eq!(rate.not_before_unix_sec, Some(118));
        let observation = Mutation::Http429(turn, rate);
        assert_eq!(observation.apply(&mut journal), Err(Error::Conflict));
        let prepared = Mutation::Prepared(turn, 1, 5, "input".into(), Ledger::default(), None);
        writer.append(&mut journal, prepared).await.unwrap();
        writer
            .append(&mut journal, observation.clone())
            .await
            .unwrap();
        writer.close().await.unwrap();
        let snapshot = journal.snapshot();
        assert_eq!(snapshot.status, Status::Uncertain(turn));
        let events = &snapshot.recent;
        let [.., observed, held] = events.as_slice() else {
            panic!()
        };
        assert_eq!(observed.change, Change::Http429(rate));
        assert_eq!(held.change, Change::ReconciliationRequired);
        assert_eq!(observed.revision, held.revision);
        let view = Session::outstanding(dir.clone(), id).await.unwrap();
        let attempt = view.outstanding.unwrap();
        assert_eq!(attempt.http_429, Some(rate));
        assert!(attempt.reconciliation_required && attempt.usage.is_none());
        let usage = Session::usage(dir.clone(), id).await.unwrap();
        assert_eq!(
            (usage.reservations, usage.reports, usage.outstanding),
            (1, 0, Some(1))
        );
        let (writer, mut restored) = Writer::open(dir, "benchmark".into()).await.unwrap();
        let reopened = restored.outstanding().unwrap().unwrap().http_429.unwrap();
        assert_eq!(reopened, rate);
        assert!(!reopened.delay_elapsed(UNIX_EPOCH + Duration::from_millis(117_999)));
        assert!(reopened.delay_elapsed(UNIX_EPOCH + Duration::from_secs(118)));
        assert_eq!(observation.apply(&mut restored), Err(Error::Conflict));
        let resume = Command::Resume {
            turn,
            expected: snapshot.revision,
        };
        assert_eq!(restored.submit(CommandId(2), resume), Err(Error::Conflict));
        assert_eq!(restored.snapshot(), snapshot);
        writer.close().await.unwrap();
    }

    #[tokio::test]
    async fn outstanding_attempt_survives_checkpoint_and_interruption() {
        use crate::session::{CacheCounters, CacheSummary, Session};
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let id = prepare(&dir, 124).id();
        let initial = Session::outstanding(dir.clone(), id).await.unwrap();
        assert!(initial.outstanding.is_none());
        let (writer, mut journal) = Writer::open(dir.clone(), "benchmark".into()).await.unwrap();
        let turn = journal.running().unwrap().0;
        let next = journal.events.len();
        let prepared = Mutation::Prepared(turn, 42, 5, "input".into(), Ledger::default(), None);
        writer.append(&mut journal, prepared).await.unwrap();
        for i in 200..232 {
            let follow = Command::FollowUp {
                text: "next".into(),
            };
            writer
                .append(&mut journal, Mutation::Submit(CommandId(i), follow))
                .await
                .unwrap();
        }
        let reserved = &journal.events[next];
        assert!(!journal.snapshot().recent.contains(reserved));
        let head = Session::verify(dir.clone(), id).await.unwrap();
        assert_eq!(head.checkpoints, 1);
        let view = Session::outstanding(dir.clone(), id).await.unwrap();
        assert_eq!(view.revision, head.revision);
        assert_eq!(view.cursor, head.cursor);
        let running = view.outstanding.unwrap();
        assert_eq!((running.attempt, running.turn), (42, turn));
        assert_eq!(running.reserved_at, reserved.revision);
        assert_eq!(running.reserved_cursor, reserved.cursor);
        assert_eq!(running.prepared_bytes, Some(5));
        assert!(!running.reconciliation_required);
        assert!(running.usage.is_none());
        assert_eq!(Session::verify(dir.clone(), id).await.unwrap(), head);

        let report = TokenUsage(
            0,
            0,
            Some(CacheCounters {
                hits: Some(0),
                ..Default::default()
            }),
        );
        let interrupted = Mutation::ModelFailure(turn, "interrupted".into(), report);
        writer.append(&mut journal, interrupted).await.unwrap();
        writer.close().await.unwrap();
        let view = Session::outstanding(dir.clone(), id).await.unwrap();
        let pending = view.outstanding.unwrap();
        assert_eq!(pending.reserved_cursor, running.reserved_cursor);
        assert_eq!(pending.prepared_bytes, running.prepared_bytes);
        assert!(pending.reconciliation_required);
        let usage = pending.usage.unwrap();
        assert_eq!((usage.input, usage.output), (0, 0));
        assert_eq!(
            usage.cache,
            CacheSummary {
                classified_reports: 1,
                ..Default::default()
            }
        );

        let legacy = root.path().join("legacy");
        let other = prepare(&legacy, 2).id();
        assert!(Session::outstanding(dir, other).await.is_err());
        let view = Session::outstanding(legacy, other).await.unwrap();
        assert_eq!(view.outstanding.unwrap().prepared_bytes, None);
    }

    #[tokio::test]
    async fn usage_totals_include_reservations_before_the_latest_checkpoint() {
        use crate::session::Session;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let journal = prepare(&dir, 150);
        let usage = Session::usage(dir.clone(), journal.id()).await.unwrap();
        assert_eq!(usage.cursor, journal.snapshot().cursor);
        assert_eq!(
            (usage.reservations, usage.reports, usage.missing_reports),
            (50, 0, 50)
        );
        assert_eq!(usage.first_missing, Some(1));
        assert_eq!(usage.outstanding, None);
        let other = prepare(&root.path().join("other"), 3);
        assert!(Session::usage(dir, other.id()).await.is_err());
    }

    #[tokio::test]
    async fn changes_shrink_whole_pages_and_resume_through_a_checkpoint() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let journal = prepare(&dir, 150);
        let page = |after, limit| Writer::changes(dir.clone(), journal.id(), after, limit);
        let first = journal.trace_json(None, Some(&journal.cursor(16))).unwrap();
        assert_eq!(page("start".into(), 1).await, Err(Error::Denied));
        let (small, mut token) = page("start".into(), first.len()).await.unwrap();
        assert_eq!(small.unwrap().as_bytes(), first);
        // The first 16 events shift a 32-event page across commit 128.
        for (start, end) in [(16, 48), (48, 80), (80, 112), (112, 144), (144, 150)] {
            let expected = journal
                .trace_json(Some(&journal.cursor(start)), Some(&journal.cursor(end)))
                .unwrap();
            let (trace, next) = page(token, 32768).await.unwrap();
            assert_eq!(trace.unwrap().as_bytes(), expected);
            token = next;
        }
        assert_eq!(
            page(token.clone(), 32768).await.unwrap(),
            (None, token.clone())
        );
        // Even an empty poll must recheck commits before the checkpoint.
        let db = rusqlite::Connection::open(dir.join("state.sqlite3")).unwrap();
        assert_eq!(
            db.execute("UPDATE commits SET payload=x'00' WHERE seq=1", [])
                .unwrap(),
            1
        );
        assert_eq!(page(token, 32768).await, Err(Error::Denied));
    }

    #[tokio::test]
    async fn read_only_pages_survive_reopening_across_a_checkpoint() {
        use crate::session::Session;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let journal = prepare(&dir, 150);
        let mut events = Vec::new();
        let mut after = None;
        loop {
            let page = Session::history(dir.clone(), journal.id(), after)
                .await
                .unwrap();
            assert!(!page.events.is_empty());
            assert_eq!(page.events.last().unwrap().cursor, page.next);
            events.extend(page.events);
            if !page.more {
                break;
            }
            after = Some(page.next);
        }
        assert_eq!(events, journal.events);
        let other = root.path().join("another");
        let second = prepare(&other, 3);
        assert_eq!(
            Session::history(other, second.id(), Some(events[0].cursor.clone())).await,
            Err(Error::ExpiredCursor)
        );
    }

    #[test]
    fn legacy_positions_survive_until_the_next_commit() {
        let mut j = Journal::persistent(SessionId(9));
        j.commit_version = 1;
        let first = Mutation::Submit(
            CommandId(1),
            Command::Ask {
                text: "test".into(),
            },
        )
        .commit(&mut j)
        .unwrap();
        assert_eq!(first.version, 1);
        let mut restored = restore(9, &[serde_json::to_vec(&first).unwrap()]).unwrap();
        assert_eq!(restored.snapshot(), j.snapshot());
        let turn = restored.running().unwrap().0;
        assert_eq!(
            Mutation::Reserve(turn, 1)
                .commit(&mut restored)
                .unwrap()
                .version,
            2
        );
    }

    #[tokio::test]
    #[ignore = "host-sensitive release benchmark"]
    async fn recover_thousand_events() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("project");
        let prepared = prepare(&dir, 1000);
        let expected = prepared.snapshot();
        if let Some(bin) = std::env::var_os("KAJI_BENCH_CLI") {
            let mut times = Vec::new();
            for i in 0..35 {
                let start = std::time::Instant::now();
                let output = std::process::Command::new(&bin)
                    .args([
                        "session",
                        "show",
                        &prepared.id().to_string(),
                        "--json",
                        "--state-dir",
                    ])
                    .arg(&dir)
                    .env_clear()
                    .output()
                    .unwrap();
                let elapsed = start.elapsed().as_micros();
                assert!(output.status.success());
                let text = String::from_utf8(output.stdout).unwrap();
                assert!(text.contains(expected.cursor.as_str()));
                if i >= 5 {
                    times.push(elapsed)
                }
            }
            println!("show microseconds {times:?}");
            times.sort_unstable();
            println!("show p95 {} us", times[28]);
            assert!(times[28] <= 500_000);
        }
        let mut samples = Vec::new();
        for i in 0..35 {
            let start = std::time::Instant::now();
            let (writer, journal) = Writer::open(dir.clone(), "benchmark".into()).await.unwrap();
            let elapsed = start.elapsed().as_micros();
            assert_eq!(journal.snapshot(), expected);
            writer.close().await.unwrap();
            if i >= 5 {
                samples.push(elapsed);
            }
        }
        println!("recovery microseconds {samples:?}");
        samples.sort_unstable();
        println!(
            "median {} p95 {} us",
            (samples[14] + samples[15]) / 2,
            samples[28]
        );
        assert!(samples[28] <= 500_000);
    }
}
