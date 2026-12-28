//! Offline OpenAI Responses recordings. The host supplies only the body
//! of one SSE response. A complete final snapshot must agree with every
//! streamed item before the recording can reach the normal session owner.
#[cfg(test)]
mod tests;

use super::{
    recorded::Response,
    stream::{Assembler, Frame, TokenUsage, sse::Framing},
};
use crate::{actions, json};
use serde_json::Value;

type Result<T> = std::result::Result<T, &'static str>;

/// Incrementally decode one sanitized Responses SSE recording for offline
/// replay. Supports a single assistant text part or a batch of function calls.
/// The decoder never connects to a provider or invokes tools. Only replay
/// reviewed fixtures, as recorded `read` calls can use `$last` or `$hit:N`.
pub struct ResponsesStream {
    framing: Framing,
    state: State,
}

impl Default for ResponsesStream {
    fn default() -> Self {
        Self::new()
    }
}

impl ResponsesStream {
    pub fn new() -> Self {
        Self {
            framing: Framing::default(),
            state: State {
                assembly: Assembler::new(1),
                sequence: 0,
                response: String::new(),
                model: None,
                items: Vec::new(),
            },
        }
    }

    /// Accept arbitrary body chunks. Any error permanently closes this stream.
    pub fn push(&mut self, bytes: &[u8]) -> Result<()> {
        self.framing
            .push(bytes, true, |name, data| self.state.event(name, data))
    }

    /// Keep observed usage available, but prohibit any subsequent replay.
    pub fn cancel(&mut self) {
        self.framing.cancel();
    }

    /// Reported token counts do not imply successful completion.
    pub fn usage(&self) -> Option<(u64, u64)> {
        self.state.assembly.usage().map(TokenUsage::totals)
    }

    /// Call only at clean transport EOF. Return a complete recording or no batch.
    pub fn finish(self) -> Result<Response> {
        self.framing.finish()?;
        let terminal = self.state.assembly.eof(actions::valid)?;
        Ok(Response {
            text: terminal.text,
            calls: terminal
                .calls
                .into_iter()
                .map(|c| (c.wire_id, c.name, c.arguments))
                .collect(),
            usage: terminal.usage.map(TokenUsage::totals),
            interrupted: false,
        })
    }
}

struct State {
    assembly: Assembler,
    sequence: u64,
    response: String,
    model: Option<String>,
    items: Vec<Item>,
}

#[derive(PartialEq)]
enum Stage {
    Message,
    Text,
    TextDone,
    Arguments,
    ItemDone,
    Closed,
}

struct Item {
    id: String,
    call: Option<(String, String)>,
    body: String,
    stage: Stage,
}

fn require(ok: bool) -> Result<()> {
    ok.then_some(()).ok_or("inconsistent_response")
}

fn string(value: &Value) -> Result<&str> {
    value.as_str().ok_or("missing_string")
}

fn id(value: &Value) -> Result<&str> {
    let id = string(value)?;
    require(!id.trim().is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))?;
    Ok(id)
}

fn part(value: &Value, text: &str) -> Result<()> {
    require(
        value["type"] == "output_text"
            && value["text"] == text
            && value
                .get("annotations")
                .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
    )
}

impl Item {
    fn snapshot(&self, item: &Value) -> Result<()> {
        require(item["id"] == self.id && item["status"] == "completed")?;
        if let Some((call, name)) = &self.call {
            require(
                item["type"] == "function_call"
                    && item["call_id"] == *call
                    && item["name"] == *name
                    && item["arguments"] == self.body,
            )
        } else {
            let Some([content]) = item["content"].as_array().map(Vec::as_slice) else {
                return Err("unsupported_content");
            };
            require(item["type"] == "message" && item["role"] == "assistant")?;
            part(content, &self.body)
        }
    }

    fn update(
        &mut self,
        kind: &str,
        event: &Value,
        index: u32,
        assembly: &mut Assembler,
    ) -> Result<()> {
        if kind == "response.output_item.done" {
            require(self.stage == Stage::ItemDone)?;
            self.snapshot(&event["item"])?;
            self.stage = Stage::Closed;
            return Ok(());
        }
        require(event["item_id"] == self.id)?;
        if self.call.is_none() {
            require(event["content_index"] == 0)?;
        }
        match (&self.stage, kind) {
            (Stage::Message, "response.content_part.added") => {
                part(&event["part"], "")?;
                self.stage = Stage::Text;
            }
            (Stage::Text, "response.output_text.delta")
            | (Stage::Arguments, "response.function_call_arguments.delta") => {
                let delta = string(&event["delta"])?;
                let frame = if self.call.is_some() {
                    Frame::Delta(index, delta.as_bytes())
                } else {
                    Frame::Text(delta.as_bytes())
                };
                assembly.push(1, frame)?;
                self.body.push_str(delta);
            }
            (Stage::Text, "response.output_text.done") => {
                require(event["text"] == self.body)?;
                self.stage = Stage::TextDone;
            }
            (Stage::TextDone, "response.content_part.done") => {
                part(&event["part"], &self.body)?;
                self.stage = Stage::ItemDone;
            }
            (Stage::Arguments, "response.function_call_arguments.done") => {
                require(
                    event["arguments"] == self.body
                        && event
                            .get("name")
                            .is_none_or(|name| self.call.as_ref().is_some_and(|(_, n)| name == n)),
                )?;
                assembly.push(1, Frame::End(index))?;
                self.stage = Stage::ItemDone;
            }
            _ => return Err("unexpected_item_event"),
        }
        Ok(())
    }
}

impl State {
    fn add(&mut self, index: u32, item: &Value) -> Result<()> {
        let item_id = id(&item["id"])?;
        require(
            index as usize == self.items.len()
                && !self.items.iter().any(|i| i.id == item_id)
                && item["status"] == "in_progress",
        )?;
        let (call, stage) = match string(&item["type"])? {
            "function_call" => {
                let call = id(&item["call_id"])?;
                let name = id(&item["name"])?;
                require(
                    item["arguments"] == ""
                        && self.items.iter().all(|i| {
                            i.call.as_ref().is_some_and(|(_, n)| {
                                (n == "fabric_exec") == (name == "fabric_exec")
                            })
                        }),
                )?;
                self.assembly.push(1, Frame::Start(index, call, name))?;
                (Some((call.into(), name.into())), Stage::Arguments)
            }
            "message" => {
                require(
                    index == 0
                        && item["role"] == "assistant"
                        && item["content"].as_array().is_some_and(Vec::is_empty),
                )?;
                (None, Stage::Message)
            }
            _ => return Err("unsupported_output"),
        };
        self.items.push(Item {
            id: item_id.into(),
            call,
            body: String::new(),
            stage,
        });
        Ok(())
    }

    fn event(&mut self, name: Option<&str>, raw: &str) -> Result<bool> {
        require(json::unique(raw))?;
        let event: Value = serde_json::from_str(raw).map_err(|_| "invalid_event")?;
        let kind = string(&event["type"])?;
        require(
            name.is_none_or(|n| n == kind)
                && event["sequence_number"].as_u64() == Some(self.sequence)
                && (kind == "response.created") == (self.sequence == 0),
        )?;
        self.sequence += 1;
        let response = &event["response"];
        if let Some(model) = response.get("model") {
            let model = id(model)?;
            if let Some(expected) = &self.model {
                require(expected == model)?;
            } else {
                self.model = Some(model.into());
            }
        }
        match kind {
            "response.created" | "response.in_progress" => {
                let current = id(&response["id"])?;
                require(
                    self.items.is_empty()
                        && response["status"] == "in_progress"
                        && response
                            .get("output")
                            .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty)),
                )?;
                if self.response.is_empty() {
                    self.response = current.into();
                } else {
                    require(self.sequence == 2 && self.response == current)?;
                }
            }
            "response.completed"
            | "response.incomplete"
            | "response.failed"
            | "response.cancelled" => {
                require(response["id"] == self.response)?;
                if let Some(usage) = response.get("usage").filter(|v| !v.is_null()) {
                    let input = usage["input_tokens"].as_u64().ok_or("invalid_usage")?;
                    let output = usage["output_tokens"].as_u64().ok_or("invalid_usage")?;
                    let total = input.checked_add(output).ok_or("invalid_usage")?;
                    require(
                        usage
                            .get("total_tokens")
                            .is_none_or(|v| v.as_u64() == Some(total)),
                    )?;
                    self.assembly
                        .push(1, Frame::Usage(TokenUsage(input, output, None)))?;
                }
                if kind != "response.completed"
                    || response["status"] != "completed"
                    || !response["error"].is_null()
                    || !response["incomplete_details"].is_null()
                {
                    return Err("unsuccessful_response");
                }
                let output = response["output"].as_array().ok_or("missing_output")?;
                require(!output.is_empty() && output.len() == self.items.len())?;
                for (item, actual) in self.items.iter().zip(output) {
                    require(item.stage == Stage::Closed)?;
                    item.snapshot(actual)?;
                }
                self.assembly.push(1, Frame::Finish)?;
                return Ok(true);
            }
            _ => {
                let index = event["output_index"]
                    .as_u64()
                    .and_then(|i| u32::try_from(i).ok())
                    .ok_or("invalid_output_index")?;
                if kind == "response.output_item.added" {
                    self.add(index, &event["item"])?;
                } else {
                    let item = self
                        .items
                        .get_mut(index as usize)
                        .ok_or("unknown_output_item")?;
                    item.update(kind, &event, index, &mut self.assembly)?;
                }
            }
        }
        Ok(false)
    }
}
