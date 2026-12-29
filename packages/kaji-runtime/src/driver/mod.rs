use crate::{
    actions::Memory,
    composition::{Profile, Resolved, Services},
    journal::{
        Journal,
        writer::{Mutation, Writer},
    },
    model::{Request, ResponseStart, Scripted},
    session::{
        Command, CommandId, Committed, Cursor, Error, Feed, Preview, Receipt, SessionHandle,
        SessionId, Snapshot,
    },
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

mod effects;
#[cfg(test)]
mod hosting_tests;

const ADMISSIONS: usize = 32;
const STOPS: usize = 8;
const PREVIEWS: usize = 32;

/// Owns one local session. Call shutdown to wait for all supervised work.
pub struct Session {
    composition: String,
    id: SessionId,
    client: Client,
    cancel: CancellationToken,
    owner: Option<JoinHandle<Result<(), Error>>>,
}

impl Session {
    /// Open an isolated, offline workspace with a fixed model response.
    /// No state survives shutdown. Requires a running Tokio runtime.
    pub async fn scripted(answer: String) -> Result<Self, Error> {
        Self::start(Profile::new(Arc::new(Memory), Arc::new(Scripted(answer)))).await
    }

    pub(crate) async fn start(profile: Profile) -> Result<Self, Error> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let profile = profile.resolve().map_err(|_| Error::Denied)?;
        let id = SessionId(NEXT.fetch_add(1, Ordering::Relaxed).into());
        let writer = (profile.writer)(id).map_err(|_| Error::Closed)?;
        Self::launch(profile, writer, None).await
    }

    fn binding(answer: &str) -> String {
        format!("scripted-v1:{}", blake3::hash(answer.as_bytes()))
    }

    /// Open or recover one scripted session in a private directory. Opening
    /// never sends a request. Pending reservations require reconciliation.
    pub async fn scripted_at(dir: std::path::PathBuf, answer: String) -> Result<Self, Error> {
        let binding = Self::binding(&answer);
        let profile = Profile::new(Arc::new(Memory), Arc::new(Scripted(answer)))
            .resolve()
            .map_err(|_| Error::Denied)?;
        let (writer, mut state) = Writer::open(dir, binding).await?;
        if state.needs_hold() {
            writer.append(&mut state, Mutation::Recover).await?;
        }
        let disk = Some((writer, state.clone()));
        Self::launch(profile, state, disk).await
    }

    /// Read without activating a profile, acquiring ownership or migrating.
    pub async fn inspect_scripted(
        dir: std::path::PathBuf,
        answer: &str,
    ) -> Result<Snapshot, Error> {
        Writer::inspect(dir, Self::binding(answer)).await
    }

    async fn launch(
        profile: Resolved,
        writer: Journal,
        disk: Option<(Writer, Journal)>,
    ) -> Result<Self, Error> {
        let id = writer.id();
        let cancel = CancellationToken::new();
        let services = profile.activate(&cancel).await.map_err(|_| Error::Denied)?;
        let composition = services.report(disk.is_some());
        let (journal, view) = watch::channel(writer);
        let (commands, admissions) = mpsc::channel(ADMISSIONS);
        let (stop, stops) = mpsc::channel(STOPS);
        let (previews, _) = broadcast::channel(PREVIEWS);
        let pending = Pending::default();
        let client = Client {
            pending: pending.clone(),
            commands,
            stop,
            view,
            previews: previews.downgrade(),
        };
        let owner = Owner {
            disk,
            pending,
            services,
            journal,
            admissions,
            stops,
            previews,
            observed: None,
            response_start: None,
            cancel: cancel.clone(),
        };
        Ok(Self {
            composition,
            id,
            client,
            cancel,
            owner: Some(tokio::spawn(owner.run())),
        })
    }

    /// Activated service kinds only. Contains no paths, credentials or prompts.
    pub fn composition(&self) -> &str {
        &self.composition
    }

    pub fn id(&self) -> SessionId {
        self.id
    }

    /// Inspect the live owner's committed queue IDs and current revision.
    pub fn queued(&self) -> crate::session::PendingInputs {
        self.client.view.borrow().pending_inputs()
    }

    pub fn handle(&self) -> impl SessionHandle + use<> {
        self.client.clone()
    }

    #[cfg(all(
        feature = "fix",
        feature = "guest",
        feature = "deepseek",
        target_os = "linux"
    ))]
    pub(crate) fn returned_reads(&self) -> Result<Vec<crate::session::EvidenceId>, Error> {
        let turn = Arc::clone(&self.client.view.borrow().turn);
        Ok(turn
            .returned_reads()?
            .into_iter()
            .map(|(id, _)| id)
            .collect())
    }

    /// Completion certifies that the owner joined its model task.
    pub async fn shutdown(mut self) -> Result<(), Error> {
        self.cancel.cancel();
        self.owner
            .take()
            .ok_or(Error::Closed)?
            .await
            .map_err(|_| Error::Unconfirmed)?
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

type Decision = Option<Result<Receipt, Error>>;
type Pending = Arc<Mutex<HashMap<CommandId, (Command, watch::Receiver<Decision>)>>>;

struct Admission {
    id: CommandId,
    command: Command,
    reply: watch::Sender<Decision>,
}

#[derive(Clone)]
struct Client {
    pending: Pending,
    commands: mpsc::Sender<Admission>,
    stop: mpsc::Sender<Admission>,
    view: watch::Receiver<Journal>,
    previews: broadcast::WeakSender<Preview>,
}

impl SessionHandle for Client {
    type Events = Events;
    type Previews = Previews;
    async fn submit(&self, id: CommandId, command: Command) -> Result<Receipt, Error> {
        let mut rx = {
            let mut pending = self.pending.lock().map_err(|_| Error::Closed)?;
            if let Some((original, decision)) = pending.get(&id) {
                if original != &command {
                    return Err(Error::Conflict);
                }
                decision.clone()
            } else {
                if let Some(result) = self.view.borrow().lookup(id, &command) {
                    return result;
                }
                let queue = if matches!(command, Command::Stop { .. }) {
                    &self.stop
                } else {
                    &self.commands
                };
                let (reply, rx) = watch::channel(None);
                queue
                    .try_send(Admission {
                        id,
                        command: command.clone(),
                        reply,
                    })
                    .map_err(|err| match err {
                        mpsc::error::TrySendError::Full(_) => Error::Busy,
                        mpsc::error::TrySendError::Closed(_) => Error::Closed,
                    })?;
                pending.insert(id, (command, rx.clone()));
                rx
            }
        };
        rx.wait_for(Option::is_some)
            .await
            .map_err(|_| Error::Unconfirmed)?
            .clone()
            .ok_or(Error::Unconfirmed)?
    }
    async fn receipt(&self, id: CommandId) -> Result<Option<Receipt>, Error> {
        Ok(self.view.borrow().receipt(id))
    }
    async fn snapshot(&self) -> Result<Snapshot, Error> {
        Ok(self.view.borrow().snapshot())
    }
    fn subscribe(&self, after: Option<Cursor>) -> Events {
        Events {
            view: self.view.clone(),
            after,
        }
    }
    fn previews(&self) -> Previews {
        Previews(self.previews.upgrade().map(|tx| tx.subscribe()))
    }
}

struct Events {
    view: watch::Receiver<Journal>,
    after: Option<Cursor>,
}
impl Feed<Committed> for Events {
    async fn next(&mut self) -> Result<Option<Committed>, Error> {
        loop {
            // Mark the notification seen under the same guard as the read.
            let event = self.view.borrow_and_update().next(self.after.as_ref())?;
            if let Some(event) = event {
                self.after = Some(event.cursor.clone());
                return Ok(Some(event));
            }
            if self.view.changed().await.is_err() {
                return Ok(None);
            }
        }
    }
}
struct Previews(Option<broadcast::Receiver<Preview>>);
impl Feed<Preview> for Previews {
    async fn next(&mut self) -> Result<Option<Preview>, Error> {
        let Some(rx) = &mut self.0 else {
            return Ok(None);
        };
        loop {
            match rx.recv().await {
                Ok(item) => return Ok(Some(item)),
                Err(broadcast::error::RecvError::Closed) => return Ok(None),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
            }
        }
    }
}

struct Owner {
    disk: Option<(Writer, Journal)>,
    pending: Pending,
    services: Services,
    journal: watch::Sender<Journal>,
    admissions: mpsc::Receiver<Admission>,
    stops: mpsc::Receiver<Admission>,
    previews: broadcast::Sender<Preview>,
    observed: Option<(crate::session::TurnId, crate::model::ObservedUsage)>,
    response_start: Option<oneshot::Receiver<ResponseStart>>,
    cancel: CancellationToken,
}
impl Owner {
    async fn response_ready(
        slot: &mut Option<oneshot::Receiver<ResponseStart>>,
    ) -> Option<ResponseStart> {
        let received = match slot {
            Some(rx) => rx.await.ok(),
            None => std::future::pending().await,
        };
        *slot = None;
        received
    }

    async fn bind_response(&mut self, start: ResponseStart) -> Result<(), Error> {
        self.commit(Mutation::ResponseBound(
            start.turn,
            start.attempt,
            start.digest,
        ))
        .await?;
        if !self.cancel.is_cancelled() && !self.journal.borrow().is_stopping() {
            let _ = start.saved.send(());
        }
        Ok(())
    }

    // A deadline or stop can drop the adapter while it waits for the commit.
    // Once joined, no sender can race the final check before settlement.
    async fn drain_response(&mut self) -> Result<(), Error> {
        if let Some(mut receiver) = self.response_start.take()
            && let Ok(start) = receiver.try_recv()
        {
            self.bind_response(start).await?;
        }
        Ok(())
    }

    // Only read after the active task has been joined or drained.
    fn interrupted(&mut self) -> Mutation {
        if let Some((turn, report)) = self.observed.take()
            && let Some(usage) = report.get()
        {
            return Mutation::ModelFailure(turn, "interrupted".into(), *usage);
        }
        Mutation::Recover
    }

    async fn commit(&mut self, mutation: Mutation) -> Result<Option<Receipt>, Error> {
        // The private reducer may advance while SQLite is writing. Its
        // projection is never observable until the transaction commits.
        if let Some((writer, state)) = &mut self.disk {
            writer.append(state, mutation.clone()).await?;
        }
        let mut result = Ok(None);
        self.journal
            .send_modify(|view| result = mutation.apply(view));
        #[cfg(all(test, target_os = "linux"))]
        if self.disk.is_some()
            && matches!(
                mutation,
                Mutation::Reserve(..) | Mutation::Prepared(..) | Mutation::Guided(..)
            )
        {
            restart_tests::after_reserve(&self.cancel);
        }
        result
    }

    // Check live policy before accepting a replacement. Replaying an
    // existing receipt must never depend on the current clock.
    fn replacement_allowed(&self, attempt: u64) -> bool {
        attempt
            .checked_add(1)
            .and_then(|n| self.services.model.budget_after(n))
            .is_some()
            && self.journal.borrow().outstanding().is_ok_and(|held| {
                held.and_then(|a| a.http_429)
                    .is_none_or(|rate| rate.delay_elapsed(std::time::SystemTime::now()))
            })
    }

    async fn admit(&mut self, request: Admission) -> Result<(), Error> {
        let result = if let Command::ReplaceUncertain { attempt, .. } = &request.command
            && !self.replacement_allowed(*attempt)
        {
            Err(Error::Denied)
        } else {
            self.commit(Mutation::Submit(request.id, request.command))
                .await
                .and_then(|receipt| receipt.ok_or(Error::Unconfirmed))
        };
        // A yield can settle a stop before the main dispatch loop sees it.
        // Disarm the one-shot pause as soon as the stop is admitted.
        if self.journal.borrow().is_stopping() {
            self.services.pause_after_tool = false;
        }
        let fatal = matches!(result, Err(Error::Closed | Error::Unconfirmed));
        let _ = request.reply.send(Some(result));
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&request.id);
        }
        if fatal {
            Err(Error::Unconfirmed)
        } else {
            Ok(())
        }
    }

    async fn run(mut self) -> Result<(), Error> {
        let result = self.drive().await;
        if let Some((writer, _)) = self.disk.take() {
            writer.close().await?;
        }
        result
    }

    fn after_drain(&mut self) -> Result<Mutation, Error> {
        let direct = self.journal.borrow().turn.pending_read();
        #[cfg(feature = "guest")]
        let pending = direct || self.journal.borrow().turn.guest.is_some();
        #[cfg(not(feature = "guest"))]
        let pending = direct;
        if pending {
            // Only the joined inspector knows how much the interrupted
            // dispatch spent. Keep the last committed handles intact.
            let inspector = self
                .services
                .workspace
                .inspector()
                .and_then(|i| i.try_lock().ok())
                .ok_or(Error::Conflict)?;
            let calls = inspector.calls();
            let bytes = inspector.bytes_read();
            if self.journal.borrow().turn.ledger.costs() != (calls, bytes) {
                #[cfg(feature = "guest")]
                if !direct {
                    return Ok(Mutation::HoldGuest { calls, bytes });
                }
                return Ok(Mutation::HoldRead { calls, bytes });
            }
        }
        Ok(self.interrupted())
    }

    async fn drive(&mut self) -> Result<(), Error> {
        let mut tasks = effects::Work::default();
        let result = self.dispatch(&mut tasks).await;
        self.admissions.close();
        self.stops.close();
        if let Ok(mut pending) = self.pending.lock() {
            pending.clear();
        }
        self.cancel.cancel();
        let drained = tasks.shutdown().await;
        result?;
        self.drain_response().await?;
        for completion in drained {
            // Keep finished reads, but never start another wait or publish
            // a late model answer while releasing the owner.
            let crate::session::Status::Running(turn) = self.journal.borrow().snapshot().status
            else {
                return Err(Error::Conflict);
            };
            match completion {
                effects::Completion::Prepared(_, ledger)
                | effects::Completion::Failure(_, ledger) => {
                    // Only a returned projection belongs to this preparation. A worker
                    // cancelled before it started may not have reset the prior inspector.
                    let hold = Mutation::hold_check(&self.journal.borrow(), &ledger);
                    if let Some(hold) = hold {
                        self.commit(hold).await?;
                    }
                }
                effects::Completion::ReadSlot(wire, page, ledger) => {
                    self.commit(Mutation::ReadSlot(turn, wire, page, ledger))
                        .await?;
                }
                effects::Completion::Tool(page, ledger) => {
                    self.commit(Mutation::Tool(turn, page, ledger)).await?;
                }
                effects::Completion::Duplicates(report, ledger) => {
                    self.commit(Mutation::Duplicates(turn, report, ledger))
                        .await?;
                }
                #[cfg(feature = "guest")]
                effects::Completion::Guest(changes) => {
                    for (change, ledger) in changes {
                        if matches!(&change, crate::guest::execute::Advance::Suspend(p) if p.settled.is_some())
                        {
                            self.commit(Mutation::Guest(turn, change, ledger)).await?;
                        }
                    }
                }
                _ => {}
            }
        }
        if self.journal.borrow().needs_hold() {
            let recovery = self.after_drain()?;
            self.commit(recovery).await?;
        }
        Ok(())
    }
}
#[cfg(all(test, target_os = "linux", feature = "guest"))]
pub(crate) mod guest_tests;
#[cfg(all(test, target_os = "linux"))]
mod restart_tests;
#[cfg(all(test, target_os = "linux"))]
mod streaming_tests;
