//! One normalized attempt. The adapter accounts for wire bytes and verifies
//! protocol termination. Only a preview can escape before the stream closes.
mod arguments;
pub(super) mod sse;
#[cfg(feature = "guest")]
pub use crate::json::decode_object;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

const MAX_TEXT: usize = 64 * 1024;
const MAX_CALLS: u32 = 4;
const MAX_ID: usize = 256;

pub(crate) enum Frame<'a> {
    Text(&'a [u8]),
    Start(u32, &'a str, &'a str),
    Delta(u32, &'a [u8]),
    End(u32),
    Usage(TokenUsage),
    Finish,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Call {
    #[cfg(feature = "guest")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) image: Option<Box<crate::guest::ir::Image>>,
    pub(crate) wire_id: String,
    pub(crate) name: String,
    pub(crate) arguments: String,
    // Older Zro journals can contain the original named selection. New
    // programs always execute the same source the model submitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) wire_arguments: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Terminal {
    pub(crate) text: String,
    pub(crate) calls: Vec<Call>,
    pub(crate) usage: Option<TokenUsage>,
}

/// The first two elements preserve the original journal format exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TokenUsage(
    pub u64,
    pub u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub  Option<crate::session::CacheCounters>,
);

impl TokenUsage {
    pub(crate) fn totals(self) -> (u64, u64) {
        (self.0, self.1)
    }
}

struct Slot {
    wire_id: String,
    name: String,
    bytes: Vec<u8>,
    ended: bool,
}

enum Phase {
    Open,
    Finished,
    Failed,
}

pub(crate) struct Assembler {
    attempt: u64,
    phase: Phase,
    text: Vec<u8>,
    previewed: usize,
    slots: BTreeMap<u32, Slot>,
    usage: Option<TokenUsage>,
}

impl Assembler {
    pub(crate) fn new(attempt: u64) -> Self {
        Self {
            attempt,
            phase: Phase::Open,
            text: Vec::new(),
            previewed: 0,
            slots: BTreeMap::new(),
            usage: None,
        }
    }

    /// Preserve known accounting even when later frames invalidate the batch.
    pub(crate) fn usage(&self) -> Option<TokenUsage> {
        self.usage
    }

    pub(crate) fn push(
        &mut self,
        attempt: u64,
        frame: Frame<'_>,
    ) -> Result<Option<&str>, &'static str> {
        if self.attempt != attempt {
            return Ok(None);
        }
        // Every early error poisons the entire candidate, even after Finish.
        if !matches!(
            std::mem::replace(&mut self.phase, Phase::Failed),
            Phase::Open
        ) {
            return Err("closed_stream");
        }
        let mut preview = None;
        match frame {
            Frame::Text(bytes) => {
                if bytes.len() > MAX_TEXT - self.text.len() {
                    return Err("text_limit");
                }
                self.text.extend_from_slice(bytes);
                // Recheck at most three pending UTF-8 bytes from the last frame.
                let tail = &self.text[self.previewed..];
                let complete = match str::from_utf8(tail) {
                    Ok(s) => s,
                    Err(e) if e.error_len().is_none() => {
                        str::from_utf8(&tail[..e.valid_up_to()]).map_err(|_| "invalid_utf8")?
                    }
                    Err(_) => return Err("invalid_utf8"),
                };
                self.previewed += complete.len();
                preview = (!complete.is_empty()).then_some(complete);
            }
            Frame::Start(index, wire_id, name) => {
                if index >= MAX_CALLS
                    || wire_id.trim().is_empty()
                    || wire_id.len() > MAX_ID
                    || name.trim().is_empty()
                    || name.len() > MAX_ID
                    || self.slots.contains_key(&index)
                    || self.slots.values().any(|s| s.wire_id == wire_id)
                {
                    return Err("invalid_call_identity");
                }
                self.slots.insert(
                    index,
                    Slot {
                        wire_id: wire_id.into(),
                        name: name.into(),
                        bytes: Vec::new(),
                        ended: false,
                    },
                );
            }
            Frame::Delta(index, bytes) => {
                let slot = self.slots.get_mut(&index).ok_or("unknown_slot")?;
                let limit = if slot.name == "fabric_exec" {
                    65536
                } else {
                    1024
                };
                if slot.ended || bytes.len() > limit - slot.bytes.len() {
                    return Err("invalid_delta");
                }
                slot.bytes.extend_from_slice(bytes);
            }
            Frame::End(index) => {
                let slot = self.slots.get_mut(&index).ok_or("unknown_slot")?;
                if slot.ended {
                    return Err("duplicate_end");
                }
                slot.ended = true;
            }
            Frame::Usage(usage) => {
                let (input, output) = usage.totals();
                if self.usage.is_some() || input.checked_add(output).is_none() {
                    return Err("invalid_usage");
                }
                self.usage = Some(usage);
            }
            Frame::Interrupted => return Err("interrupted"),
            Frame::Finish => {
                self.phase = Phase::Finished;
                return Ok(None);
            }
        }
        self.phase = Phase::Open;
        Ok(preview)
    }

    /// The validator only checks the pinned catalog and schemas. Dispatch is
    /// the owner's responsibility after committing the complete terminal.
    pub(crate) fn eof(
        self,
        validate: impl Fn(&str, &str) -> bool,
    ) -> Result<Terminal, &'static str> {
        if !matches!(self.phase, Phase::Finished) {
            return Err("missing_terminal");
        }
        let usage = self.usage();
        let text = String::from_utf8(self.text).map_err(|_| "invalid_utf8")?;
        if self.slots.is_empty() && text.trim().is_empty() {
            return Err("empty_terminal");
        }
        let mut calls = Vec::with_capacity(self.slots.len());
        for (index, slot) in self.slots {
            if index as usize != calls.len() || !slot.ended {
                return Err("incomplete_call");
            }
            let arguments = String::from_utf8(slot.bytes).map_err(|_| "invalid_utf8")?;
            if !arguments::valid(&slot.name, &arguments) || !validate(&slot.name, &arguments) {
                return Err("invalid_call");
            }
            calls.push(Call {
                #[cfg(feature = "guest")]
                image: None,
                wire_arguments: None,
                wire_id: slot.wire_id,
                name: slot.name,
                arguments,
            });
        }
        Ok(Terminal { text, calls, usage })
    }
}
