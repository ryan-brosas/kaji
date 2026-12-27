//! One reviewed provider binding, split into two read-only sessions and a
//! single tool-free submission. The same limits apply on every reopen.
use crate::{
    fix::author::Provider,
    model::deepseek::Route,
    session::{DeepSeekOptions, ModelProfile, Response},
};
use serde::{Deserialize, Serialize};
use std::io::{Error, Result};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "route", rename_all = "lowercase", deny_unknown_fields)]
pub enum Models {
    Recorded {
        lead: Vec<Response>,
        edit: String,
        reviewer: Vec<Response>,
    },
    Zro {
        options: DeepSeekOptions,
    },
    DeepSeek {
        options: DeepSeekOptions,
    },
}

impl Models {
    fn live(&self) -> Option<(Route, DeepSeekOptions)> {
        match self {
            Self::Zro { options } => Some((Route::Zro, options.clone())),
            Self::DeepSeek { options } => Some((Route::Native, options.clone())),
            Self::Recorded { .. } => None,
        }
    }

    pub(super) fn binding(&self) -> Result<String> {
        let Some((route, options)) = self.live() else {
            return Ok("recorded".into());
        };
        let (binding, _) = route.bind(options.clone()).map_err(Error::other)?;
        // Direct mode needs a handle, a read and an answer. A guest can
        // acquire a handle and read in one call. Reserve one edit as well.
        let minimum = if options.guest { 5 } else { 7 };
        if options.max_cost_microusd / options.request_bound_microusd < minimum {
            return Err(Error::other(
                "insufficient budget for two sourced answers and an edit",
            ));
        }
        Ok(blake3::hash(&binding).to_hex().to_string())
    }

    pub(super) fn inspector(&self, delegate: bool) -> ModelProfile {
        let bind = |options: &DeepSeekOptions| {
            let mut opts = options.clone();
            let unit = opts.request_bound_microusd;
            // binding() checked the divisor and minimum number of requests.
            let slots = ((opts.max_cost_microusd / unit - 1) / 2).min(8);
            opts.max_cost_microusd = slots * unit;
            opts
        };
        match self {
            Self::Zro { options } => ModelProfile::Zro(bind(options)),
            Self::DeepSeek { options } => ModelProfile::DeepSeek(bind(options)),
            Self::Recorded { lead, reviewer, .. } => {
                ModelProfile::Recorded(if delegate { reviewer } else { lead }.clone())
            }
        }
    }

    pub(super) fn author(&self) -> (Provider, Option<&str>) {
        let tool_free = |options: &DeepSeekOptions| DeepSeekOptions {
            guest: false,
            max_cost_microusd: options.request_bound_microusd,
            ..options.clone()
        };
        match self {
            Self::Zro { options } => (Provider::Zro(tool_free(options)), None),
            Self::DeepSeek { options } => (Provider::DeepSeek(tool_free(options)), None),
            Self::Recorded { edit, .. } => (Provider::Recorded, Some(edit)),
        }
    }
}
