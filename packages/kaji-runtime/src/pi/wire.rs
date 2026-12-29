//! A dedicated pipe pair. No machine input is taken from stderr or a terminal.
use super::{Cancellation, Change, Disposition, Settlement, invalid};
use crate::session::{SessionId, Target};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
};
use serde_json::Value;
use std::{
    io::{self, BufRead, BufReader, Error, ErrorKind, PipeReader, PipeWriter, Read, Write},
    os::fd::{AsFd, OwnedFd},
    process::{ChildStdin, ChildStdout},
    time::Instant,
};

// Reserve 96 bytes of Linux PIPE_BUF for the JSON envelope, the decimal
// u128 request ID and LF. Each command fits in one nonblocking write.
pub(super) const MESSAGE_LIMIT: usize = 4000;
const FRAME_LIMIT: usize = 64 * 1024;

pub(super) fn prompt(id: SessionId, quoted: &str) -> Vec<u8> {
    format!("{{\"type\":\"prompt\",\"id\":\"prompt-{id}\",\"message\":{quoted}}}\n").into_bytes()
}

pub(super) fn abort(id: SessionId) -> Vec<u8> {
    format!("{{\"type\":\"abort\",\"id\":\"abort-{id}\"}}\n").into_bytes()
}

fn remaining(deadline: Instant) -> io::Result<Timespec> {
    let left = deadline
        .checked_duration_since(Instant::now())
        .ok_or(ErrorKind::TimedOut)?;
    Timespec::try_from(left).map_err(|_| ErrorKind::InvalidInput.into())
}

fn wait(fd: &impl AsFd, events: PollFlags, deadline: Instant) -> io::Result<()> {
    let mut fds = [PollFd::new(fd, events)];
    loop {
        match poll(&mut fds, Some(&remaining(deadline)?)) {
            Ok(0) => return Err(ErrorKind::TimedOut.into()),
            Ok(_) if fds[0].revents().contains(events) => return Ok(()),
            Ok(_) => return Err(ErrorKind::BrokenPipe.into()),
            Err(rustix::io::Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

/// Pipes from one dedicated, otherwise idle Pi RPC process. Keep this object
/// alive when dropping a delivery to preserve read-ahead and partial records.
/// The host retains the child handle, its stderr and termination policy.
pub struct Peer {
    input: PipeWriter,
    output: BufReader<PipeReader>,
    partial: Vec<u8>,
    bound: Option<SessionId>,
    closed: bool,
}

impl Peer {
    /// Take exclusive ownership of both pipes before submitting a prompt.
    pub fn new(input: ChildStdin, output: ChildStdout) -> io::Result<Self> {
        Self::pipes(OwnedFd::from(input).into(), OwnedFd::from(output).into())
    }

    pub(super) fn pipes(input: PipeWriter, output: PipeReader) -> io::Result<Self> {
        fcntl_setfl(&input, fcntl_getfl(&input)? | OFlags::NONBLOCK)?;
        fcntl_setfl(&output, fcntl_getfl(&output)? | OFlags::NONBLOCK)?;
        Ok(Self {
            input,
            output: BufReader::new(output),
            partial: Vec::new(),
            bound: None,
            closed: false,
        })
    }

    pub(super) fn check(&self, target: Target) -> io::Result<()> {
        if self.closed {
            return Err(ErrorKind::BrokenPipe.into());
        }
        if let Some(bound) = self.bound
            && !matches!(target, Target::Existing(id) if id == bound)
        {
            return Err(Error::other("Pi peer already assigned"));
        }
        Ok(())
    }

    pub(super) fn bind(&mut self, id: SessionId) {
        self.bound = Some(id);
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    pub(super) fn writable(&self, deadline: Instant) -> io::Result<()> {
        if self.closed {
            return Err(ErrorKind::BrokenPipe.into());
        }
        wait(&self.input, PollFlags::OUT, deadline)
    }

    pub(super) fn write(&mut self, bytes: &[u8], deadline: Instant) -> io::Result<()> {
        // An error after intent was committed must never trigger another send.
        remaining(deadline)?;
        if self.input.write(bytes)? != bytes.len() {
            return Err(ErrorKind::WriteZero.into());
        }
        Ok(())
    }

    pub(super) fn read(&mut self, id: SessionId, deadline: Instant) -> io::Result<Change> {
        if self.closed {
            return Err(ErrorKind::BrokenPipe.into());
        }
        loop {
            remaining(deadline)?;
            let mut reader = self
                .output
                .by_ref()
                .take((FRAME_LIMIT - self.partial.len()) as u64);
            match reader.read_until(b'\n', &mut self.partial) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    wait(self.output.get_ref(), PollFlags::IN, deadline)?;
                    continue;
                }
                Err(e) => return Err(e),
                Ok(_) if !self.partial.ends_with(b"\n") => return Err(invalid()),
                Ok(_) => {}
            }
            let update = decode(id, &self.partial)?;
            self.partial.clear();
            if let Some(change) = update {
                return Ok(change);
            }
        }
    }
}

fn decode(id: SessionId, frame: &[u8]) -> io::Result<Option<Change>> {
    let line = str::from_utf8(frame).map_err(|_| invalid())?;
    if !crate::json::bounded(line, 32, 1024) {
        return Err(invalid());
    }
    let record: Value = serde_json::from_str(line).map_err(|_| invalid())?;
    match record["type"].as_str().ok_or_else(invalid)? {
        "response" => reply(id, &record).map(Some),
        // Extensions can set or clear a footer before Pi replies. Never answer UI requests.
        "extension_ui_request" if is_status_update(&record) => Ok(None),
        "agent_settled" => {
            let aborted = record["aborted"].as_bool().ok_or_else(invalid)?;
            Ok(Some(Change::Settle(if aborted {
                Settlement::Aborted
            } else {
                Settlement::Settled
            })))
        }
        // Retries, compaction and queued work can all follow agent_end.
        "agent_start"
        | "agent_end"
        | "turn_start"
        | "turn_end"
        | "message_start"
        | "message_update"
        | "message_end"
        | "tool_execution_start"
        | "tool_execution_update"
        | "tool_execution_end"
        | "auto_retry_start"
        | "auto_retry_end"
        | "compaction_start"
        | "compaction_end"
        | "summarization_retry_scheduled"
        | "summarization_retry_attempt_start"
        | "summarization_retry_finished"
        | "auto_compaction_start"
        | "auto_compaction_end"
        | "queue_update"
        | "entry_appended"
        | "session_info_changed"
        | "thinking_level_changed" => Ok(None),
        _ => Err(invalid()),
    }
}

fn is_status_update(record: &Value) -> bool {
    record["method"] == "setStatus"
        && ["id", "statusKey"]
            .iter()
            .all(|field| record[field].as_str().is_some_and(|s| !s.is_empty()))
        && record.get("statusText").is_none_or(Value::is_string)
        && record.as_object().is_some_and(|fields| {
            fields.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "type" | "method" | "id" | "statusKey" | "statusText"
                )
            })
        })
}

fn reply(id: SessionId, record: &Value) -> io::Result<Change> {
    let command = record["command"].as_str().ok_or_else(invalid)?;
    if record["id"] != format!("{command}-{id}") {
        return Err(invalid());
    }
    let success = record["success"].as_bool().ok_or_else(invalid)?;
    if success && record.get("error").is_some()
        || !success && (!record["error"].is_string() || record.get("data").is_some())
    {
        return Err(invalid());
    }
    match command {
        "prompt" if !success => Ok(Change::Reply(Disposition::Rejected)),
        "prompt" => Ok(Change::Reply(
            match record["data"]["disposition"].as_str() {
                Some("handled") => Disposition::Handled,
                Some("started") => Disposition::Started,
                Some("queued") => Disposition::Queued,
                _ => return Err(invalid()),
            },
        )),
        "abort" => Ok(Change::AbortReply(if success {
            Cancellation::Acknowledged
        } else {
            Cancellation::Rejected
        })),
        _ => Err(invalid()),
    }
}
