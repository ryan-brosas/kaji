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
        let (binding, _) = route.bind(options.clone(), None).map_err(Error::other)?;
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

    // binding() checks the divisor and the minimum slots before use.
    fn child_slots(options: &DeepSeekOptions) -> u64 {
        ((options.max_cost_microusd / options.request_bound_microusd - 1) / 2)
            .min(crate::journal::Turn::MAX_ATTEMPTS as u64)
    }

    pub(super) fn budget(&self) -> crate::fix::team::ModelBudget {
        let (slots, cost_microusd) = match self.live() {
            Some((_, options)) => (Self::child_slots(&options), options.max_cost_microusd),
            None => (crate::journal::Turn::MAX_ATTEMPTS as u64, 0),
        };
        crate::fix::team::ModelBudget {
            requests: 2 * slots as u32 + 1,
            cost_microusd,
        }
    }

    pub(super) fn inspector(&self, delegate: bool) -> ModelProfile {
        let bind = |options: &DeepSeekOptions| {
            let mut opts = options.clone();
            let unit = opts.request_bound_microusd;
            opts.max_cost_microusd = Self::child_slots(options) * unit;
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
