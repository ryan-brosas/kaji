//! Incremental, bounded framing for the non-thinking chat-completions route.
//! A finish reason closes call slots. Only `[DONE]` followed by clean EOF can
//! release a terminal to the owner.
#[cfg(test)]
mod tests;
mod wire;
use super::Route;
use crate::model::stream::{Assembler, Frame, Terminal, TokenUsage};
use wire::{Chunk, Usage};

use crate::model::stream::sse::Framing;
#[cfg(test)]
use crate::model::stream::sse::MAX_RECORD;

pub(crate) struct Decoder {
    attempt: u64,
    assembler: Assembler,
    framing: Framing,
    response: Option<[u8; 32]>,
    model: Option<String>,
    slots: Vec<u32>,
    cost: Option<f64>,
    progress: usize,
    // Even a rejected choice can be followed by a Zro usage trailer.
    outcome: Option<Result<(), &'static str>>,
    done: bool,
    route: Route,
}

impl Decoder {
    pub(crate) fn new(attempt: u64) -> Self {
        Self {
            attempt,
            assembler: Assembler::new(attempt),
            framing: Framing::default(),
            response: None,
            model: None,
            slots: Vec::new(),
            cost: None,
            progress: 0,
            outcome: None,
            done: false,
            route: Route::Native,
        }
    }

    pub(super) fn require_model(&mut self, model: &str, route: Route) {
        self.model = Some(model.to_owned());
        self.route = route;
    }

    pub(crate) fn progress(&self) -> usize {
        self.progress
    }

    pub(crate) fn usage(&self) -> Option<TokenUsage> {
        self.assembler.usage()
    }

    pub(super) fn response_digest(&self) -> Option<[u8; 32]> {
        self.response
    }

    pub(super) fn exceeds_cost(&self, bound_microusd: u64) -> bool {
        self.cost
            .is_some_and(|usd| usd > bound_microusd as f64 / 1_000_000.0)
    }

    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        mut preview: impl FnMut(&str),
    ) -> Result<(), &'static str> {
        let mut framing = std::mem::take(&mut self.framing);
        let result = framing.push(bytes, false, |_, data| {
            self.event(data, &mut preview)?;
            Ok(self.done)
        });
        self.framing = framing;
        result
    }

    fn event(&mut self, data: &str, preview: &mut impl FnMut(&str)) -> Result<(), &'static str> {
        if data == "[DONE]" {
            if self.outcome.is_none() {
                return Err("missing_finish");
            }
            self.assembler.push(self.attempt, Frame::Finish)?;
            self.done = true;
            return Ok(());
        }
        let chunk: Chunk = serde_json::from_str(data).map_err(|_| "invalid_chunk")?;
        if self
            .model
            .as_ref()
            .is_some_and(|m| Some(m) != chunk.model.as_ref())
        {
            return Err("model_mismatch");
        }
        if self.route != Route::Zro
            && (chunk.service_tier.is_some() || chunk.prompt_token_ids || chunk.prompt_text)
        {
            return Err("invalid_chunk");
        }
        let response = match chunk.id.as_deref() {
            Some(id) if id.trim().is_empty() => return Err("missing_response_id"),
            Some(id) if id.len() > 512 || id.chars().any(char::is_control) => {
                return Err("invalid_response_id");
            }
            Some(id) => Some(*blake3::hash(id.as_bytes()).as_bytes()),
            None if self.route == Route::Zro => return Err("missing_response_id"),
            None => None,
        };
        if self.response.is_some_and(|id| Some(id) != response) {
            return Err("response_mismatch");
        }
        self.response = response;
        if self.route == Route::Zro && self.outcome.is_some() && chunk.choices.is_empty() {
            return self.account(chunk.usage.ok_or("missing_usage")?);
        }
        if self.outcome.is_some() || chunk.choices.len() != 1 {
            return Err("unexpected_choice");
        }
        let choice = chunk.choices.into_iter().next().ok_or("missing_choice")?;
        if self.route != Route::Zro && (choice.token_ids || choice.stop_reason) {
            return Err("invalid_chunk");
        }
        if choice.index != 0 {
            return Err("unexpected_choice");
        }
        if let Some(usage) = chunk.usage {
            if choice.finish_reason.is_none() {
                return Err("premature_usage");
            }
            self.account(usage)?;
        }
        let delta = choice.delta;
        if delta.role.is_some_and(|role| role != "assistant")
            || delta.reasoning_content.is_some_and(|s| !s.is_empty())
            || delta.refusal.is_some()
        {
            return Err("unsupported_output");
        }
        if let Some(text) = delta.content
            && let Some(piece) = self
                .assembler
                .push(self.attempt, Frame::Text(text.as_bytes()))?
        {
            preview(piece);
            self.progress += 1;
        }
        for call in delta.tool_calls.into_iter().flatten() {
            let index = call.index;
            if call.r#type.is_some_and(|kind| kind != "function") {
                return Err("unsupported_call");
            }
            match (call.id, call.function.name) {
                (Some(id), Some(name)) => {
                    self.assembler
                        .push(self.attempt, Frame::Start(index, &id, &name))?;
                    self.slots.push(index);
                    self.progress += 1;
                }
                (None, None) if call.function.arguments.is_some() => {}
                _ => return Err("incomplete_identity"),
            }
            if let Some(args) = call.function.arguments {
                self.assembler
                    .push(self.attempt, Frame::Delta(index, args.as_bytes()))?;
                self.progress += usize::from(!args.is_empty());
            }
        }
        if let Some(reason) = choice.finish_reason {
            self.outcome = Some(match (reason.as_str(), self.slots.is_empty()) {
                ("stop", true) => Ok(()),
                ("tool_calls", false) => {
                    for &slot in &self.slots {
                        self.assembler.push(self.attempt, Frame::End(slot))?;
                    }
                    Ok(())
                }
                ("length", _) => Err("length_stop"),
                ("content_filter", _) => Err("refusal"),
                _ => return Err("unsupported_terminal"),
            });
            self.progress += 1;
        }
        Ok(())
    }

    fn account(&mut self, usage: Usage) -> Result<(), &'static str> {
        usage.validate(self.route)?;
        self.assembler.push(
            self.attempt,
            Frame::Usage(TokenUsage(
                usage.prompt_tokens,
                usage.completion_tokens,
                usage.counters(),
            )),
        )?;
        self.cost = usage.cost;
        Ok(())
    }

    pub(crate) fn finish(
        self,
        validate: impl Fn(&str, &str) -> bool,
    ) -> Result<Terminal, &'static str> {
        self.framing.finish()?;
        self.outcome.ok_or("interrupted")??;
        self.assembler.eof(validate)
    }
}
