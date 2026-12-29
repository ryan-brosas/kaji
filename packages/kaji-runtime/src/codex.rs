//! Observe a single Codex app-server turn. The host authenticates the process,
//! owns the transport and routes replies. This module never answers a request.

use serde_json::Value;
use std::io::{self, Error, ErrorKind};

/// Terminal protocol status. A completed turn still needs task verification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Completed,
    Failed,
    Interrupted,
}

/// Bind one numeric `turn/start` request to one idle thread. Subscribe before
/// sending. Keep this observer with its original connection and generation.
pub struct Turn<'a> {
    thread: &'a str,
    request: u64,
    id: Option<String>,
    acknowledged: bool,
    phase: Phase,
}

#[derive(Clone, Copy)]
enum Phase {
    Waiting,
    Running,
    ErrorReported,
    Finished(Outcome),
    Closed,
}

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidData, "unexpected Codex turn record")
}

fn identifier(value: &str) -> bool {
    (1..=256).contains(&value.len()) && !value.chars().any(char::is_control)
}

fn decode(frame: &[u8]) -> io::Result<Value> {
    if frame.len() > 64 * 1024 {
        return Err(invalid());
    }
    let line = str::from_utf8(frame).map_err(|_| invalid())?;
    if !crate::json::bounded(line, 32, 1024) {
        return Err(invalid());
    }
    let record: Value = serde_json::from_str(line).map_err(|_| invalid())?;
    if record.get("error").is_some() {
        return Err(invalid());
    }
    Ok(record)
}

fn reply(record: &Value, request: u64) -> io::Result<&Value> {
    if record["id"] != request || record.get("method").is_some() || record.get("params").is_some() {
        return Err(invalid());
    }
    Ok(&record["result"])
}

fn outcome(turn: &Value) -> io::Result<Option<Outcome>> {
    let error = &turn["error"];
    if !turn["items"].is_array() || !error.is_null() && !error["message"].is_string() {
        return Err(invalid());
    }
    match turn["status"].as_str() {
        Some("inProgress") if error.is_null() => Ok(None),
        Some("completed") if error.is_null() => Ok(Some(Outcome::Completed)),
        Some("failed") if !error.is_null() => Ok(Some(Outcome::Failed)),
        Some("interrupted") => Ok(Some(Outcome::Interrupted)),
        _ => Err(invalid()),
    }
}

/// Inspect a matching `thread/read` (with turns) or `thread/resume` reply
/// after reconnect. The host supplies both saved IDs and the fresh request
/// number. A missing or repeated turn is an error. Only an explicitly active
/// turn returns `None`. No result authorizes resubmission.
pub fn reconcile(
    thread: &str,
    turn_id: &str,
    request: u64,
    frame: &[u8],
) -> io::Result<Option<Outcome>> {
    if !identifier(thread) || !identifier(turn_id) || request > i64::MAX as u64 {
        return Err(ErrorKind::InvalidInput.into());
    }
    let record = decode(frame)?;
    let view = &reply(&record, request)?["thread"];
    if view["id"] != thread {
        return Err(invalid());
    }
    let turns = view["turns"].as_array().ok_or_else(invalid)?;
    let mut matches = turns.iter().filter(|turn| turn["id"] == turn_id);
    let turn = matches.next().ok_or_else(invalid)?;
    if matches.next().is_some() {
        return Err(invalid());
    }
    outcome(turn)
}

impl<'a> Turn<'a> {
    /// The host reserves a fresh request number on this connection.
    pub fn new(thread: &'a str, request: u64) -> io::Result<Self> {
        if !identifier(thread) || request > i64::MAX as u64 {
            return Err(ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            thread,
            request,
            id: None,
            acknowledged: false,
            phase: Phase::Waiting,
        })
    }

    /// The turn ID becomes available only after a matching start reply.
    pub fn turn_id(&self) -> Option<&str> {
        self.id.as_deref().filter(|_| self.acknowledged)
    }

    /// Feed the start reply and the thread's `turn/started`, `error` and
    /// `turn/completed` notifications in delivery order, one record at a time.
    /// Other records, including approval requests, are errors. A returned
    /// outcome or I/O error closes observation. EOF alone is inconclusive.
    pub fn observe(&mut self, frame: &[u8]) -> io::Result<Option<Outcome>> {
        // A bad record must not be skippable by calling observe again.
        let phase = std::mem::replace(&mut self.phase, Phase::Closed);
        if matches!(phase, Phase::Closed) {
            return Err(ErrorKind::BrokenPipe.into());
        }
        let record = decode(frame)?;
        let next = if record.get("id").is_some() {
            if self.acknowledged {
                return Err(invalid());
            }
            self.bind(&reply(&record, self.request)?["turn"])?;
            self.acknowledged = true;
            phase
        } else {
            let params = &record["params"];
            if record.get("result").is_some() || params["threadId"] != self.thread {
                return Err(invalid());
            }
            self.notification(phase, &record["method"], params)?
        };
        // Notifications can race ahead of the reply that confirms their turn ID.
        if let Phase::Finished(outcome) = next
            && self.acknowledged
        {
            return Ok(Some(outcome));
        }
        self.phase = next;
        Ok(None)
    }

    fn notification(&mut self, phase: Phase, method: &Value, params: &Value) -> io::Result<Phase> {
        let turn = &params["turn"];
        match (phase, method.as_str()) {
            (Phase::Waiting, Some("turn/started")) => {
                self.bind(turn)?;
                Ok(Phase::Running)
            }
            (Phase::Running, Some("error")) => {
                if params["turnId"].as_str() != self.id.as_deref()
                    || !params["error"]["message"].is_string()
                {
                    return Err(invalid());
                }
                match params["willRetry"].as_bool() {
                    Some(true) => Ok(Phase::Running),
                    Some(false) => Ok(Phase::ErrorReported),
                    None => Err(invalid()),
                }
            }
            (Phase::Running | Phase::ErrorReported, Some("turn/completed")) => {
                let status = outcome(turn)?.ok_or_else(invalid)?;
                if turn["id"].as_str() != self.id.as_deref()
                    || status == Outcome::Completed && matches!(phase, Phase::ErrorReported)
                {
                    return Err(invalid());
                }
                Ok(Phase::Finished(status))
            }
            _ => Err(invalid()),
        }
    }

    fn bind(&mut self, turn: &Value) -> io::Result<()> {
        let id = turn["id"]
            .as_str()
            .filter(|s| identifier(s))
            .ok_or_else(invalid)?;
        if self.id.as_deref().is_some_and(|known| known != id) || outcome(turn)?.is_some() {
            return Err(invalid());
        }
        self.id.get_or_insert_with(|| id.to_owned());
        Ok(())
    }
}

#[cfg(test)]
mod tests;
