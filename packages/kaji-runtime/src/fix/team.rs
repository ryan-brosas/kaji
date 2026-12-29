//! Operator-driven local team board. Each accepted command is one journal row.
//! The local operator chooses roles. Remote peers use a separate pinned binding.
#[cfg(all(feature = "guest", feature = "deepseek"))]
pub(super) mod budget;
mod context;
pub mod peer;
mod state;
mod trace;
pub use context::context;
pub use trace::trace;
#[cfg(test)]
mod tests;

use super::{Report, Review, Step};
use crate::{
    journal::sqlite::Store,
    session::{SessionId, Target},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Error, ErrorKind, Result},
    path::{Path, PathBuf},
};

const PROFILE: &str = "kaji/team/1";
pub const MAX_REQUEST: usize = 16 * 1024;
const MAX_MESSAGES: usize = 128;
const MAX_PEERS: usize = 20;
const MAX_TRANSFERS: usize = 20;
pub(super) const MAX_TASKS: usize = 16;
const MAX_ATTEMPTS: usize = 32;
const MAX_ASSIGNMENTS: usize = 2 * MAX_ATTEMPTS;
// A legacy 128-entry log could hold at most 64 plans. Each required
// a claim or rejection before it. Preserve every such board on replay.
const MAX_PLANS: usize = 64;
// Each message allows a local review, a processing receipt and a reply. Each claim
// can end once. Each plan can be approved, settled, sent for review,
// reviewed and rejected at most once. Reserve room for all of them.
// Reserve a withdrawal for every assignment, even after the last offer.
// Allow one model limit and at most one reservation per claim.
// Withdrawal replaces processing. Each peer can be revoked once, which
// can require one replacement reviewer on each unfinished task.
const MAX_LOG: usize = 4 * MAX_MESSAGES
    + 3 * MAX_ATTEMPTS
    + 6 * MAX_PLANS
    + 2 * MAX_ASSIGNMENTS
    + MAX_PEERS * (1 + MAX_TASKS)
    + MAX_TRANSFERS
    + 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Create {
    pub id: String,
    pub lead: String,
    pub peers: Vec<String>,
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifications: Option<VerificationLimits>,
    pub tasks: Vec<Task>,
}

/// Worst-case model requests and cost in millionths of a US dollar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelBudget {
    pub requests: u32,
    pub cost_microusd: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationLimits {
    pub total: u32,
    pub concurrent: u32,
}

#[derive(Debug, Serialize)]
pub struct Verifications {
    pub limits: VerificationLimits,
    pub remaining: u32,
    /// Plan revisions still waiting for a terminal fix receipt.
    pub active: Vec<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub requires: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub id: String,
    pub board: String,
    pub expected: u64,
    pub actor: String,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Retire the current lead. Only a previously unused identity can
    /// take over, so a worker can never approve its own submission.
    TransferLead {
        successor: String,
    },
    Revoke {
        peer: String,
    },
    ReplaceReviewer {
        task: String,
        peer: String,
    },
    WithdrawMessage {
        message: u64,
    },
    LimitModels {
        budget: ModelBudget,
    },
    /// Internal receipt for one authorized team work plan.
    ReserveModels {
        task: String,
        epoch: u32,
        budget: ModelBudget,
    },
    Assign {
        task: String,
        peer: String,
    },
    Unassign {
        task: String,
    },
    Claim {
        task: String,
    },
    Release {
        task: String,
        epoch: u32,
    },
    Plan {
        task: String,
        epoch: u32,
        text: String,
        fix_dir: PathBuf,
        digest: String,
    },
    Reject {
        task: String,
        epoch: u32,
        plan: u64,
        reason: String,
    },
    Approve {
        task: String,
        epoch: u32,
        plan: u64,
    },
    Settle {
        plan: u64,
        digest: String,
    },
    RequestReview {
        task: String,
        epoch: u32,
        plan: u64,
        digest: String,
    },
    Review {
        task: String,
        epoch: u32,
        plan: u64,
        digest: String,
    },
    Complete {
        task: String,
        epoch: u32,
        fix_dir: PathBuf,
        digest: String,
    },
    Message {
        to: String,
        text: String,
    },
    /// Internal admission for one operator-selected local inbox reviewer.
    AdmitReview {
        message: u64,
        session: String,
    },
    Processed {
        message: u64,
    },
    Reply {
        message: u64,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub session: String,
    pub digest: String,
    /// Hash of the complete proposal, including the base, patch and command.
    pub proposal_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Receipt {
    pub revision: u64,
    #[serde(flatten)]
    pub request: Request,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settled: Option<Artifact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion: Option<Artifact>,
}

#[derive(Debug, Serialize)]
pub struct Board {
    pub board: String,
    pub revision: u64,
    pub id: String,
    pub lead: String,
    pub peers: Vec<String>,
    pub attempts: u32,
    pub remaining: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verifications: Option<Verifications>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_models: Option<ModelBudget>,
    pub tasks: BTreeMap<String, Work>,
    pub log: Vec<Receipt>,
}

/// One outstanding offer. Only a successful claim spends an attempt.
#[derive(Debug, Serialize)]
pub struct Assignment {
    pub peer: String,
    pub revision: u64,
}

#[derive(Debug, Serialize)]
pub struct Work {
    pub requires: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment: Option<Assignment>,
    pub owner: Option<String>,
    pub epoch: u32,
    pub plan: Option<Plan>,
    pub completion: Option<Artifact>,
}

#[derive(Debug, Serialize)]
pub struct Plan {
    pub revision: u64,
    pub text: String,
    pub fix_dir: PathBuf,
    pub proposal: Artifact,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified: Option<Artifact>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Blocked,
    Ready,
    Claimed,
    Submitted,
    Approved,
    AwaitingReview,
    Reviewed,
    Completed,
}

fn denied(reason: &'static str) -> Error {
    Error::new(ErrorKind::PermissionDenied, reason)
}

fn require(ok: bool, reason: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(denied(reason)) }
}

fn bounded(value: &impl Serialize) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value)?;
    require(bytes.len() <= MAX_REQUEST, "team request too large")?;
    Ok(bytes)
}

#[derive(Clone, Copy)]
enum Evidence {
    Pending,
    Accepted,
    Settled,
}

// Only the fix journal supplies evidence. Neither a caller's report nor a
// message saying that a test passed is an acceptance decision.
fn evidence(dir: &Path, required: Evidence) -> Result<Artifact> {
    let review = Review::show(dir)?;
    if matches!(required, Evidence::Settled) {
        require(
            matches!(
                review.steps().last(),
                Some(Step::Stopped | Step::Cleaned | Step::Accepted)
            ),
            "verification has no confirmed stop, cleanup or acceptance",
        )?;
    } else if matches!(required, Evidence::Accepted) {
        verified_tests(&review)?;
    } else {
        review.check_pending(dir)?;
    }
    artifact(&review)
}

fn verified_tests(review: &Review) -> Result<(&Report, &Report)> {
    review.accepted_patch()?;
    let [
        Step::Preparing { .. },
        Step::Proposed { .. },
        Step::TestingBase,
        Step::Baseline { report: base },
        Step::Applying,
        Step::TestingCandidate,
        Step::Candidate { report: candidate },
        Step::Accepted,
    ] = review.steps()
    else {
        return Err(denied("incomplete fix verification"));
    };
    require(
        !base.success
            && !base.timed_out
            && matches!(base.code, Some(1..=124))
            && candidate.success
            && !candidate.timed_out
            && candidate.code == Some(0),
        "fix verification failed",
    )?;
    Ok((base, candidate))
}

fn artifact(review: &Review) -> Result<Artifact> {
    Ok(Artifact {
        session: review.session.clone(),
        digest: review.digest.clone(),
        proposal_hash: proposal_hash(review)?,
    })
}

fn proposal_hash(review: &Review) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(review.proposal())?)
        .to_hex()
        .to_string())
}

/// Create one immutable graph. Replaying the same creation returns the
/// original revision-one view, even when later requests have committed.
pub fn create(dir: &Path, request: Create) -> Result<Board> {
    let bytes = bounded(&request)?;
    let mut board = Board::new(request)?;
    let mut store = match Store::acquire(dir, PROFILE, Some(Target::New)) {
        Ok(store) => store,
        Err(crate::session::Error::Conflict) => {
            let (id, rows) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
            if let Some(first) = rows.first() {
                require(first == &bytes, "board already exists")?;
                board.board = id.to_string();
                return Ok(board);
            }
            // A process may have died after creating the store but before
            // appending the initial graph. append(0) still fences this race.
            Store::acquire(dir, PROFILE, Some(Target::Existing(SessionId(id))))
                .map_err(Error::other)?
        }
        Err(error) => return Err(Error::other(error)),
    };
    store.append(0, &bytes).map_err(Error::other)?;
    board.board = store.incarnation().to_string();
    Ok(board)
}

fn replay(id: u128, rows: Vec<Vec<u8>>) -> Result<Board> {
    require(rows.len() <= MAX_LOG + 1, "team history limit exceeded")?;
    let mut rows = rows.into_iter();
    let first = rows.next().ok_or_else(|| denied("missing team graph"))?;
    let mut board = Board::new(serde_json::from_slice(&first)?)?;
    board.board = id.to_string();
    // A receipt records the observed fix identity. Reopening the board never
    // reads an external directory or re-runs a decision against newer inputs.
    for row in rows {
        let (request, proof): (Request, Option<Artifact>) = serde_json::from_slice(&row)?;
        let receipt = board.apply(request, |_, _| {
            proof.clone().ok_or_else(|| denied("missing team evidence"))
        })?;
        require(
            receipt.proof() == proof.as_ref(),
            "unexpected team evidence",
        )?;
    }
    Ok(board)
}

/// Read the durable graph, current task states and serial message history.
pub fn show(dir: &Path) -> Result<Board> {
    let (id, rows) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
    replay(id, rows)
}

/// A non-consuming view. Save the returned board ID and revision together.
#[derive(Debug, Serialize)]
pub struct Inbox<'a> {
    pub board: &'a str,
    pub revision: u64,
    pub entries: Vec<&'a Receipt>,
}

/// The latest board receipt for one direct message. A local review can
/// produce a private report without advancing the board past admission.
#[derive(Debug, Serialize)]
pub struct Delivery<'a> {
    pub message: u64,
    pub status: DeliveryStatus,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<&'a str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Stored,
    Admitted,
    Processed,
    Replied,
}

impl Board {
    /// Local operator view in message order. Keep review session IDs out
    /// of peer projections. Reading this snapshot never acknowledges mail.
    pub fn deliveries(&self, actor: &str, board: &str) -> Result<Vec<Delivery<'_>>> {
        let mut visible = BTreeMap::new();
        for row in self.inbox(actor, board, 0)?.entries {
            if matches!(row.request.action, Action::Message { .. }) {
                visible.insert(
                    row.revision,
                    Delivery {
                        message: row.revision,
                        status: DeliveryStatus::Stored,
                        revision: row.revision,
                        session: None,
                    },
                );
            }
        }
        // Acknowledgments and replies go to the sender's inbox. Correlate
        // them only with messages still visible to the recipient.
        for row in &self.log {
            let (message, status, session) = match &row.request.action {
                Action::AdmitReview { message, session } => {
                    (message, DeliveryStatus::Admitted, Some(session.as_str()))
                }
                Action::Processed { message } => (message, DeliveryStatus::Processed, None),
                Action::Reply { message, .. } => (message, DeliveryStatus::Replied, None),
                _ => continue,
            };
            if let Some(item) = visible.get_mut(message) {
                item.session = session.or(item.session);
                item.status = status;
                item.revision = row.revision;
            }
        }
        Ok(visible.into_values().collect())
    }
}

impl Receipt {
    fn proof(&self) -> Option<&Artifact> {
        self.completion
            .as_ref()
            .or(self.verified.as_ref())
            .or(self.settled.as_ref())
            .or(self.proposal.as_ref())
    }
}

/// Submit one request. Retry an unconfirmed write with the original request
/// ID and unchanged payload, including its original expected revision.
pub fn send(dir: &Path, request: Request) -> Result<Receipt> {
    require(
        !matches!(request.action, Action::ReserveModels { .. }),
        "only a work plan can reserve model requests",
    )?;
    require(
        !matches!(request.action, Action::AdmitReview { .. }),
        "only a local reviewer can reserve a message",
    )?;
    submit(dir, request, |_| Ok(()), evidence)
}

/// Only the review owner can create this receipt. Retry an admitted
/// session without changing the original expected revision.
#[cfg(feature = "guest")]
pub(crate) fn admit_review(
    dir: &Path,
    board: &Board,
    member: &str,
    message: u64,
    session: &str,
) -> Result<()> {
    let action = Action::AdmitReview {
        message,
        session: session.into(),
    };
    let mut hash = blake3::Hasher::new_derive_key("kaji/team/1 inbox review");
    hash.update(session.as_bytes());
    let id = hash.finalize().to_hex().to_string();
    // The grant names a specific message, not a quiet board. Resolve the
    // admission revision only after locking and rechecking that message.
    let (store, board) = locked_board(dir, &board.board)?;
    board.pending_message(member, message)?;
    let expected = board
        .log
        .iter()
        .find(|r| r.request.id == id)
        .map_or(board.revision, |r| r.request.expected);
    let request = Request {
        id,
        board: board.board.clone(),
        expected,
        actor: member.into(),
        action,
    };
    let bytes = bounded(&request)?;
    submit_locked(store, board, request, bytes, evidence)?;
    Ok(())
}

fn locked_board(dir: &Path, expected: &str) -> Result<(Store, Board)> {
    let id = expected
        .parse::<u128>()
        .map_err(|_| denied("invalid board"))?;
    let store = Store::acquire(dir, PROFILE, Some(Target::Existing(SessionId(id))))
        .map_err(Error::other)?;
    let board = replay(id, store.load().map_err(Error::other)?)?;
    require(board.board == expected, "invalid board")?;
    Ok((store, board))
}

fn submit(
    dir: &Path,
    request: Request,
    authorize: impl FnOnce(&Board) -> Result<()>,
    observe: impl FnOnce(&Path, Evidence) -> Result<Artifact>,
) -> Result<Receipt> {
    let bytes = bounded(&request)?;
    let (store, board) = locked_board(dir, &request.board)?;
    authorize(&board)?;
    submit_locked(store, board, request, bytes, observe)
}

fn submit_locked(
    mut store: Store,
    mut board: Board,
    request: Request,
    bytes: Vec<u8>,
    observe: impl FnOnce(&Path, Evidence) -> Result<Artifact>,
) -> Result<Receipt> {
    if let Some(prior) = board.log.iter().find(|r| r.request.id == request.id) {
        require(
            serde_json::to_vec(&prior.request)? == bytes,
            "team request ID reused",
        )?;
        return Ok(prior.clone());
    }
    let receipt = board.apply(request, observe)?;
    let row = serde_json::to_vec(&(&receipt.request, receipt.proof()))?;
    store
        .append(receipt.request.expected, &row)
        .map_err(Error::other)?;
    Ok(receipt.clone())
}

/// Identity of one outstanding, independent review from the reviewer's inbox.
#[derive(Debug, Serialize)]
pub struct ReviewKey<'a> {
    pub board: &'a str,
    pub task: &'a str,
    pub epoch: u32,
    pub plan: u64,
    pub reviewer: &'a str,
    pub digest: &'a str,
}

/// The patch is private. Test logs, commands and host paths stay with the operator.
#[derive(Debug, Serialize)]
pub struct ReviewEvidence<'a> {
    #[serde(flatten)]
    pub request: ReviewKey<'a>,
    pub proposal_hash: String,
    pub patch: String,
    pub baseline: TestOutcome,
    pub candidate: TestOutcome,
}

#[derive(Debug, Serialize)]
pub struct TestOutcome {
    pub success: bool,
    pub timed_out: bool,
    pub code: Option<i32>,
    pub truncated: bool,
}

impl From<&Report> for TestOutcome {
    fn from(report: &Report) -> Self {
        Self {
            success: report.success,
            timed_out: report.timed_out,
            code: report.code,
            truncated: report.truncated,
        }
    }
}

/// Prepare a snapshot for private delivery by the local operator. This neither
/// records a decision nor grants a peer access to another member's directory.
pub fn review_evidence<'a>(
    dir: &Path,
    fix: &Path,
    request: ReviewKey<'a>,
) -> Result<ReviewEvidence<'a>> {
    // Keep the board stable until the evidence has been checked and copied.
    let (_lock, mut board) = locked_board(dir, request.board)?;
    let (path, expected) = board.task(request.task)?.pending_review(
        request.reviewer,
        request.epoch,
        request.plan,
        request.digest,
    )?;
    require(path == fix, "wrong fix location")?;
    let review = Review::show(fix)?;
    let (base, candidate) = verified_tests(&review)?;
    require(artifact(&review)? == *expected, "review evidence changed")?;
    Ok(ReviewEvidence {
        request,
        proposal_hash: expected.proposal_hash.clone(),
        patch: review.proposal().patch.clone(),
        baseline: base.into(),
        candidate: candidate.into(),
    })
}

/// Preview two completed board tasks in order. The operator selects a trusted
/// local board and a fresh destination. The board and parents stay unchanged.
pub fn integrate(
    dir: &Path,
    expected_board: &str,
    tasks: [&str; 2],
    child: &Path,
    resolution: Option<String>,
) -> Result<Review> {
    // Completion is terminal. We only need a board snapshot, even if other
    // tasks advance while Git builds the new candidate.
    let board = show(dir)?;
    require(board.board == expected_board, "wrong board")?;
    require(tasks[0] != tasks[1], "expected two distinct tasks")?;
    let target = std::path::absolute(child)?;
    let parent = target.parent().ok_or_else(|| denied("missing parent"))?;
    require(
        !parent.canonicalize()?.starts_with(dir.canonicalize()?),
        "choose an integration directory outside the board",
    )?;
    let completed = |id: &str| {
        let work = board.tasks.get(id).ok_or_else(|| denied("unknown task"))?;
        let (Status::Completed, Some(plan), Some(proof)) =
            (work.status, &work.plan, &work.completion)
        else {
            return Err(denied("task is not complete"));
        };
        require(
            evidence(&plan.fix_dir, Evidence::Accepted)? == *proof,
            "completed fix changed",
        )?;
        Ok((plan.fix_dir.as_path(), proof.digest.as_str()))
    };
    super::integrate(
        completed(tasks[0])?,
        completed(tasks[1])?,
        child,
        resolution,
    )
}
