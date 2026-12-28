//! Strict decode keeps duplicate fields out of the normalized stream.
//! The non-thinking, text-only profile rejects unsupported output blocks.
use super::Route;
use serde::Deserialize;

// Zro emits null placeholders. Never accept prompt text or raw token IDs.
// Remember presence so the native profile can retain its own wire contract.
fn received_null<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    <()>::deserialize(d).map(|_| true)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Chunk {
    pub id: Option<String>,
    pub model: Option<String>,
    pub choices: Vec<Choice>,
    pub usage: Option<Usage>,
    pub service_tier: Option<String>,
    #[serde(default, deserialize_with = "received_null")]
    pub prompt_token_ids: bool,
    #[serde(default, deserialize_with = "received_null")]
    pub prompt_text: bool,
    #[serde(rename = "object")]
    _object: Option<String>,
    #[serde(rename = "created")]
    _created: Option<u64>,
    #[serde(rename = "system_fingerprint")]
    _fingerprint: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    pub index: u32,
    pub delta: Delta,
    pub finish_reason: Option<String>,
    #[serde(default, deserialize_with = "received_null")]
    pub stop_reason: bool,
    #[serde(default, deserialize_with = "received_null")]
    pub token_ids: bool,
    #[serde(rename = "logprobs")]
    _logprobs: Option<()>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Delta {
    pub role: Option<String>,
    pub content: Option<String>,
    pub tool_calls: Option<Vec<Tool>>,
    pub reasoning_content: Option<String>,
    pub refusal: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Tool {
    pub index: u32,
    pub id: Option<String>,
    pub r#type: Option<String>,
    pub function: Function,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Function {
    pub name: Option<String>,
    pub arguments: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    total_tokens: Option<u64>,
    pub cost: Option<f64>,
    prompt_cache_hit_tokens: Option<u64>,
    prompt_cache_miss_tokens: Option<u64>,
    prompt_tokens_details: Option<InputDetails>,
    completion_tokens_details: Option<OutputDetails>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputDetails {
    cached_tokens: Option<u64>,
    created_cache_tokens: Option<u64>,
    audio_tokens: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OutputDetails {
    reasoning_tokens: Option<u64>,
    audio_tokens: Option<u64>,
    accepted_prediction_tokens: Option<u64>,
    rejected_prediction_tokens: Option<u64>,
}

impl Usage {
    pub(super) fn validate(&self, route: Route) -> Result<(), &'static str> {
        // Provider cost metadata never frees a reservation.
        if self
            .cost
            .is_some_and(|cost| route != Route::Zro || !cost.is_finite() || cost < 0.0)
        {
            return Err("unsupported_cost");
        }
        let total = self
            .prompt_tokens
            .checked_add(self.completion_tokens)
            .ok_or("usage_overflow")?;
        if self.total_tokens.is_some_and(|n| n != total) {
            return Err("inconsistent_usage");
        }
        let output = self.completion_tokens_details.as_ref();
        if output.and_then(|d| d.reasoning_tokens).unwrap_or_default() > 0 {
            return Err("unsupported_reasoning");
        }
        // OpenAI-compatible usage can name unused counters.
        // This route never requests either. Reject any reported activity.
        for count in [
            self.prompt_tokens_details
                .as_ref()
                .and_then(|d| d.created_cache_tokens),
            self.prompt_tokens_details
                .as_ref()
                .and_then(|d| d.audio_tokens),
            output.and_then(|d| d.audio_tokens),
            output.and_then(|d| d.accepted_prediction_tokens),
            output.and_then(|d| d.rejected_prediction_tokens),
        ]
        .into_iter()
        .flatten()
        {
            if route != Route::Zro || count != 0 {
                return Err("unsupported_usage");
            }
        }
        Ok(())
    }

    pub(super) fn counters(&self) -> Option<crate::session::CacheCounters> {
        let counters = crate::session::CacheCounters {
            hits: self.prompt_cache_hit_tokens,
            misses: self.prompt_cache_miss_tokens,
            cached_tokens: self
                .prompt_tokens_details
                .as_ref()
                .and_then(|d| d.cached_tokens),
        };
        (counters != Default::default()).then_some(counters)
    }
}
