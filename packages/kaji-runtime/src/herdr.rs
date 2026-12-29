//! Read-only program status and screen previews from authenticated Herdr Core 0.1.23 sessions.
//! The host retains the launch record and authorizes the viewer. Screen contents
//! are sensitive, untrusted text and never establish task completion.

use serde_json::{Value, json};
use std::{
    io::{self, Error, ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

/// Facts the host saved at launch. The label alone cannot identify a program.
pub struct Binding<'a> {
    /// Expected Core identifier, 1 to 256 bytes.
    pub core_id: &'a str,
    /// A local address such as `t7`. Named terminals and remote paths are invalid.
    pub address: &'a str,
    /// Positive creation timestamp from the launch reply, in milliseconds.
    pub created_ms: u64,
    /// Value of the host's `kaji_launch` label on this terminal, 1 to 256 bytes.
    pub launch: &'a str,
}

/// Program state reported by Core for a bound launch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// Core reports the original program is running.
    Live,
    /// The program exited normally with this code.
    Exited(i32),
}

/// A complete zero-history screen for one launch. Keep this out of logs.
pub struct Preview {
    /// The program state observed before and after reading the screen.
    pub state: State,
    /// Sensitive text. Escape it for the destination before display.
    pub text: String,
}

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidData, "invalid Herdr observation")
}

/// Check the bound program once without requesting screen contents.
///
/// Core can recover a live program after a crash with an incomplete screen.
/// Use a fresh, authenticated connection and authorize the launch as for
/// [`preview`]. A status observation grants no authority to retry a launch
/// or to conclude that its work succeeded.
///
/// # Errors
///
/// An invalid binding fails before any write. Connection, protocol, deadline
/// and launch checks are the same as for [`preview`].
pub fn status(stream: UnixStream, binding: &Binding<'_>, deadline: Instant) -> io::Result<State> {
    connect(stream, binding, deadline)?.state(3, binding)
}

/// Consume a fresh plain-mode channel. The host must authenticate the endpoint,
/// verify the session and authorize this exact launch before each call.
/// The absolute deadline bounds all socket waits together. This call consumes
/// the stream even on failure. A retry requires a fresh authorized connection.
///
/// # Errors
///
/// Invalid [binding fields](Binding) fail before any write. Transport errors,
/// an expired deadline, a changed launch or state, and malformed or incomplete
/// replies return no preview. A record may occupy at most 64 KiB including LF.
///
/// # Examples
///
/// ```no_run
/// use kaji_runtime::herdr::{Binding, State, preview};
/// use std::time::{Duration, Instant};
/// # fn observe(stream: std::os::unix::net::UnixStream, launch: &Binding<'_>) -> std::io::Result<bool> {
/// let screen = preview(stream, launch, Instant::now() + Duration::from_secs(2))?;
/// Ok(screen.state == State::Live)
/// # }
/// ```
pub fn preview(
    stream: UnixStream,
    binding: &Binding<'_>,
    deadline: Instant,
) -> io::Result<Preview> {
    let mut rpc = connect(stream, binding, deadline)?;
    let state = rpc.state(3, binding)?;
    let screen = rpc.call(
        4,
        "terminal.read",
        json!({"terminal":binding.address,"lines":0}),
    )?;
    let text = screen["text"].as_str().ok_or_else(invalid)?;
    if screen["complete"] != true
        || screen["how"] != "screen"
        || text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
        || rpc.state(5, binding)? != state
    {
        return Err(invalid());
    }
    Ok(Preview {
        state,
        text: text.to_owned(),
    })
}

fn connect(stream: UnixStream, binding: &Binding<'_>, deadline: Instant) -> io::Result<Connection> {
    let address = binding.address.strip_prefix('t').unwrap_or_default();
    if address.is_empty()
        || address.starts_with('0')
        || address.len() > 20
        || !address.bytes().all(|b| b.is_ascii_digit())
        || address.parse::<u64>().is_err()
        || binding.created_ms == 0
        || [binding.core_id, binding.launch]
            .iter()
            .any(|v| v.is_empty() || v.len() > 256)
    {
        return Err(Error::new(ErrorKind::InvalidInput, "invalid Herdr binding"));
    }
    stream.set_nonblocking(false)?;
    let mut rpc = Connection { stream, deadline };
    let hello = rpc.call(1, "hello", json!({"generation":1, "framed":false}))?;
    let methods = hello["methods"].as_array().ok_or_else(invalid)?;
    if hello["generation"] != 1
        || hello["framed"] != false
        || hello["version"] != "0.1.23"
        || hello["core"]["id"] != binding.core_id
        || !methods.iter().all(Value::is_string)
        || !["server.status", "terminal.get", "terminal.read"]
            .iter()
            .all(|name| methods.iter().any(|m| m == name))
    {
        return Err(invalid());
    }
    let server = rpc.call(2, "server.status", json!({}))?;
    if server["core"]["id"] != binding.core_id || server["version"] != hello["version"] {
        return Err(invalid());
    }
    Ok(rpc)
}

struct Connection {
    stream: UnixStream,
    deadline: Instant,
}

impl Connection {
    fn state(&mut self, id: u8, binding: &Binding<'_>) -> io::Result<State> {
        let info = self.call(id, "terminal.get", json!({"terminal":binding.address}))?;
        if info["address"] != binding.address
            || info["created_ms"] != binding.created_ms
            || info["labels"]["kaji_launch"] != binding.launch
            || info["keep"] != false
            || info["rm"] != false
        {
            return Err(invalid());
        }
        match info["state"].as_str() {
            Some("live") if info["reason"].is_null() && info["exit_code"].is_null() => {
                Ok(State::Live)
            }
            Some("finished") if info["reason"] == "exited" => info["exit_code"]
                .as_i64()
                .and_then(|v| i32::try_from(v).ok())
                .map(State::Exited)
                .ok_or_else(invalid),
            _ => Err(invalid()),
        }
    }

    fn remaining(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(left)
    }

    fn call(&mut self, id: u8, method: &str, params: Value) -> io::Result<Value> {
        let mut request = serde_json::to_vec(&json!({
            "jsonrpc":"2.0", "id":id, "method":method, "params":params
        }))?;
        request.push(b'\n');
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        if self.stream.write(&request)? != request.len() {
            return Err(ErrorKind::WriteZero.into());
        }

        // This dedicated connection sends one request at a time and never
        // subscribes. A second record before the next request is unexpected.
        let mut frame = vec![0; 65536];
        let mut used = 0;
        loop {
            self.stream.set_read_timeout(Some(self.remaining()?))?;
            let n = self.stream.read(&mut frame[used..])?;
            if n == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            let lf = frame[used..used + n].iter().position(|b| *b == b'\n');
            used += n;
            if let Some(end) = lf {
                if end + 1 != n {
                    return Err(invalid());
                }
                break;
            }
            if used == frame.len() {
                return Err(invalid());
            }
        }
        let line = str::from_utf8(&frame[..used]).map_err(|_| invalid())?;
        if !crate::json::bounded(line, 16, 512) {
            return Err(invalid());
        }
        let mut reply: Value = serde_json::from_str(line).map_err(|_| invalid())?;
        if reply["jsonrpc"] != "2.0"
            || reply["id"] != id
            || reply.get("method").is_some()
            || reply.get("error").is_some()
            || !reply["result"].is_object()
        {
            return Err(invalid());
        }
        Ok(reply["result"].take())
    }
}
