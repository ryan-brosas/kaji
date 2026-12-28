//! Prompt cache counters describe a subset of reported input. Retain
//! conflicting provider values so the original claim remains reviewable.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheCounters {
    pub hits: Option<u64>,
    pub misses: Option<u64>,
    /// The alternate prompt_tokens_details.cached_tokens claim.
    pub cached_tokens: Option<u64>,
}

impl CacheCounters {
    /// Return (cached, uncached) only when every supplied counter agrees.
    pub fn split(self, input: u64) -> Option<(u64, u64)> {
        let hits = self
            .hits
            .or(self.cached_tokens)
            .or_else(|| input.checked_sub(self.misses?))?;
        let misses = input.checked_sub(hits)?;
        if self.cached_tokens.is_some_and(|n| n != hits) || self.misses.is_some_and(|n| n != misses)
        {
            return None;
        }
        Some((hits, misses))
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CacheSummary {
    pub classified_reports: u64,
    pub disputed_reports: u64,
    #[serde(serialize_with = "decimal")]
    pub cached_tokens: u128,
    #[serde(serialize_with = "decimal")]
    pub uncached_tokens: u128,
    /// Reported input without a reliable split, including disputes.
    #[serde(serialize_with = "decimal")]
    pub unclassified_tokens: u128,
}

pub(crate) fn decimal<S: serde::Serializer>(n: &u128, s: S) -> Result<S::Ok, S::Error> {
    s.collect_str(n)
}

impl CacheSummary {
    pub(crate) fn record(&mut self, input: u64, cache: Option<CacheCounters>) {
        if let Some((hits, misses)) = cache.and_then(|c| c.split(input)) {
            self.classified_reports += 1;
            self.cached_tokens += u128::from(hits);
            self.uncached_tokens += u128::from(misses);
        } else {
            self.disputed_reports += u64::from(cache.is_some());
            self.unclassified_tokens += u128::from(input);
        }
    }
}
