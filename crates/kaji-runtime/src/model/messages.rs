//! Offline Anthropic Messages event streams. Block indexes include text,
//! whereas the common assembler numbers only the tool calls.
#[cfg(test)]
mod tests;

use super::{
    recorded::Response,
    stream::{Assembler, Frame, TokenUsage, sse::Framing},
};
use serde_json::Value;

type Result<T> = std::result::Result<T, &'static str>;

/// Read one reviewed Messages SSE recording into a local session fixture.
/// No credentials, outbound requests or tool dispatch. Only supply sanitized
/// input intended for replay with the selected file grants.
pub struct MessagesStream {
    framing: Framing,
    state: State,
}

impl Default for MessagesStream {
    fn default() -> Self {
        Self::new()
    }
}

impl MessagesStream {
    pub fn new() -> Self {
        Self {
            framing: Framing::default(),
            state: State {
                assembly: Assembler::new(1),
                usage: None,
                block: None,
                index: 0,
                calls: 0,
                stopped: false,
            },
        }
    }

    /// Feed arbitrary chunks. A malformed event permanently closes the stream.
    pub fn push(&mut self, bytes: &[u8]) -> Result<()> {
        self.framing
            .push(bytes, true, |name, data| self.state.event(name, data))
    }

    /// Close the stream without releasing any partial recording.
    pub fn cancel(&mut self) {
        self.framing.cancel();
    }

    /// Latest observed totals, including cache reads and writes in the input.
    /// Until message_delta, output may be only a partial count.
    pub fn usage(&self) -> Option<(u64, u64)> {
        self.state.usage.as_ref()?.totals().ok()
    }

    /// Call only after a clean transport EOF following message_stop.
    pub fn finish(self) -> Result<Response> {
        self.framing.finish()?;
        Response::assembled(self.state.assembly)
    }
}

#[derive(Clone, Copy)]
enum Block {
    Text,
    Tool(u32),
}

const INPUT_FIELDS: [&str; 3] = [
    "input_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
];

struct Usage {
    input: [Option<u64>; 3],
    output: u64,
}

impl Usage {
    fn read(value: &Value, prior: Option<&Self>) -> Result<Self> {
        let mut input = [None; 3];
        for (i, field) in INPUT_FIELDS.iter().enumerate() {
            let earlier = prior.and_then(|u| u.input[i]);
            input[i] = match value.get(field) {
                Some(n) => Some(n.as_u64().ok_or("invalid_usage")?),
                None => earlier,
            };
            if earlier.is_some() && earlier != input[i] {
                return Err("changed_input_usage");
            }
        }
        input[0].ok_or("invalid_usage")?;
        let output = value["output_tokens"].as_u64().ok_or("invalid_usage")?;
        if prior.is_some_and(|u| output < u.output) {
            return Err("decreasing_output_usage");
        }
        let current = Self { input, output };
        current.totals()?;
        Ok(current)
    }

    fn totals(&self) -> Result<(u64, u64)> {
        let input = self
            .input
            .into_iter()
            .flatten()
            .try_fold(0u64, u64::checked_add)
            .ok_or("invalid_usage")?;
        input.checked_add(self.output).ok_or("invalid_usage")?;
        Ok((input, self.output))
    }
}

struct State {
    assembly: Assembler,
    usage: Option<Usage>,
    block: Option<Block>,
    index: u32,
    calls: u32,
    stopped: bool,
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key].as_str().ok_or("missing_string")
}

fn identity<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    let id = field(value, key)?;
    if id.trim().is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err("invalid_identity");
    }
    Ok(id)
}

impl State {
    fn event(&mut self, name: Option<&str>, data: &str) -> Result<bool> {
        if !crate::json::unique(data) {
            return Err("invalid_event");
        }
        let event: Value = serde_json::from_str(data).map_err(|_| "invalid_event")?;
        let kind = field(&event, "type")?;
        if name.is_some_and(|n| n != kind) {
            return Err("event_mismatch");
        }
        if kind == "ping" {
            return Ok(false);
        }
        if self.usage.is_none() {
            let message = &event["message"];
            if kind != "message_start"
                || message["type"] != "message"
                || message["role"] != "assistant"
                || !message["content"].as_array().is_some_and(Vec::is_empty)
                || !message["stop_reason"].is_null()
                || !message["stop_sequence"].is_null()
            {
                return Err("invalid_message_start");
            }
            identity(message, "id")?;
            identity(message, "model")?;
            self.usage = Some(Usage::read(&message["usage"], None)?);
            return Ok(false);
        }
        if self.stopped {
            if kind != "message_stop" {
                return Err("missing_message_stop");
            }
            self.assembly.push(1, Frame::Finish)?;
            return Ok(true);
        }
        if kind == "message_delta" && self.block.is_none() {
            let usage = Usage::read(&event["usage"], self.usage.as_ref())?;
            let (input, output) = usage.totals()?;
            self.usage = Some(usage);
            self.assembly
                .push(1, Frame::Usage(TokenUsage(input, output, None)))?;
            let reason = field(&event["delta"], "stop_reason")?;
            if !event["delta"]["stop_sequence"].is_null()
                || !matches!((self.calls, reason), (0, "end_turn") | (1.., "tool_use"))
            {
                return Err("unsupported_stop");
            }
            self.stopped = true;
            return Ok(false);
        }
        if event["index"] != self.index {
            return Err("invalid_block_index");
        }
        match (kind, self.block) {
            ("content_block_start", None) => {
                let block = &event["content_block"];
                self.block = Some(match field(block, "type")? {
                    "text" if self.index == 0 && block["text"] == "" => Block::Text,
                    "tool_use"
                        if block["input"]
                            .as_object()
                            .is_some_and(serde_json::Map::is_empty) =>
                    {
                        let slot = self.calls;
                        self.assembly.push(
                            1,
                            Frame::Start(slot, identity(block, "id")?, identity(block, "name")?),
                        )?;
                        self.calls += 1;
                        Block::Tool(slot)
                    }
                    _ => return Err("unsupported_block"),
                });
            }
            ("content_block_delta", Some(block)) => {
                let delta = &event["delta"];
                let frame = match (block, field(delta, "type")?) {
                    (Block::Text, "text_delta") => Frame::Text(field(delta, "text")?.as_bytes()),
                    (Block::Tool(slot), "input_json_delta") => {
                        Frame::Delta(slot, field(delta, "partial_json")?.as_bytes())
                    }
                    _ => return Err("invalid_delta"),
                };
                self.assembly.push(1, frame)?;
            }
            ("content_block_stop", Some(block)) => {
                if let Block::Tool(slot) = block {
                    self.assembly.push(1, Frame::End(slot))?;
                }
                self.block = None;
                self.index += 1;
            }
            _ => return Err("unexpected_event"),
        }
        Ok(false)
    }
}
