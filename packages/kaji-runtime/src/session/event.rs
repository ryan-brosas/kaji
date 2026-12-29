use super::{CommandId, EvidenceId, Revision, TurnId};
use std::time::{SystemTime, UNIX_EPOCH};

/// Exclusive feed position. The reader must verify scope before replaying.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Cursor(pub(crate) String);

/// Parsing a cursor never grants access. Only its issuing journal can
/// verify the position and session.
impl std::str::FromStr for Cursor {
    type Err = super::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        // At most 16 hexadecimal digits, a dot and a 64-digit tag.
        if value.is_empty() || value.len() > 81 {
            return Err(super::Error::ExpiredCursor);
        }
        Ok(Self(value.into()))
    }
}

/// Pending user input in delivery order. Text stays in private journal
/// records. Supply this revision when withdrawing an item by command ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingInputs {
    pub revision: Revision,
    pub cursor: Cursor,
    pub steering: Vec<CommandId>,
    pub follow_ups: Vec<CommandId>,
}

/// Successful replay of every stored mutation, receipt, event and checkpoint
/// in one journal snapshot. This does not settle outstanding effects.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Verification {
    pub revision: Revision,
    pub cursor: Cursor,
    pub commands: usize,
    pub events: usize,
    pub checkpoints: usize,
}

/// Counts from a caller's observations of one verified journal. They do
/// not establish how many times a consumer applied an event.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DeliveryReport {
    /// Number of observations supplied, including repeats.
    pub deliveries: usize,
    /// Number of different committed events observed.
    pub distinct: usize,
    /// First observation of each repeated event, numbered from one in
    /// input order. The report contains no absolute journal positions.
    pub repeated: Vec<usize>,
}

/// A bounded structural trace from one verified journal snapshot.
/// Keep the cursors private to the host. Only the JSON is for display.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TracePage {
    /// Structural JSON in chronological order, with at most 256 events and
    /// at most 64 KiB. Payloads and identifiers are omitted.
    pub json: Vec<u8>,
    /// Inclusive end of this page, or the origin for an empty page.
    pub through: Cursor,
    /// Inclusive end to request for the preceding page, if one exists.
    pub older: Option<Cursor>,
}

/// A verified, non-runnable copy of one session journal. Keep the digest
/// separately to distinguish generations. It does not authenticate a sender.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Backup {
    pub verified: Verification,
    pub started_unix_sec: u64,
    pub digest: String,
}

/// A verified backup and one later or equal snapshot of the same journal.
/// Outstanding attempts describe each cut independently. Neither observation
/// authorizes a retry or proves the absence of later external effects.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct BackupComparison {
    pub backup: Backup,
    /// The open reservation at the backup cursor, even if since settled.
    pub outstanding: Option<OutstandingAttempt>,
    pub live: AttemptView,
    /// Commits present in the live snapshot beyond the saved prefix.
    pub later_revisions: usize,
}

/// A verified journal position and its one outstanding reservation, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttemptView {
    pub revision: Revision,
    pub cursor: Cursor,
    pub outstanding: Option<OutstandingAttempt>,
}

/// Model visibility at the start of a repository question. A declaration
/// does not authorize a call or guarantee that a granted path exists.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToolExplanation {
    pub model: &'static str,
    pub guest: bool,
    pub tool: &'static str,
    /// The declared function that provides this operation, if any.
    pub model_tool: Option<&'static str>,
}

/// Read-only estimate under the original binding. This does not settle
/// the previous request or authorize a replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReplacementReview {
    pub revision: Revision,
    pub cursor: Cursor,
    pub turn: TurnId,
    pub attempt: u64,
    pub route: &'static str,
    pub guest: bool,
    pub remaining_attempts: usize,
    /// A numeric provider delay applies independently of the budget.
    pub http_429: Option<Http429>,
    /// The request ceiling and unreserved budget are both zero for recordings.
    pub request_bound_microusd: u64,
    pub remaining_microusd: u64,
}

/// Local evidence only. A reservation can commit before provider dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OutstandingAttempt {
    pub attempt: u64,
    pub turn: TurnId,
    pub reserved_at: Revision,
    pub reserved_cursor: Cursor,
    /// Older reservations can lack a matching preparation.
    pub prepared_bytes: Option<usize>,
    /// BLAKE3 of the exact provider response ID, if observed. Private metadata,
    /// independent of the operator's report ID and the prepared request.
    pub response_digest: Option<[u8; 32]>,
    /// Present only if the provider returned HTTP 429. No retry is authorized.
    pub http_429: Option<Http429>,
    /// Missing usage is distinct from a report of zero tokens.
    pub usage: Option<AttemptUsage>,
    /// The owner recorded uncertainty. Counts cannot settle the attempt.
    pub reconciliation_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttemptUsage {
    /// True for counts supplied later by the operator.
    pub reviewed: bool,
    pub input: u64,
    pub output: u64,
    pub cache: super::CacheSummary,
}

/// Session-wide model accounting at one committed cursor. Totals include
/// only reported usage. A reservation is neither a send nor an invoice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageSummary {
    pub revision: Revision,
    pub cursor: Cursor,
    pub reservations: u64,
    pub reports: u64,
    /// Subset of reports supplied later by the operator.
    pub reviewed_reports: u64,
    pub missing_reports: u64,
    /// Earliest reserved attempt without token counts, including active work.
    pub first_missing: Option<u64>,
    pub input_tokens: u128,
    pub output_tokens: u128,
    pub cache: super::CacheSummary,
    /// The latest reservation if still outstanding. A partial stream can
    /// report usage before losing the final confirmation.
    pub outstanding: Option<u64>,
    /// Includes earlier uncertain attempts replaced with explicit approval.
    pub reconciliation_required: bool,
}

/// An ordered, exclusive page of committed events from one journal read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPage {
    pub events: Vec<Committed>,
    /// Position after the last returned event, even at the end of the feed.
    pub next: Cursor,
    pub more: bool,
}

impl Cursor {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub cursor: Cursor,
    pub revision: Revision,
    pub status: Status,
    pub recent: Vec<Committed>, // bounded authorized view at cursor
}
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Status {
    Idle,
    Running(TurnId),
    Held(TurnId),
    Uncertain(TurnId),
    Finished(TurnId),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub command: CommandId,
    pub turn: Option<TurnId>,
    pub revision: Revision,
    pub cursor: Cursor,
}

#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Change {
    GuestRejected(Diagnostic),
    /// The model can correct a confirmed rejection. No sibling ran.
    BatchRejected {
        count: usize,
        remaining: usize,
    },
    Accepted(CommandId),
    Promoted(CommandId),
    /// Answer selected as the new turn's parent, in this same session.
    Branched {
        from: Cursor,
    },
    Steered(CommandId),
    /// The original queued command, whose receipt remains available.
    Withdrawn(CommandId),
    Resumed(CommandId),
    Reserved(u64),
    /// The live owner cancelled this reserved attempt before dispatch.
    NotSent(u64),
    /// The user accepted possible duplicate billing for this old attempt.
    /// A new reservation still requires successful preparation.
    ReplacementApproved(u64),
    /// Evidence was rechecked for an unsent request invalidated by steering.
    PreparationDiscarded,
    Prepared {
        bytes: usize,
        digest: String,
    },
    /// The provider identified a stream. This is not a terminal or a bill.
    ResponseBound {
        attempt: u64,
        digest: [u8; 32],
    },
    CallsAccepted {
        count: usize,
    },
    Usage {
        input: u64,
        output: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache: Option<super::CacheCounters>,
    },
    /// Operator evidence about a specific prior reservation, not a terminal.
    LateUsage(super::ReviewedUsage),
    GuestWaiting {
        charged: u32,
    },
    GuestSettled {
        ordinal: u32,
    },
    GuestComplete,
    StopRequested,
    ToolSettled {
        evidence: EvidenceId,
    },
    /// Authorized read location, with one-based inclusive lines and a
    /// half-open UTF-8 byte range in the named source revision.
    Source {
        evidence: EvidenceId,
        path: String,
        first: usize,
        last: usize,
        start: usize,
        end: usize,
        revision: String,
    },
    Answer {
        text: String,
        cites: Vec<EvidenceId>,
    },
    Failed {
        code: String,
    },
    Stopped,
    /// The response status alone cannot establish acceptance or billing.
    Http429(Http429),
    ReconciliationRequired,
}

/// A provider hint, never a scheduled retry. No response text is retained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Http429 {
    /// A single numeric Retry-After value, including an explicit zero.
    pub retry_after_seconds: Option<u64>,
    /// Earliest replacement time for a positive delay. Older journals
    /// lack this field and cannot prove that the delay has elapsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before_unix_sec: Option<u64>,
}

impl Http429 {
    #[cfg(any(test, feature = "deepseek"))]
    pub(crate) fn observed(retry_after_seconds: Option<u64>, now: SystemTime) -> Self {
        let not_before_unix_sec = retry_after_seconds.filter(|&n| n > 0).and_then(|delay| {
            let elapsed = now.duration_since(UNIX_EPOCH).ok()?;
            // Round up so the stored deadline never shortens Retry-After.
            elapsed
                .as_secs()
                .checked_add(delay)?
                .checked_add(u64::from(elapsed.subsec_nanos() != 0))
        });
        Self {
            retry_after_seconds,
            not_before_unix_sec,
        }
    }

    pub(crate) fn delay_elapsed(self, now: SystemTime) -> bool {
        match self.retry_after_seconds {
            None | Some(0) => true,
            Some(_) => self.not_before_unix_sec.is_some_and(|deadline| {
                now.duration_since(UNIX_EPOCH)
                    .is_ok_and(|t| t.as_secs() >= deadline)
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Committed {
    pub cursor: Cursor,
    pub revision: Revision,
    pub turn: Option<TurnId>,
    pub change: Change,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub turn: TurnId,
    pub attempt: u64,
    pub text: String,
}

/// Guest compilation error. Offsets form a half-open UTF-8 byte range.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostic {
    pub code: String,
    pub start: usize,
    pub end: usize,
    pub expected: String,
    pub hint: String,
}
