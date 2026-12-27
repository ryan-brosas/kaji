//! A trusted launcher grants one local board message. The grant binds
//! the destination, expected revision and request key before MCP starts.
use super::*;
use std::{
    io::{Error, ErrorKind},
    time::{SystemTime, UNIX_EPOCH},
};

pub struct MessageGrant {
    reader: Observer,
    to: String,
    key: String,
    expected: u64,
    until: u64,
}

impl MessageGrant {
    pub fn open(path: &Path, to: &str, key: &str, expected: u64, until: u64) -> Result<Self> {
        require(state::name(key) && expected > 0, "invalid message grant")?;
        let grant = Self {
            reader: Observer::open(path)?,
            to: to.into(),
            key: key.into(),
            expected,
            until,
        };
        grant.check()?;
        Ok(grant)
    }

    pub fn check(&self) -> Result<()> {
        let (binding, board) = self
            .reader
            .snapshot()
            .map_err(|_| denied("unavailable board or binding"))?;
        self.authorize(&binding, &board)
    }

    fn authorize(&self, binding: &Binding, board: &Board) -> Result<()> {
        binding.authorize(board)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(Error::other)?
            .as_secs();
        require(
            (1..=3600).contains(&self.until.saturating_sub(now))
                && self.expected <= board.revision
                && binding.member != self.to
                && board.member(&self.to),
            "invalid or expired message grant",
        )
    }

    // Keep the same key across restarts, independently of the RPC ID.
    // A different binding incarnation cannot read an older receipt.
    fn id(&self) -> String {
        let mut hash = blake3::Hasher::new_derive_key("kaji/team/1 message");
        hash.update(self.reader.stamp.as_bytes());
        hash.update(self.key.as_bytes());
        hash.finalize().to_hex().to_string()
    }

    fn prior(&self, board: &Board, binding: &Binding, text: Option<&str>) -> Result<Option<u64>> {
        let id = self.id();
        let Some(prior) = board.log.iter().find(|r| r.request.id == id) else {
            return Ok(None);
        };
        let req = &prior.request;
        if req.actor != binding.member
            || req.expected != self.expected
            || !matches!(&req.action, Action::Message{to,text:sent} if to == &self.to && text.is_none_or(|s| s == sent))
        {
            return Err(Error::new(
                ErrorKind::AlreadyExists,
                "different message grant or payload",
            ));
        }
        Ok(Some(prior.revision))
    }

    fn result(&self, revision: Option<u64>) -> Value {
        match revision {
            Some(n) => json!({"state":"committed","request_key":self.key,"revision":n}),
            None => json!({"state":"absent","request_key":self.key}),
        }
    }

    pub fn receipt(&self) -> Result<Value> {
        let (binding, board) = self
            .reader
            .snapshot()
            .map_err(|_| denied("unavailable board or binding"))?;
        self.authorize(&binding, &board)?;
        Ok(self.result(self.prior(&board, &binding, None)?))
    }

    pub fn send(&self, text: &str) -> Result<Value> {
        state::content(text).map_err(|_| Error::new(ErrorKind::InvalidInput, "invalid message"))?;
        let binding = self
            .reader
            .current()
            .map_err(|_| denied("invalid binding"))?;
        let req = Request {
            id: self.id(),
            board: binding.board.clone(),
            actor: binding.member.clone(),
            expected: self.expected,
            action: Action::Message {
                to: self.to.clone(),
                text: text.into(),
            },
        };
        let receipt = submit(
            &binding.dir,
            req,
            |board| {
                // Recheck under the team writer lock before accepting even a retry.
                let current = self
                    .reader
                    .current()
                    .map_err(|_| denied("invalid binding"))?;
                self.authorize(&current, board)?;
                if self.prior(board, &current, Some(text))?.is_none() {
                    if board.revision != self.expected {
                        return Err(Error::new(ErrorKind::InvalidData, "stale team revision"));
                    }
                    if !board.message_capacity() {
                        return Err(Error::new(
                            ErrorKind::QuotaExceeded,
                            "team message limit reached",
                        ));
                    }
                }
                Ok(())
            },
            |_, _| Err(denied("message cannot open a fix")),
        )?;
        self.reader
            .current()
            .map_err(|_| denied("invalid binding"))?;
        Ok(self.result(Some(receipt.revision)))
    }
}
