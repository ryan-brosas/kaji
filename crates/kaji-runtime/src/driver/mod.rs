use crate::{
    actions::Memory,
    composition::{Profile, Services},
    journal::{
        Journal,
        writer::{Mutation, Writer},
    },
    model::{Request, Scripted},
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
    sync::{broadcast, mpsc, watch},
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

#[cfg(test)]
mod hosting_tests;

const ADMISSIONS: usize = 32;
const STOPS: usize = 8;
const PREVIEWS: usize = 32;

/// Owns one local session. Call shutdown to wait for all supervised work.
pub struct Session {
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

    async fn start(profile: Profile) -> Result<Self, Error> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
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
        let (writer, mut state) = Writer::open(dir, Self::binding(&answer)).await?;
        if state.needs_hold() {
            writer.append(&mut state, Mutation::Recover).await?;
        }
        let disk = Some((writer, state.clone()));
        Self::launch(
            Profile::new(Arc::new(Memory), Arc::new(Scripted(answer))),
            state,
            disk,
        )
        .await
    }

    /// Read without activating a profile, acquiring ownership or migrating.
    pub async fn inspect_scripted(
        dir: std::path::PathBuf,
        answer: &str,
    ) -> Result<Snapshot, Error> {
        Writer::inspect(dir, Self::binding(answer)).await
    }

    async fn launch(
        profile: Profile,
        writer: Journal,
        disk: Option<(Writer, Journal)>,
    ) -> Result<Self, Error> {
        let id = writer.id();
        let cancel = CancellationToken::new();
        let services = profile.activate(&cancel).await.map_err(|_| Error::Denied)?;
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
            cancel: cancel.clone(),
        };
        Ok(Self {
            id,
            client,
            cancel,
            owner: Some(tokio::spawn(owner.run())),
        })
    }

    pub fn id(&self) -> SessionId {
        self.id
    }
    pub fn handle(&self) -> impl SessionHandle + use<> {
        self.client.clone()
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
    cancel: CancellationToken,
}
impl Owner {
    async fn commit(&mut self, mutation: Mutation) -> Result<Option<Receipt>, Error> {
        // The private reducer may advance while SQLite is writing. Its
        // projection is never observable until the transaction commits.
        if let Some((writer, state)) = &mut self.disk {
            writer.append(state, mutation.clone()).await?;
        }
        let mut result = Ok(None);
        self.journal
            .send_modify(|view| result = mutation.apply(view));
        result
    }

    async fn admit(&mut self, request: Admission) -> Result<(), Error> {
        let result = self
            .commit(Mutation::Submit(request.id, request.command))
            .await
            .and_then(|receipt| receipt.ok_or(Error::Unconfirmed));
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

    async fn drive(&mut self) -> Result<(), Error> {
        // One JoinSet entry reserves the model's completion independently of
        // preview capacity. Only the owner can start another attempt.
        let mut tasks = JoinSet::new();
        let result = self.dispatch(&mut tasks).await;
        self.admissions.close();
        self.stops.close();
        if let Ok(mut pending) = self.pending.lock() {
            pending.clear();
        }
        tasks.shutdown().await;
        result?;
        if self.journal.borrow().needs_hold() {
            self.commit(Mutation::Recover).await?;
        }
        Ok(())
    }

    async fn dispatch(&mut self, tasks: &mut JoinSet<Result<String, String>>) -> Result<(), Error> {
        let mut active = None;
        let mut attempt = self.journal.borrow().attempt;
        loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => break,
                Some(result) = tasks.join_next(), if active.is_some() => {
                    if let Some(turn) = active.take() {
                        let mutation = match result {
                            Ok(outcome) => Mutation::Settle(turn, outcome),
                            Err(_) => Mutation::Recover,
                        };
                        self.commit(mutation).await?;
                    }
                }
                Some(stop) = self.stops.recv() => self.admit(stop).await?,
                Some(request) = self.admissions.recv() => self.admit(request).await?,
            }
            let running = if active.is_none() {
                self.journal.borrow().running()
            } else {
                None
            };
            if self.journal.borrow().is_stopping() {
                tasks.abort_all();
            } else if let Some((turn, prompt)) = running {
                if self.services.check_active().is_err() {
                    break;
                }
                attempt += 1;
                if self.disk.is_some() {
                    self.commit(Mutation::Reserve(turn, attempt)).await?;
                    if self.cancel.is_cancelled() {
                        break;
                    }
                }
                let model = self.services.model.clone();
                let request = Request {
                    turn,
                    prompt,
                    attempt,
                    target: self.services.workspace.target().to_owned(),
                    previews: self.previews.clone(),
                };
                active = Some(turn);
                tasks.spawn(async move { model.run(request).await });
            }
        }
        Ok(())
    }
}
