//! Protocol v1 for one local session. The launcher chooses the state directory
//! and session. No frame can change that scope or start a writer.
mod frame;
pub use frame::{Frame, MAX_BYTES, read_frame};

use crate::session::{CommandId, Error, Session, SessionId};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    cell::{OnceCell, RefCell},
    collections::HashSet,
    hash::{BuildHasher, RandomState},
    io::{self, Write},
    path::PathBuf,
};

const FEATURES: [&str; 2] = ["receipt", "verify"];
const MAX_PENDING: usize = 32;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Body {
    Hello {
        major: u16,
        // Every v1 client shares minor zero with this implementation.
        #[serde(rename = "minor")]
        _minor: u16,
        #[serde(default)]
        features: Vec<String>,
        #[serde(default)]
        required: Vec<String>,
    },
    Receipt {
        command: String,
    },
    Verify {},
}

fn identifier(s: &str) -> bool {
    (1..=64).contains(&s.len()) && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn decode(frame: Frame) -> Option<(String, Result<Body, &'static str>)> {
    let raw = str::from_utf8(&frame.0).ok()?;
    if !crate::json::bounded(raw, 3, 32) {
        return None;
    }
    let mut fields: serde_json::Map<String, Value> = serde_json::from_str(raw).ok()?;
    let Value::String(id) = fields.remove("id")? else {
        return None;
    };
    if !identifier(&id) {
        return None;
    }
    let body = fields
        .remove("body")
        .filter(|body| body.is_object() && fields.is_empty())
        .and_then(|v| serde_json::from_value(v).ok());
    Some((id, body.ok_or("invalid_record")))
}

/// One authenticated local connection. Drive it on one thread. Concurrent
/// requests need a shared output sink that serializes complete replies.
pub struct Connection {
    dir: PathBuf,
    session: SessionId,
    features: OnceCell<Vec<&'static str>>,
    pending: RefCell<HashSet<String>>,
}

// Hold the ID across lookup and flush, including cancellation and failed writes.
struct Pending<'a> {
    ids: &'a RefCell<HashSet<String>>,
    id: String,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.ids.borrow_mut().remove(&self.id);
    }
}

impl Connection {
    /// Verify the selected journal before accepting any input. The caller is
    /// responsible for granting the peer access to this session.
    pub async fn open(dir: PathBuf, session: SessionId) -> Result<Self, Error> {
        Session::verify(dir.clone(), session).await?;
        Ok(Self {
            dir,
            session,
            features: OnceCell::new(),
            pending: RefCell::default(),
        })
    }

    /// Send and flush one terminal response. Close on framing or I/O failure.
    pub async fn respond(&self, frame: Frame, out: &mut impl Write) -> io::Result<()> {
        let Some((id, body)) = decode(frame) else {
            return send(out, None, Err("invalid_record"));
        };
        let pending = {
            let mut ids = self.pending.borrow_mut();
            if ids.contains(&id) {
                drop(ids);
                // A correlated error could complete the original request.
                return send(out, None, Err("duplicate_id"));
            }
            if ids.len() == MAX_PENDING {
                drop(ids);
                return send(out, Some(&id), Err("busy"));
            }
            ids.insert(id.clone());
            Pending {
                ids: &self.pending,
                id,
            }
        };
        let result = match body {
            Ok(body) => self.dispatch(body).await,
            Err(code) => Err(code),
        };
        send(out, Some(&pending.id), result)
    }

    async fn dispatch(&self, body: Body) -> Result<Value, &'static str> {
        let enabled = |name| {
            let features = self.features.get().ok_or("hello_required")?;
            features
                .contains(&name)
                .then_some(())
                .ok_or("feature_required")
        };
        match body {
            Body::Hello {
                major,
                features,
                required,
                ..
            } => {
                if self.features.get().is_some() {
                    return Err("already_ready");
                }
                if major != 1 {
                    return Err("incompatible");
                }
                if !features.iter().chain(&required).all(|s| identifier(s)) {
                    return Err("invalid_record");
                }
                if required.iter().any(|s| !FEATURES.contains(&s.as_str())) {
                    return Err("unsupported_feature");
                }
                let selected = FEATURES
                    .into_iter()
                    .filter(|name| features.iter().chain(&required).any(|s| s == name))
                    .collect();
                self.features.set(selected).map_err(|_| "already_ready")?;
                let instance = RandomState::new().hash_one(std::process::id());
                Ok(json!({
                    "major": 1, "minor": 0, "features": self.features.get(),
                    "max_bytes": MAX_BYTES, "instance": format!("{instance:016x}")
                }))
            }
            Body::Receipt { command } => {
                enabled("receipt")?;
                let id: CommandId = command.parse().map_err(|_| "invalid_record")?;
                if id.to_string() != command {
                    return Err("invalid_record");
                }
                let receipt = Session::receipt(self.dir.clone(), self.session, id)
                    .await
                    .map_err(|_| "unavailable")?;
                Ok(json!({
                    "command": command,
                    "admitted": receipt.is_some(),
                    "turn": receipt.as_ref().and_then(|r| r.turn).map(|t| t.to_string()),
                    "revision": receipt.map(|r| r.revision.to_string())
                }))
            }
            Body::Verify {} => {
                enabled("verify")?;
                let view = Session::verify(self.dir.clone(), self.session)
                    .await
                    .map_err(|_| "unavailable")?;
                Ok(json!({
                    "revision": view.revision.to_string(),
                    "commands": view.commands.to_string(),
                    "events": view.events.to_string(),
                    "checkpoints": view.checkpoints.to_string()
                }))
            }
        }
    }
}

fn send(
    out: &mut impl Write,
    id: Option<&str>,
    result: Result<Value, &'static str>,
) -> io::Result<()> {
    let reply = match result {
        Ok(value) => json!({"id":id,"ok":value}),
        Err(code) => json!({"id":id,"error":code}),
    };
    let mut bytes = serde_json::to_vec(&reply)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    out.write_all(&bytes)?;
    out.flush()
}
