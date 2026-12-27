use crate::{
    actions::Memory,
    composition::{Profile, Services},
    journal::Journal,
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
    owner: Option<JoinHandle<()>>,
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
        let cancel = CancellationToken::new();
        let writer = (profile.writer)(id).map_err(|_| Error::Closed)?;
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
            .map_err(|_| Error::Unconfirmed)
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
    pending: Pending,
    services: Services,
    journal: watch::Sender<Journal>,
    admissions: mpsc::Receiver<Admission>,
    stops: mpsc::Receiver<Admission>,
    previews: broadcast::Sender<Preview>,
    cancel: CancellationToken,
}
impl Owner {
    fn admit(&self, request: Admission) {
        self.journal.send_modify(|journal| {
            let result = journal.submit(request.id, request.command);
            let _ = request.reply.send(Some(result));
        });
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&request.id);
        }
    }

    async fn run(mut self) {
        // One JoinSet entry reserves the model's completion independently of
        // preview capacity. Only the owner can start another attempt.
        let mut tasks = JoinSet::new();
        let mut active = None;
        let mut attempt = 0;
        loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => break,
                Some(result) = tasks.join_next(), if active.is_some() => {
                    if let Some(turn) = active.take() {
                        let outcome = result.unwrap_or_else(|_| Err("model_task_lost".into()));
                        self.journal.send_modify(|j| j.settle(turn, outcome));
                    }
                }
                Some(stop) = self.stops.recv() => self.admit(stop),
                Some(request) = self.admissions.recv() => self.admit(request),
            }
            if self.journal.borrow().is_stopping() {
                tasks.abort_all();
            } else if active.is_none()
                && let Some((turn, prompt)) = self.journal.borrow().running()
            {
                if self.services.check_active().is_err() {
                    break;
                }
                attempt += 1;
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
        self.admissions.close();
        self.stops.close();
        if let Ok(mut pending) = self.pending.lock() {
            pending.clear();
        }
        tasks.shutdown().await;
        self.journal.send_modify(|j| {
            j.hold();
        });
    }
}
