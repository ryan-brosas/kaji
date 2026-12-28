//! Count reservations from pinned journals, even before a child can
//! deliver a report. Parent events are references, never extra charges.
use super::*;
use crate::session::{CacheSummary, Session, decimal};

#[derive(Default, Debug, Serialize)]
pub struct Counts {
    pub reservations: u64,
    pub missing_reports: u64,
    #[serde(serialize_with = "decimal")]
    pub input_tokens: u128,
    #[serde(serialize_with = "decimal")]
    pub output_tokens: u128,
    pub cache: CacheSummary,
    pub outstanding: u64,
    pub reconciliation_required: u64,
}

#[derive(Debug, Serialize)]
pub struct Usage {
    pub recorded: bool,
    /// Sum of the configured per-request bounds. Not a provider invoice.
    #[serde(serialize_with = "decimal")]
    pub reserved_microusd: u128,
    pub lead: Option<Counts>,
    pub editor: Option<Counts>,
    pub reviewer: Option<Counts>,
    pub total: Counts,
}

async fn child(dir: PathBuf, session: &str) -> Result<Counts> {
    let usage = Session::usage(dir, session.parse().map_err(Error::other)?)
        .await
        .map_err(Error::other)?;
    Ok(Counts {
        reservations: usage.reservations,
        missing_reports: usage.missing_reports,
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        cache: usage.cache,
        outstanding: u64::from(usage.outstanding.is_some()),
        reconciliation_required: u64::from(usage.reconciliation_required),
    })
}

fn verify(pinned: &Option<(&String, Counts)>, report: &child::Report) -> Result<()> {
    require(
        pinned.as_ref().is_some_and(|(session, c)| {
            *session == &report.session
                && c.reservations == report.attempts
                && c.input_tokens == u128::from(report.input_tokens)
                && c.output_tokens == u128::from(report.output_tokens)
                && c.outstanding == 0
        }),
        "child usage changed",
    )
}

fn editor(draft: author::Draft) -> Counts {
    let mut cache = CacheSummary::default();
    if let Some(report) = draft.report() {
        cache.record(report.0, report.2);
    }
    let usage = draft.usage();
    let (input, output) = usage.unwrap_or_default();
    Counts {
        reservations: u64::from(draft.reserved()),
        missing_reports: u64::from(draft.reserved() && usage.is_none()),
        cache,
        input_tokens: input.into(),
        output_tokens: output.into(),
        outstanding: u64::from(draft.unconfirmed()),
        reconciliation_required: u64::from(draft.unconfirmed()),
    }
}

/// Read each child once, without a checkout or provider. An unpinned
/// child has no authority to send. A missing pinned journal fails closed.
pub async fn usage(dir: &Path) -> Result<Usage> {
    let root = dir.to_owned();
    let work = tokio::task::spawn_blocking(move || show(&root)).await??;
    let (mut lead, mut draft, mut reviewer) = (None, None, None);
    for event in &work.events {
        match event {
            Event::Investigating { session } => {
                lead = Some((session, child(dir.join("lead"), session).await?))
            }
            Event::Reviewing { session } => {
                reviewer = Some((session, child(dir.join("reviewer"), session).await?))
            }
            Event::Drafted { digest } => {
                let path = dir.join("draft");
                let current = tokio::task::spawn_blocking(move || author::show(&path)).await??;
                require(&current.digest == digest, "different draft")?;
                draft = Some(current);
            }
            Event::Assigned { lead: report, .. } => verify(&lead, report)?,
            Event::Reviewed {
                reviewer: report, ..
            } => verify(&reviewer, report)?,
            Event::Proposed { usage, .. } => require(
                draft
                    .as_ref()
                    .is_some_and(|d| d.received() && d.usage() == *usage),
                "editor usage changed",
            )?,
            _ => (),
        }
    }
    let lead = lead.map(|(_, counts)| counts);
    let reviewer = reviewer.map(|(_, counts)| counts);
    let draft = draft.map(editor);
    let mut total = Counts::default();
    for c in [&lead, &draft, &reviewer].into_iter().flatten() {
        total.reservations += c.reservations;
        total.missing_reports += c.missing_reports;
        total.input_tokens += c.input_tokens;
        total.output_tokens += c.output_tokens;
        total.cache.classified_reports += c.cache.classified_reports;
        total.cache.disputed_reports += c.cache.disputed_reports;
        total.cache.cached_tokens += c.cache.cached_tokens;
        total.cache.uncached_tokens += c.cache.uncached_tokens;
        total.cache.unclassified_tokens += c.cache.unclassified_tokens;
        total.outstanding += c.outstanding;
        total.reconciliation_required += c.reconciliation_required;
    }
    let unit = match &work.plan.task.models {
        Models::Recorded { .. } => None,
        Models::DeepSeek { options } | Models::Zro { options } => {
            Some(options.request_bound_microusd)
        }
    };
    let root = dir.to_owned();
    let latest = tokio::task::spawn_blocking(move || show(&root)).await??;
    require(
        latest.digest == work.digest,
        "work advanced during accounting",
    )?;
    Ok(Usage {
        recorded: unit.is_none(),
        reserved_microusd: u128::from(unit.unwrap_or_default()) * u128::from(total.reservations),
        lead,
        editor: draft,
        reviewer,
        total,
    })
}
