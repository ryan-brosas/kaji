//! One prompt on a dedicated, host-authenticated Pi RPC session.
//!
//! The host supplies the trusted binding and pipes, drains stderr separately,
//! and owns process lifetime. No command here launches a program, approves
//! work or treats the end of a model run as a verified task result.
#[cfg(test)]
mod tests;
mod wire;
pub use wire::Peer;

use crate::{
    journal::sqlite::Store,
    session::{SessionId, Target},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Error, ErrorKind},
    path::Path,
    time::Instant,
};

/// An immutable assignment. The host must verify the session and generation
/// before attaching its peer. Never populate these fields from peer output.
pub struct Prompt<'a> {
    pub project: &'a str,
    pub actor: &'a str,
    pub attempt: &'a str,
    pub session: &'a str,
    pub generation: u64,
    pub message_id: &'a str,
    pub text: &'a str,
}

impl Prompt<'_> {
    fn binding(&self) -> io::Result<String> {
        let labels = [
            self.project,
            self.actor,
            self.attempt,
            self.session,
            self.message_id,
        ];
        if labels.iter().any(|s| s.is_empty() || s.len() > 256)
            || self.generation == 0
            || self.text.is_empty()
            || self.text.len() > wire::MESSAGE_LIMIT
        {
            return Err(Error::new(ErrorKind::InvalidInput, "invalid Pi assignment"));
        }
        // Keep the raw prompt and the external session locator out of storage.
        let bytes = serde_json::to_vec(&(labels, self.generation, self.text))?;
        Ok(format!("kaji/pi/1/{}", blake3::hash(&bytes)))
    }
}

/// Unknown means that intent was committed. The peer may already have received it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Disposition {
    Ready,
    Unknown,
    Handled,
    Started,
    Queued,
    Rejected,
}

/// An acknowledged abort is distinct from observing an aborted turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Cancellation {
    None,
    Unknown,
    Acknowledged,
    Rejected,
}

/// Pi reports no further automatic work for this run.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Settlement {
    Settled,
    Aborted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    pub prompt: Disposition,
    pub cancel: Cancellation,
    pub settled: Option<Settlement>,
}

#[derive(Serialize, Deserialize)]
enum Change {
    Submit,
    Reply(Disposition),
    Abort,
    AbortReply(Cancellation),
    Settle(Settlement),
}

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidData, "unexpected Pi RPC record")
}

impl Status {
    /// All expected replies have arrived. This does not imply task success.
    pub fn is_finished(self) -> bool {
        matches!(self.prompt, Disposition::Handled | Disposition::Rejected)
            || (self.settled.is_some() && self.cancel != Cancellation::Unknown)
    }

    fn running(self) -> bool {
        matches!(self.prompt, Disposition::Started | Disposition::Queued) && self.settled.is_none()
    }

    // Apply identical ordering checks to live observations and recovered rows.
    fn apply(mut self, change: Change) -> io::Result<Self> {
        match change {
            Change::Submit if self.prompt == Disposition::Ready => {
                self.prompt = Disposition::Unknown
            }
            Change::Reply(reply)
                if self.prompt == Disposition::Unknown
                    && !matches!(reply, Disposition::Ready | Disposition::Unknown) =>
            {
                self.prompt = reply
            }
            Change::Abort if self.running() && self.cancel == Cancellation::None => {
                self.cancel = Cancellation::Unknown;
            }
            Change::AbortReply(reply)
                if self.cancel == Cancellation::Unknown
                    && matches!(reply, Cancellation::Acknowledged | Cancellation::Rejected) =>
            {
                self.cancel = reply
            }
            Change::Settle(result) if self.running() => self.settled = Some(result),
            _ => return Err(invalid()),
        }
        Ok(self)
    }

    fn replay(rows: &[Vec<u8>]) -> io::Result<Self> {
        let mut status = Self {
            prompt: Disposition::Ready,
            cancel: Cancellation::None,
            settled: None,
        };
        for row in rows {
            status = status.apply(serde_json::from_slice(row).map_err(|_| invalid())?)?;
        }
        Ok(status)
    }
}

/// Read the last committed status without opening a writer or contacting Pi.
pub fn status(dir: &Path, id: SessionId, prompt: &Prompt<'_>) -> io::Result<Status> {
    let (_, rows) = Store::view(dir, Some(&prompt.binding()?), Some(id)).map_err(Error::other)?;
    Status::replay(&rows)
}

/// Exclusive writer for one assignment. Keep the same peer across reconnects
/// so unread records and partial frames survive a client detach.
pub struct Delivery<'a> {
    store: Store,
    revision: u64,
    status: Status,
    peer: &'a mut Peer,
    command: Vec<u8>,
}

impl<'a> Delivery<'a> {
    /// Reserve a new private journal or reopen the exact assignment.
    /// Save the returned ID before calling submit.
    pub fn open(
        dir: &Path,
        target: Target,
        prompt: &Prompt<'_>,
        peer: &'a mut Peer,
    ) -> io::Result<Self> {
        peer.check(target)?;
        let binding = prompt.binding()?;
        let quoted = serde_json::to_string(prompt.text)?;
        if quoted.len() > wire::MESSAGE_LIMIT {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "Pi prompt exceeds one pipe write",
            ));
        }
        let store = Store::acquire(dir, &binding, Some(target)).map_err(Error::other)?;
        let id = SessionId(store.incarnation());
        let rows = store.load().map_err(Error::other)?;
        let status = Status::replay(&rows)?;
        let command = wire::prompt(id, &quoted);
        peer.bind(id);
        Ok(Self {
            store,
            revision: rows.len() as u64,
            status,
            peer,
            command,
        })
    }

    /// Local journal identity, independent of the vendor's session locator.
    pub fn id(&self) -> SessionId {
        SessionId(self.store.incarnation())
    }

    pub fn status(&self) -> Status {
        self.status
    }

    fn commit(&mut self, change: Change) -> io::Result<()> {
        let bytes = serde_json::to_vec(&change)?;
        let next = self.status.apply(change)?;
        self.store
            .append(self.revision, &bytes)
            .map_err(Error::other)?;
        self.revision += 1;
        self.status = next;
        Ok(())
    }

    /// Send at most once. After a lost acknowledgment a repeat only returns
    /// the stored status, even if the previous write may never have reached Pi.
    pub fn submit(&mut self, deadline: Instant) -> io::Result<Status> {
        if self.status.prompt == Disposition::Ready {
            self.peer.writable(deadline)?;
            self.commit(Change::Submit)?;
            self.peer.write(&self.command, deadline)?;
        }
        Ok(self.status)
    }

    /// Request cancellation of an acknowledged active prompt exactly once.
    pub fn abort(&mut self, deadline: Instant) -> io::Result<Status> {
        if self.status.cancel == Cancellation::None {
            if !self.status.running() {
                return Err(Error::new(ErrorKind::InvalidInput, "no active Pi prompt"));
            }
            self.peer.writable(deadline)?;
            self.commit(Change::Abort)?;
            self.peer.write(&wire::abort(self.id()), deadline)?;
        }
        Ok(self.status)
    }

    /// Read to the next acknowledgment or settlement, skipping transient events.
    /// A timeout preserves any partial frame. Other transport failures require
    /// reconciliation by the host before attaching another authenticated stream.
    pub fn observe(&mut self, deadline: Instant) -> io::Result<Status> {
        if self.status.prompt == Disposition::Ready || self.status.is_finished() {
            return Ok(self.status);
        }
        let result = self
            .peer
            .read(self.id(), deadline)
            .and_then(|change| self.commit(change));
        if let Err(error) = result {
            if error.kind() != ErrorKind::TimedOut {
                self.peer.close();
            }
            return Err(error);
        }
        Ok(self.status)
    }
}
