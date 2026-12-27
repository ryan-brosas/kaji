//! Incremental, bounded framing for the non-thinking chat-completions route.
//! A finish reason closes call slots. Only `[DONE]` followed by clean EOF can
//! release a terminal to the owner.
#[cfg(test)]
mod tests;
mod wire;
use super::Route;
use crate::model::stream::{Assembler, Frame, Terminal};
use wire::{Chunk, Usage};

const MAX_RECORD: usize = 64 * 1024;
const MAX_RESPONSE: usize = 1024 * 1024;

pub(crate) struct Decoder {
    attempt: u64,
    assembler: Assembler,
    total: usize,
    record: usize,
    line: Vec<u8>,
    after_cr: bool,
    data: String,
    response: Option<String>,
    model: Option<String>,
    slots: Vec<u32>,
    usage: Option<Usage>,
    progress: usize,
    // Even a rejected choice can be followed by a Zro usage trailer.
    outcome: Option<Result<(), &'static str>>,
    done: bool,
    failed: bool,
    route: Route,
}

impl Decoder {
    pub(crate) fn new(attempt: u64) -> Self {
        Self {
            attempt,
            assembler: Assembler::new(attempt),
            total: 0,
            record: 0,
            line: Vec::new(),
            after_cr: false,
            data: String::new(),
            response: None,
            model: None,
            slots: Vec::new(),
            usage: None,
            progress: 0,
            outcome: None,
            done: false,
            failed: false,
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

    pub(crate) fn usage(&self) -> Option<(u64, u64)> {
        self.assembler.usage()
    }

    pub(super) fn exceeds_cost(&self, bound_microusd: u64) -> bool {
        self.usage
            .as_ref()
            .and_then(|u| u.cost)
            .is_some_and(|usd| usd > bound_microusd as f64 / 1_000_000.0)
    }

    pub(crate) fn cache_split(&self) -> Option<(u64, u64)> {
        self.usage.as_ref()?.cache_split()
    }

    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        mut preview: impl FnMut(&str),
    ) -> Result<(), &'static str> {
        if std::mem::replace(&mut self.failed, true) {
            return Err("closed_stream");
        }
        if bytes.len() > MAX_RESPONSE - self.total {
            return Err("response_limit");
        }
        self.total += bytes.len();
        for &b in bytes {
            if std::mem::take(&mut self.after_cr) && b != b'\n' {
                self.end_line(&mut preview)?;
            }
            if self.done {
                return Err("after_done");
            }
            if self.record == MAX_RECORD {
                return Err("record_limit");
            }
            self.record += 1;
            match b {
                b'\r' => self.after_cr = true,
                b'\n' => self.end_line(&mut preview)?,
                _ => self.line.push(b),
            }
        }
        self.failed = false;
        Ok(())
    }

    fn end_line(&mut self, preview: &mut impl FnMut(&str)) -> Result<(), &'static str> {
        let line = str::from_utf8(&self.line).map_err(|_| "invalid_utf8")?;
        if line.is_empty() {
            self.record = 0;
            if self.data.pop().is_some() {
                self.event(preview)?;
                self.data.clear();
            }
        } else if let Some(value) = line.strip_prefix("data:") {
            self.data.push_str(value.strip_prefix(' ').unwrap_or(value));
            self.data.push('\n');
        } else if line == "data" {
            self.data.push('\n');
        } else if !line.starts_with(':') {
            return Err("unsupported_sse_field");
        }
        self.line.clear();
        Ok(())
    }

    fn event(&mut self, preview: &mut impl FnMut(&str)) -> Result<(), &'static str> {
        if self.data == "[DONE]" {
            if self.outcome.is_none() {
                return Err("missing_finish");
            }
            self.assembler.push(self.attempt, Frame::Finish)?;
            self.done = true;
            return Ok(());
        }
        let chunk: Chunk = serde_json::from_str(&self.data).map_err(|_| "invalid_chunk")?;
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
        if self.route == Route::Zro && chunk.id.as_deref().is_none_or(|id| id.trim().is_empty()) {
            return Err("missing_response_id");
        }
        if self
            .response
            .as_ref()
            .is_some_and(|id| Some(id) != chunk.id.as_ref())
        {
            return Err("response_mismatch");
        }
        self.response = chunk.id;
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
            Frame::Usage(usage.prompt_tokens, usage.completion_tokens),
        )?;
        self.usage = Some(usage);
        Ok(())
    }

    pub(crate) fn finish(
        mut self,
        validate: impl Fn(&str, &str) -> bool,
    ) -> Result<Terminal, &'static str> {
        if !self.failed && self.after_cr && self.line.is_empty() && self.data == "[DONE]\n" {
            self.end_line(&mut |_| {})?;
        }
        if self.failed || !self.done {
            return Err("interrupted");
        }
        self.outcome.ok_or("interrupted")??;
        self.assembler.eof(validate)
    }
}
