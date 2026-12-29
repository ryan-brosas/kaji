//! Pin verified observations without sharing the journal or its cursor strings.
use crate::journal::writer::Writer;
use crate::session::{Cursor, DeliveryReport, Error, OpenOptions, SessionId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;

const CONTRACT: &str = "kaji inspector duplicates schema 1 handler 1";
const HELP: &str = "Return the first observation number of each repeated event, in order. The result lists repeated positions, total and truncated. Repetition does not prove a second effect.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    trace: String,
}

pub(crate) fn valid_handle(trace: &str) -> bool {
    trace.len() == 64
        && trace
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn argument(raw: &str) -> Option<String> {
    if raw.len() > 1024 || !raw.trim_start().starts_with('{') {
        return None;
    }
    let args: Arguments = serde_json::from_str(raw).ok()?;
    valid_handle(&args.trace).then_some(args.trace)
}

/// The report shared by the model and authorized host views.
/// Only the grant can resolve its report-local event references.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Duplicates {
    /// Opaque identifier for this ordered list of observations.
    pub trace: String,
    /// First observation number of each repeated event, starting at one.
    pub repeated: Vec<usize>,
    pub total: usize,
    pub truncated: bool,
}

/// One repeated event, without its private payload or journal position.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct InspectorEvent<'a> {
    pub trace: &'a str,
    pub first: usize,
    /// All positions in observation order, including the first.
    pub observations: Vec<usize>,
    /// The same event name used by the structural session trace.
    pub kind: &'static str,
}

impl Duplicates {
    pub(crate) fn matches(&self, raw: &str) -> bool {
        // Leave room for a second observation of this event and of each
        // repeated event first seen after it.
        !self.truncated
            && self.total == self.repeated.len()
            && self.total <= 128
            && self.repeated.windows(2).all(|pair| pair[0] < pair[1])
            && self
                .repeated
                .iter()
                .enumerate()
                .all(|(i, &n)| (1..=256 - self.total + i).contains(&n))
            && argument(raw).as_deref() == Some(&self.trace)
    }
}

/// The host can reject any contribution before publishing a replacement.
pub enum InspectorContribution<'a> {
    Snapshot(&'a DeliveryReport),
    DirectTool(&'a Value),
    #[cfg(feature = "guest")]
    GuestHelp(&'a str),
}

struct Generation {
    dir: PathBuf,
    source: SessionId,
    observed: Vec<Cursor>,
    result: Duplicates,
    tool: Value,
    #[cfg(feature = "guest")]
    help: String,
}

/// A host-owned installation of the built-in trace Inspector.
#[derive(Default)]
pub struct InspectorPackage(Option<Arc<Generation>>);

/// A revocable permission to read one immutable delivery report.
#[derive(Clone)]
pub struct InspectorGrant {
    generation: Arc<Generation>,
    revoked: CancellationToken,
}

/// Session options with explicit host grants.
pub struct SessionOptions {
    pub(crate) options: OpenOptions,
    pub(crate) grants: Grants,
}

#[derive(Clone, Default)]
pub(crate) struct Grants {
    pub(crate) inspector: Option<InspectorGrant>,
    #[cfg(all(feature = "guest", feature = "deepseek", target_os = "linux"))]
    pub(crate) catalog: Option<crate::program::import::Catalog>,
}

impl InspectorPackage {
    /// Stage all contributions privately. An error or dropped future leaves
    /// the current installation and all granted sessions intact.
    pub async fn install(
        &mut self,
        dir: PathBuf,
        source: SessionId,
        observed: Vec<Cursor>,
        mut review: impl FnMut(InspectorContribution<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if observed.len() > 256 {
            return Err(Error::Denied);
        }
        let mut digest = blake3::Hasher::new_derive_key(CONTRACT);
        serde_json::to_writer(&mut digest, &(source, &observed)).map_err(|_| Error::Denied)?;
        let dir = std::path::absolute(dir).map_err(|_| Error::Denied)?;
        let (report, observed) = Writer::verified(dir.clone(), source, move |_, journal| {
            Ok((journal.deliveries(&observed)?, observed))
        })
        .await?;
        review(InspectorContribution::Snapshot(&report))?;
        let trace = digest.finalize().to_hex().to_string();
        let tool = json!({"type":"function","function":{
            "name":"duplicates","description":HELP,
            "parameters":{"type":"object","additionalProperties":false,"required":["trace"],
                "properties":{"trace":{"type":"string","enum":[trace]}}}
        }});
        review(InspectorContribution::DirectTool(&tool))?;
        #[cfg(feature = "guest")]
        let help = {
            let help =
                format!("kaji.duplicates(\"{trace}\").await? returns an opaque report. {HELP}");
            review(InspectorContribution::GuestHelp(&help))?;
            help
        };
        self.0 = Some(Arc::new(Generation {
            dir,
            source,
            observed,
            result: Duplicates {
                trace,
                total: report.repeated.len(),
                repeated: report.repeated,
                truncated: false,
            },
            tool,
            #[cfg(feature = "guest")]
            help,
        }));
        Ok(())
    }

    /// Issue an independent grant for this generation. Keep a clone to revoke it.
    pub fn grant(&self) -> Result<InspectorGrant, Error> {
        Ok(InspectorGrant {
            generation: self.0.clone().ok_or(Error::Denied)?,
            revoked: CancellationToken::new(),
        })
    }
}

impl InspectorGrant {
    /// The only trace argument this grant accepts.
    pub fn trace(&self) -> Result<&str, Error> {
        if self.revoked.is_cancelled() {
            return Err(Error::Denied);
        }
        Ok(&self.generation.result.trace)
    }

    /// Read the pinned report without running a tool or submitting a command.
    pub fn report(&self) -> Result<&Duplicates, Error> {
        self.trace()?;
        Ok(&self.generation.result)
    }

    /// Resolve one of the report's repeated event references. Supply the
    /// displayed trace so that a stale link cannot select a different report.
    /// This read verifies the source journal and rechecks access on return.
    pub async fn expand(&self, trace: &str, first: usize) -> Result<InspectorEvent<'_>, Error> {
        let report = self.report()?;
        if report.trace != trace || report.repeated.binary_search(&first).is_err() {
            return Err(Error::Denied);
        }
        let generation = &self.generation;
        let selected = &generation.observed[first - 1];
        let cursor = selected.clone();
        let kind = Writer::verified(
            generation.dir.clone(),
            generation.source,
            move |_, journal| journal.delivery_kind(&cursor),
        )
        .await?;
        let observations = generation
            .observed
            .iter()
            .enumerate()
            .filter_map(|(i, cursor)| (cursor == selected).then_some(i + 1))
            .collect();
        Ok(InspectorEvent {
            trace: self.trace()?,
            first,
            observations,
            kind,
        })
    }

    /// Invalidate this grant and every clone. Other grants remain independent.
    pub fn revoke(&self) {
        self.revoked.cancel();
    }

    pub(crate) fn tool(&self) -> &Value {
        &self.generation.tool
    }

    #[cfg(feature = "guest")]
    pub(crate) fn help(&self) -> &str {
        &self.generation.help
    }

    pub(crate) fn read(&self, raw: &str) -> Result<Duplicates, Error> {
        if argument(raw).as_deref() != Some(self.trace()?) {
            return Err(Error::Denied);
        }
        Ok(self.generation.result.clone())
    }
}

impl From<OpenOptions> for SessionOptions {
    fn from(options: OpenOptions) -> Self {
        Self {
            options,
            grants: Grants::default(),
        }
    }
}

impl OpenOptions {
    /// Pin this Inspector generation for the session, including recovery.
    pub fn with_inspector(self, grant: &InspectorGrant) -> SessionOptions {
        let mut options = SessionOptions::from(self);
        options.grants.inspector = Some(grant.clone());
        options
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) mod tests;
