//! A local coding task owns its plan, approval and child identities. The
//! inspection, draft and fix journals remain authoritative for their effects.
mod child;
mod models;
mod supervisor;
mod usage;
pub use supervisor::{BoardSchedule, BoardSupervisor, WakeList};
pub use usage::{Counts, Usage, usage};
#[cfg(test)]
mod tests;
use super::{Decision, Review, Step, author, git, team::budget::Claim, workflow};
use crate::{
    journal::sqlite::Store,
    program,
    session::{SessionId, Target},
};
pub use models::Models;
use serde::{Deserialize, Serialize};
use std::{
    io::{Error, Result},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const PROFILE: &str = "kaji/work/1";

/// Replacements require membership in both lists. For creation, `files`
/// supplies the lead's sources and `editable` names one absent destination.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub goal: String,
    pub files: Vec<String>,
    pub editable: Vec<String>,
    pub argv: Vec<String>,
    pub models: Models,
}

impl Task {
    fn new_file(&self) -> Result<&str> {
        match self.editable.as_slice() {
            [file] => Ok(file),
            _ => Err(Error::other("expected one new file")),
        }
    }

    fn review_files(&self, scope: EditScope) -> Vec<String> {
        let mut files = self.files.clone();
        if scope == EditScope::Create {
            files.extend_from_slice(&self.editable);
        }
        files
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    session: String,
    source: PathBuf,
    device: u64,
    inode: u64,
    base: git::Snapshot,
    revisions: Vec<(String, String)>,
    binding: String,
    expires: u64,
    #[serde(default, skip_serializing_if = "EditScope::is_single")]
    edit_mode: EditScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    team: Option<Claim>,
    // The plan pins the exact child prompts across upgrades. Older plans
    // delegated the lead's question verbatim.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    neutral_review: bool,
    task: Task,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditScope {
    #[default]
    Single,
    Batch,
    Files,
    Create,
}

impl EditScope {
    fn is_single(&self) -> bool {
        *self == Self::Single
    }

    fn mode(self) -> author::DraftMode {
        match self {
            Self::Single => author::DraftMode::Single,
            Self::Batch | Self::Files => author::DraftMode::Batch,
            Self::Create => author::DraftMode::Create,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Assignment {
    One {
        file: String,
        change: String,
        review: String,
    },
    Files {
        files: Vec<String>,
        change: String,
        review: String,
    },
}

impl Assignment {
    fn parts(&self) -> (&[String], &str, &str) {
        match self {
            Self::One {
                file,
                change,
                review,
            } => (std::slice::from_ref(file), change, review),
            Self::Files {
                files,
                change,
                review,
            } => (files, change, review),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Verdict {
    approved: bool,
    reason: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Cancelled,
    Investigating {
        session: String,
    },
    Assigned {
        lead: child::Report,
        assignment: Assignment,
    },
    Drafted {
        digest: String,
    },
    Proposed {
        session: String,
        digest: String,
        usage: Option<(u64, u64)>,
        lines: (usize, usize),
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        additional_lines: Vec<(usize, usize)>,
    },
    TeamApproved {
        plan: u64,
    },
    Verified {
        digest: String,
    },
    Reviewing {
        session: String,
    },
    Reviewed {
        reviewer: child::Report,
        verdict: Verdict,
    },
    Accepting {
        approval: String,
    },
    Accepted {
        digest: String,
    },
    Discarding {
        approval: String,
    },
    Discarded {
        digest: String,
    },
}

#[derive(Debug, Serialize)]
pub struct Work {
    /// Stable approval for running one plan. Recovery uses this same value.
    pub authorization: String,
    /// Commit-specific digest for the operator's final decision.
    pub digest: String,
    plan: Plan,
    events: Vec<Event>,
    fix: Option<Review>,
}

fn require(ok: bool, reason: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::other(reason))
    }
}

fn text(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.len() <= max && !s.contains('\0')
}

enum Admission {
    Ready,
    Wait,
    Pin(u64),
}

impl Plan {
    fn admission(&self, authorization: &str, fix: &Path, events: &[Event]) -> Result<Admission> {
        let Some(team) = &self.team else {
            return Ok(Admission::Ready);
        };
        if team.await_approval
            && let Some((session, digest)) = proposal(events)
        {
            let pinned = approved_plan(events);
            let review = Review::show(fix)?;
            let active = team.approval(authorization, fix, session, digest, pinned, &review)?;
            if pinned.is_none() {
                review.check_pending(fix)?;
            }
            return match (pinned, active) {
                (Some(prior), Some(current)) if prior == current => Ok(Admission::Ready),
                (None, next) if matches!(events.last(), Some(Event::Proposed { .. })) => {
                    Ok(next.map_or(Admission::Wait, Admission::Pin))
                }
                _ => Err(Error::other("missing pinned team approval")),
            };
        }
        team.admit(authorization, events.is_empty())?;
        Ok(Admission::Ready)
    }

    fn check(&self) -> Result<()> {
        workflow::check_window(self.expires)?;
        if self.edit_mode == EditScope::Create {
            // Git status alone can miss an ignored file at the destination.
            git::require_absent(&self.source, self.task.new_file()?)?;
        }
        let m = self.source.symlink_metadata()?;
        require(
            m.is_dir()
                && (m.dev(), m.ino()) == (self.device, self.inode)
                && self.task.models.binding()? == self.binding
                && git::snapshot(&self.source)? == self.base
                && program::revisions(&self.source, self.task.files.clone())
                    .map_err(Error::other)?
                    == self.revisions,
            "source, grants or provider changed",
        )
    }
}

/// Freeze the operator's disclosure, edit and sandboxed test permissions.
/// Planning never connects to a model or runs a test.
pub fn plan(root: &Path, dir: &Path, task: Task) -> Result<Work> {
    plan_with_mode(root, dir, task, author::EditMode::Single)
}

/// Pin the permitted edit format in the authorization before investigating.
/// A batch still targets one file and gets one test pair and one review.
pub fn plan_with_mode(
    root: &Path,
    dir: &Path,
    task: Task,
    edit_mode: author::EditMode,
) -> Result<Work> {
    let scope = match edit_mode {
        author::EditMode::Single => EditScope::Single,
        author::EditMode::Batch => EditScope::Batch,
    };
    prepare_plan(root, dir, task, scope, None)
}

/// Authorize one proposal covering every editable file in the supplied order.
pub fn plan_files(root: &Path, dir: &Path, task: Task) -> Result<Work> {
    prepare_plan(root, dir, task, EditScope::Files, None)
}

/// Authorize a proposal for one new file, visible only in the candidate.
pub fn plan_create(root: &Path, dir: &Path, task: Task) -> Result<Work> {
    prepare_plan(root, dir, task, EditScope::Create, None)
}

/// Bind a work plan to the board's current claim without reserving or sending.
pub fn plan_for_team(
    root: &Path,
    dir: &Path,
    task: Task,
    edit_mode: EditScope,
    board: &Path,
    name: &str,
) -> Result<Work> {
    prepare_plan(root, dir, task, edit_mode, Some((board, name, false)))
}

/// Require board approval for this exact proposal before running tests.
pub fn plan_for_team_approval(
    root: &Path,
    dir: &Path,
    task: Task,
    edit_mode: EditScope,
    board: &Path,
    name: &str,
) -> Result<Work> {
    prepare_plan(root, dir, task, edit_mode, Some((board, name, true)))
}

fn prepare_plan(
    root: &Path,
    dir: &Path,
    task: Task,
    edit_mode: EditScope,
    board: Option<(&Path, &str, bool)>,
) -> Result<Work> {
    if edit_mode == EditScope::Files {
        require(
            (2..=4).contains(&task.editable.len()),
            "expected two to four editable files",
        )?;
    }
    let source = root.canonicalize()?;
    let parent = std::path::absolute(dir)?
        .parent()
        .ok_or_else(|| Error::other("missing parent"))?
        .canonicalize()?;
    require(
        !parent.starts_with(&source) && !dir.try_exists()?,
        "choose a new state directory outside the checkout",
    )?;
    require(text(&task.goal, 768), "invalid task goal")?;
    program::validate_files(&task.files).map_err(Error::other)?;
    program::validate_files(&task.editable).map_err(Error::other)?;
    if edit_mode == EditScope::Create {
        // The reviewer must be able to read the new file under the same
        // path policy and total grant limit as any other assignment.
        let grants = task.review_files(edit_mode);
        program::validate_files(&grants).map_err(Error::other)?;
        crate::actions::Inspector::open(&source, grants)
            .map_err(|_| Error::other("invalid reviewer grants"))?;
    } else {
        require(
            task.editable.iter().all(|file| task.files.contains(file)),
            "edit outside file grants",
        )?;
    }
    workflow::validate_command(&task.argv)?;
    let binding = task.models.binding()?;
    let team = board
        .map(|(dir, name, await_approval)| -> Result<Claim> {
            let mut claim = Claim::pin(dir, name, task.models.budget(), &source)?;
            claim.await_approval = await_approval;
            Ok(claim)
        })
        .transpose()?;
    let meta = source.metadata()?;
    let base = git::snapshot(&source)?;
    if edit_mode == EditScope::Create {
        require(
            git::create_target(&source, task.new_file()?)?.base == base,
            "checkout changed during planning",
        )?;
    }
    for f in &task.files {
        require(
            git::target(&source, f)?.base == base,
            "file differs from committed source",
        )?;
    }
    let revisions = program::revisions(&source, task.files.clone()).map_err(Error::other)?;
    let mut store = Store::acquire(dir, PROFILE, Some(Target::New)).map_err(Error::other)?;
    let plan = Plan {
        session: store.incarnation().to_string(),
        source,
        device: meta.dev(),
        inode: meta.ino(),
        base,
        revisions,
        binding,
        expires: workflow::now()? + 900,
        edit_mode,
        team,
        neutral_review: true,
        task,
    };
    store
        .append(0, &serde_json::to_vec(&plan)?)
        .map_err(Error::other)?;
    drop(store);
    show(dir)
}

pub fn show(dir: &Path) -> Result<Work> {
    let (id, rows) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
    decode(dir, id, rows)
}

/// The approval state of a recorded, gated team proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalStatus {
    /// The original work window remains open until this Unix timestamp.
    Waiting { expires: u64 },
    /// The exact proposal is approved and can be handed back to `run`.
    Ready,
}

/// Observe a recorded proposal without advancing the journals or running Git.
/// A ready result is advisory. Only `run` can recheck the checkout and admit
/// the next step under the writer lock.
pub fn approval_status(dir: &Path, authorization: &str) -> Result<ApprovalStatus> {
    approval_status_at(dir, authorization, workflow::now()?)
}

fn approved_plan(events: &[Event]) -> Option<u64> {
    events.iter().find_map(|event| match event {
        Event::TeamApproved { plan } => Some(*plan),
        _ => None,
    })
}

fn recorded_claim<'a>(work: &'a Work, authorization: &str) -> Result<&'a Claim> {
    require(
        authorization == work.authorization,
        "stale work authorization",
    )?;
    work.plan
        .team
        .as_ref()
        .filter(|team| {
            team.await_approval && matches!(work.plan.task.models, Models::Recorded { .. })
        })
        .ok_or_else(|| Error::other("expected recorded work with team approval"))
}

fn approval_status_at(dir: &Path, authorization: &str, now: u64) -> Result<ApprovalStatus> {
    let work = show(dir)?;
    let team = recorded_claim(&work, authorization)?;
    require(now < work.plan.expires, "approval window expired")?;
    let fix = dir.join("draft/fix");
    let review = work
        .fix
        .as_ref()
        .ok_or_else(|| Error::other("missing fix"))?;
    require(!review.stop_requested(&fix)?, "fix stop requested")?;
    let (session, digest) =
        proposal(&work.events).ok_or_else(|| Error::other("missing proposal"))?;
    let pinned = approved_plan(&work.events);
    match (work.events.last(), pinned) {
        (Some(Event::Proposed { .. }), None) => (),
        (Some(Event::TeamApproved { .. }), Some(_)) => {
            verification_decision(review, digest)?;
        }
        (
            Some(Event::Verified { .. } | Event::Reviewing { .. } | Event::Reviewed { .. }),
            Some(_),
        ) => {
            require(review.digest == verification(&work.events)?, "fix changed")?;
        }
        _ => return Err(Error::other("work is not awaiting or resuming approval")),
    }
    match team.approval(authorization, &fix, session, digest, pinned, review)? {
        None => Ok(ApprovalStatus::Waiting {
            expires: work.plan.expires,
        }),
        Some(_) => Ok(ApprovalStatus::Ready),
    }
}

fn decode(dir: &Path, id: u128, rows: Vec<Vec<u8>>) -> Result<Work> {
    let (first, rest) = rows
        .split_first()
        .ok_or_else(|| Error::other("missing work plan"))?;
    let plan: Plan = serde_json::from_slice(first)?;
    require(plan.session == id.to_string(), "wrong work session")?;
    let authorization = blake3::hash(first).to_hex().to_string();
    let mut hash = blake3::Hasher::new_derive_key("kaji/work/1 approval");
    hash.update(authorization.as_bytes());
    let mut events = Vec::new();
    for row in rest {
        hash.update(&(row.len() as u64).to_be_bytes());
        hash.update(row);
        events.push(serde_json::from_slice(row)?);
    }
    let fix = if let Some((session, _)) = proposal(&events) {
        let review = Review::show(&dir.join("draft/fix"))?;
        require(review.session == session, "different fix session")?;
        Some(review)
    } else {
        None
    };
    Ok(Work {
        authorization,
        digest: hash.finalize().to_hex().to_string(),
        plan,
        events,
        fix,
    })
}

struct Writer {
    store: Store,
    revision: u64,
}

impl Writer {
    fn open(dir: &Path) -> Result<(Self, Work)> {
        let (id, _) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
        let store = Store::acquire(dir, PROFILE, Some(Target::Existing(SessionId(id))))
            .map_err(Error::other)?;
        let rows = store.load().map_err(Error::other)?;
        let revision = rows.len() as u64;
        Ok((Self { store, revision }, decode(dir, id, rows)?))
    }
    fn append(&mut self, step: Event) -> Result<()> {
        #[cfg(test)]
        if let Ok(stage) = std::env::var("KAJI_WORK_CUT")
            && serde_json::to_value(&step)?["stage"] == stage
        {
            std::process::exit(71);
        }
        self.store
            .append(self.revision, &serde_json::to_vec(&step)?)
            .map_err(Error::other)?;
        self.revision += 1;
        Ok(())
    }
    fn pin(&mut self, previous: Option<SessionId>, id: SessionId, delegate: bool) -> Result<()> {
        if let Some(previous) = previous {
            return require(previous == id, "child changed");
        }
        let session = id.to_string();
        self.append(if delegate {
            Event::Reviewing { session }
        } else {
            Event::Investigating { session }
        })
    }
}

fn child_id(events: &[Event]) -> Result<Option<SessionId>> {
    match events.last() {
        Some(Event::Investigating { session } | Event::Reviewing { session }) => {
            Ok(Some(session.parse().map_err(Error::other)?))
        }
        _ => Ok(None),
    }
}

/// Withdraw a pending plan under the same lock that admits its first run.
/// Repeating the decision never starts a child or requires a credential.
pub fn cancel(dir: &Path, authorization: &str) -> Result<Work> {
    let (mut writer, work) = Writer::open(dir)?;
    require(
        authorization == work.authorization,
        "stale work authorization",
    )?;
    match work.events.as_slice() {
        [] => writer.append(Event::Cancelled)?,
        [Event::Cancelled] => return Ok(work),
        _ => return Err(Error::other("work has already started")),
    }
    drop(writer);
    show(dir)
}

/// Investigate, propose one patch, test it, then ask a separate model
/// session to check the candidate. Reopening uses the same plan approval.
pub async fn run(dir: &Path, authorization: &str) -> Result<Work> {
    run_with_revocation(
        dir,
        authorization,
        tokio_util::sync::CancellationToken::new(),
    )
    .await
}

/// Live request cancellation belongs to this process. Pass a fresh host
/// token on each open, including when resuming from another process.
pub async fn run_with_revocation(
    dir: &Path,
    authorization: &str,
    revocation: tokio_util::sync::CancellationToken,
) -> Result<Work> {
    let (mut writer, mut work) = Writer::open(dir)?;
    match &mut work.plan.task.models {
        Models::DeepSeek { options } | Models::Zro { options } => {
            options.revocation = revocation.clone()
        }
        Models::Recorded { .. } => {}
    }
    require(
        authorization == work.authorization,
        "stale work authorization",
    )?;
    require(
        !matches!(work.events.last(), Some(Event::Cancelled)),
        "work plan cancelled",
    )?;
    let plan = &work.plan;
    let task = &plan.task;
    let draft = dir.join("draft");
    let fix = draft.join("fix");
    let mut events = work.events;
    loop {
        if matches!(
            events.last(),
            Some(
                Event::Reviewed { .. }
                    | Event::Accepting { .. }
                    | Event::Accepted { .. }
                    | Event::Discarding { .. }
                    | Event::Discarded { .. }
            )
        ) {
            break;
        }
        require(!revocation.is_cancelled(), "work cancelled")?;
        plan.check()?;
        match plan.admission(authorization, &fix, &events)? {
            Admission::Wait => break,
            Admission::Pin(plan) => {
                writer.append(Event::TeamApproved { plan })?;
                events.push(Event::TeamApproved { plan });
                continue;
            }
            Admission::Ready => (),
        }
        let event = match events.last() {
            None | Some(Event::Investigating { .. }) => {
                let data = serde_json::json!({"goal":task.goal,"files":task.files,"editable":task.editable});
                let (instruction, recipient) = if plan.neutral_review {
                    (
                        "Suggest a private review question for the operator.",
                        "operator",
                    )
                } else {
                    (
                        "Delegate a specific question to an independent reviewer.",
                        "reviewer",
                    )
                };
                let question = if plan.edit_mode == EditScope::Create {
                    format!(
                        "Investigate by reading the relevant granted source with tools. Guest programs must return the read pages. The single editable path is a new file. Do not try to read it. {instruction} Task data: {data}\nYour entire final answer must be ONE JSON object with string fields file (the exact new path), change (what to create), review (question for {recipient}). No commentary or markdown."
                    )
                } else if plan.edit_mode == EditScope::Files {
                    format!(
                        "Investigate by reading EVERY editable file with tools. Guest programs must return the read pages. {instruction} Task data: {data}\nYour entire final answer must be ONE JSON object with files (copy the editable array exactly in order), change (specific fix as a string), review (question as a string). No commentary or markdown."
                    )
                } else {
                    format!(
                        "Investigate by reading the relevant granted source with tools. Select one editable file you read. {instruction} Task data: {data}\nOnce you locate the defect, stop reading. Your entire final answer must be ONE JSON object with string fields file (exact path), change (specific fix), review (question for {recipient}). No commentary or markdown."
                    )
                };
                let expected = child_id(&events)?;
                let lead = child::investigate(
                    &plan.source,
                    &dir.join("lead"),
                    task.files.clone(),
                    task.models.inspector(false),
                    &question,
                    expected,
                    |id| writer.pin(expected, id, false),
                )
                .await?;
                require(
                    lead.answer.trim_start().starts_with('{'),
                    "expected an assignment object",
                )?;
                let assignment: Assignment = serde_json::from_str(&lead.answer)?;
                let (files, change, review) = assignment.parts();
                let approved = match &assignment {
                    Assignment::One { file, .. } => {
                        plan.edit_mode != EditScope::Files && task.editable.contains(file)
                    }
                    Assignment::Files { .. } => {
                        plan.edit_mode == EditScope::Files && files == task.editable
                    }
                };
                require(
                    approved
                        && (plan.edit_mode == EditScope::Create
                            || files.iter().all(|file| lead.paths.contains(file)))
                        && text(change, 1024)
                        && text(review, 768),
                    "unsupported or uninspected assignment",
                )?;
                Event::Assigned { lead, assignment }
            }
            Some(Event::Assigned { assignment, .. }) => {
                let (targets, change, _) = assignment.parts();
                let files: Vec<_> = targets.iter().map(String::as_str).collect();
                let instruction = format!("{}\nRequested change: {change}", task.goal);
                let (provider, _) = task.models.author();
                let prepared = if draft.try_exists()? {
                    author::recover_plan(
                        &plan.source,
                        &draft,
                        &files,
                        &instruction,
                        &task.argv,
                        provider,
                        plan.edit_mode.mode(),
                    )?
                } else {
                    author::prepare_draft(
                        &plan.source,
                        &draft,
                        &files,
                        &instruction,
                        task.argv.clone(),
                        provider,
                        plan.edit_mode.mode(),
                    )?
                };
                Event::Drafted {
                    digest: prepared.digest,
                }
            }
            Some(Event::Drafted { digest }) => {
                let (provider, reply) = task.models.author();
                let proposal = author::generate(&draft, digest, provider, reply).await?;
                proposal.check_pending(&fix)?;
                let result = author::show(&draft)?;
                let ranges = result.changed_lines()?;
                let (&lines, rest) = ranges
                    .split_first()
                    .ok_or_else(|| Error::other("missing changed lines"))?;
                Event::Proposed {
                    session: proposal.session,
                    digest: proposal.digest,
                    usage: result.usage(),
                    lines,
                    additional_lines: rest.to_vec(),
                }
            }
            Some(Event::Proposed { .. } | Event::TeamApproved { .. }) => {
                let (session, digest) =
                    proposal(&events).ok_or_else(|| Error::other("missing proposal"))?;
                let review = Review::show(&fix)?;
                require(review.session == session, "different fix session")?;
                let tested = match verification_decision(&review, digest)? {
                    Some(decision) => workflow::decide(&fix, &review.digest, decision)?,
                    None => review,
                };
                tested.check_candidate(&fix)?;
                Event::Verified {
                    digest: tested.digest,
                }
            }
            Some(Event::Verified { .. } | Event::Reviewing { .. }) => {
                let assignment = events
                    .iter()
                    .find_map(|e| match e {
                        Event::Assigned { assignment, .. } => Some(assignment),
                        _ => None,
                    })
                    .ok_or_else(|| Error::other("missing assignment"))?;
                let (files, _, lead_question) = assignment.parts();
                // Even a question can contain the lead's proposed solution or
                // verdict. The operator can still inspect it in Assigned.
                let review = if plan.neutral_review {
                    "Does this candidate meet the stated goal without introducing a regression?"
                } else {
                    lead_question
                };
                let ranges = events
                    .iter()
                    .find_map(|e| match e {
                        Event::Proposed {
                            lines,
                            additional_lines,
                            ..
                        } => Some(
                            std::iter::once(*lines)
                                .chain(additional_lines.iter().copied())
                                .collect::<Vec<_>>(),
                        ),
                        _ => None,
                    })
                    .ok_or_else(|| Error::other("missing changed lines"))?;
                require(files.len() == ranges.len(), "wrong number of changed files")?;
                let digest = verification(&events)?;
                let grants = task.review_files(plan.edit_mode);
                let question = if plan.edit_mode == EditScope::Files {
                    let changed: Vec<_> = files.iter().zip(&ranges).collect();
                    format!(
                        "Review this tested candidate independently. Task data: {}\nEach changed entry gives a file and an inclusive line range. Use tools to read EVERY range in EVERY changed file. Guest programs must return the read pages covering every changed line. Put all explanation inside reason. Your entire final answer must be ONE JSON object with fields approved (boolean) and reason (string). No other text or markdown.",
                        serde_json::json!({"goal":task.goal,"changed":changed,"question":review,"files":grants})
                    )
                } else {
                    format!(
                        "Review this tested candidate independently. Task data: {}\nUse tools to read the changed line range (inclusive) with surrounding context. Guest programs must return the read pages covering every changed line. Check other files only if necessary. Stop once you can decide. Put all explanation inside reason. Your entire final answer must be ONE JSON object with fields approved (boolean) and reason (string). No other text or markdown.",
                        serde_json::json!({"goal":task.goal,"changed":files[0],"lines":ranges[0],"question":review,"files":grants})
                    )
                };
                let expected = child_id(&events)?;
                let reviewer = workflow::with_candidate(
                    &fix,
                    digest,
                    child::investigate(
                        &fix.join("tree"),
                        &dir.join("reviewer"),
                        grants,
                        task.models.inspector(true),
                        &question,
                        expected,
                        |id| writer.pin(expected, id, true),
                    ),
                )
                .await?;
                require(
                    files.iter().zip(&ranges).all(|(path, &(start, end))| {
                        (start..=end).all(|n| {
                            reviewer.ranges.iter().any(|(file, first, last)| {
                                file == path && (*first..=*last).contains(&n)
                            })
                        })
                    }),
                    "reviewer did not return the changed lines",
                )?;
                let verdict: Verdict = serde_json::from_str(&reviewer.answer)?;
                require(text(&verdict.reason, 2048), "missing review reason")?;
                Event::Reviewed { reviewer, verdict }
            }
            _ => return Err(Error::other("unexpected work stage")),
        };
        plan.check()?;
        writer.append(event)?;
        events = decode(
            dir,
            writer.store.incarnation(),
            writer.store.load().map_err(Error::other)?,
        )?
        .events;
    }
    drop(writer);
    show(dir)
}

// Do not repeat a test whose start was recorded without a settled result.
fn verification_decision(review: &Review, proposed: &str) -> Result<Option<Decision>> {
    match review.steps().last() {
        Some(Step::Proposed { .. }) if review.digest == proposed => Ok(Some(Decision::Verify)),
        Some(Step::Baseline { .. } | Step::Applying) => Ok(Some(Decision::Resume)),
        Some(Step::Candidate { .. }) => Ok(None),
        _ => Err(Error::other(
            "verification incomplete or failed, inspect the fix journal",
        )),
    }
}

fn proposal(events: &[Event]) -> Option<(&str, &str)> {
    events.iter().find_map(|event| match event {
        Event::Proposed {
            session, digest, ..
        } => Some((session.as_str(), digest.as_str())),
        _ => None,
    })
}

fn verification(events: &[Event]) -> Result<&str> {
    events
        .iter()
        .find_map(|event| match event {
            Event::Verified { digest } => Some(digest.as_str()),
            _ => None,
        })
        .ok_or_else(|| Error::other("missing verification"))
}

/// Work export requires the independent verdict plus an operator decision
/// over the complete report. A committed decision is safe to replay.
pub fn accept(dir: &Path, expected: &str) -> Result<Work> {
    let (mut writer, work) = Writer::open(dir)?;
    let digest = verification(&work.events)?;
    let fix = dir.join("draft/fix");
    let starting = match work.events.as_slice() {
        [.., Event::Reviewed { verdict, .. }] if verdict.approved && work.digest == expected => {
            true
        }
        [.., Event::Accepting { approval }] if approval == expected => false,
        [.., Event::Accepting { approval }, Event::Accepted { .. }] if approval == expected => {
            return Ok(work);
        }
        _ => return Err(Error::other("stale or unapproved review")),
    };
    let current = work.fix.ok_or_else(|| Error::other("missing fix"))?;
    let accepted = if !starting && matches!(current.steps().last(), Some(Step::Accepted)) {
        current
    } else {
        workflow::decide_with(&fix, digest, Decision::Accept, || {
            work.plan.check()?;
            require(
                matches!(
                    work.plan
                        .admission(&work.authorization, &fix, &work.events)?,
                    Admission::Ready
                ),
                "team approval required",
            )?;
            if starting {
                writer.append(Event::Accepting {
                    approval: expected.to_owned(),
                })?;
            }
            Ok(())
        })?
    };
    writer.append(Event::Accepted {
        digest: accepted.digest,
    })?;
    drop(writer);
    show(dir)
}

/// Discard a reviewed candidate or an untested team proposal, even after
/// a veto or expiry. Only the original work digest can resume cleanup.
pub fn discard(dir: &Path, expected: &str) -> Result<Work> {
    let (mut writer, work) = Writer::open(dir)?;
    let waiting = work
        .plan
        .team
        .as_ref()
        .is_some_and(|claim| claim.await_approval);
    let starting = match work.events.as_slice() {
        [.., Event::Reviewed { .. }] if work.digest == expected => true,
        [.., Event::Proposed { .. } | Event::TeamApproved { .. }]
            if waiting && work.digest == expected =>
        {
            true
        }
        [.., Event::Discarding { approval }] if approval == expected => false,
        [.., Event::Discarding { approval }, Event::Discarded { .. }] if approval == expected => {
            return Ok(work);
        }
        _ => return Err(Error::other("stale or unavailable review")),
    };
    let current = work.fix.ok_or_else(|| Error::other("missing fix"))?;
    let fix = dir.join("draft/fix");
    let target = if waiting
        && !work
            .events
            .iter()
            .any(|e| matches!(e, Event::Verified { .. }))
    {
        proposal(&work.events)
            .ok_or_else(|| Error::other("missing proposal"))?
            .1
    } else {
        verification(&work.events)?
    };
    let cleaned = match (starting, current.steps().last()) {
        (false, Some(Step::Cleaned)) => current,
        (false, Some(Step::Discarded)) => {
            workflow::decide(&fix, &current.digest, Decision::Discard)?
        }
        _ => workflow::decide_with(&fix, target, Decision::Discard, || {
            if starting {
                writer.append(Event::Discarding {
                    approval: expected.to_owned(),
                })?;
            }
            Ok(())
        })?,
    };
    writer.append(Event::Discarded {
        digest: cleaned.digest,
    })?;
    drop(writer);
    show(dir)
}

impl Work {
    pub fn accepted_patch(&self) -> Result<&str> {
        if let (Some(Event::Accepted { digest }), Some(review)) = (self.events.last(), &self.fix)
            && digest == &review.digest
        {
            return review.accepted_patch();
        }
        Err(Error::other("work has not been accepted"))
    }
}
