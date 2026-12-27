//! A local coding task owns its plan, approval and child identities. The
//! inspection, draft and fix journals remain authoritative for their effects.
mod child;
mod models;
#[cfg(test)]
mod tests;
use super::{Decision, Review, Step, author, git, workflow};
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

/// Host-selected scope. Only a member of both lists may be edited.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub goal: String,
    pub files: Vec<String>,
    pub editable: Vec<String>,
    pub argv: Vec<String>,
    pub models: Models,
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
    #[serde(default, skip_serializing_if = "author::EditMode::is_single")]
    edit_mode: author::EditMode,
    task: Task,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    file: String,
    change: String,
    review: String,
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

impl Plan {
    fn check(&self) -> Result<()> {
        workflow::check_window(self.expires)?;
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
    require(
        task.editable.iter().all(|file| task.files.contains(file)),
        "edit outside file grants",
    )?;
    workflow::validate_command(&task.argv)?;
    let binding = task.models.binding()?;
    let meta = source.metadata()?;
    let base = git::snapshot(&source)?;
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
    let fix = if let Some(Event::Proposed { session, .. }) = events
        .iter()
        .find(|event| matches!(event, Event::Proposed { .. }))
    {
        let review = Review::show(&dir.join("draft/fix"))?;
        require(&review.session == session, "different fix session")?;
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

/// Investigate, propose one exact edit, test it, then ask a separate model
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
        let event = match events.last() {
            None | Some(Event::Investigating { .. }) => {
                let question = format!(
                    "Investigate by reading the relevant granted source with tools. Select one editable file you read. Delegate a specific question to an independent reviewer. Task data: {}\nOnce you locate the defect, stop reading. Your entire final answer must be ONE JSON object with string fields file (exact path), change (specific fix), review (question for reviewer). No commentary or markdown.",
                    serde_json::json!({"goal":task.goal,"files":task.files,"editable":task.editable})
                );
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
                let assignment: Assignment = serde_json::from_str(&lead.answer)?;
                require(
                    task.editable.contains(&assignment.file)
                        && lead.paths.contains(&assignment.file)
                        && text(&assignment.change, 1024)
                        && text(&assignment.review, 768),
                    "unsupported or uninspected assignment",
                )?;
                Event::Assigned { lead, assignment }
            }
            Some(Event::Assigned { assignment, .. }) => {
                let instruction = format!("{}\nRequested change: {}", task.goal, assignment.change);
                let (provider, _) = task.models.author();
                let prepared = if draft.try_exists()? {
                    author::recover_plan(
                        &plan.source,
                        &draft,
                        &assignment.file,
                        &instruction,
                        &task.argv,
                        provider,
                        plan.edit_mode,
                    )?
                } else {
                    author::draft_with_mode(
                        &plan.source,
                        &draft,
                        &assignment.file,
                        &instruction,
                        task.argv.clone(),
                        provider,
                        plan.edit_mode,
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
                Event::Proposed {
                    session: proposal.session,
                    digest: proposal.digest,
                    usage: result.usage(),
                    lines: result.changed_lines()?,
                }
            }
            Some(Event::Proposed {
                session, digest, ..
            }) => {
                let review = Review::show(&fix)?;
                require(&review.session == session, "different fix session")?;
                let tested = match review.steps().last() {
                    Some(Step::Proposed { .. }) => {
                        workflow::decide(&fix, digest, Decision::Verify)?
                    }
                    Some(Step::Baseline { .. } | Step::Applying) => {
                        workflow::decide(&fix, &review.digest, Decision::Resume)?
                    }
                    Some(Step::Candidate { .. }) => review,
                    _ => {
                        return Err(Error::other(
                            "verification incomplete or failed, inspect the fix journal",
                        ));
                    }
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
                let lines = events
                    .iter()
                    .find_map(|e| match e {
                        Event::Proposed { lines, .. } => Some(*lines),
                        _ => None,
                    })
                    .ok_or_else(|| Error::other("missing changed lines"))?;
                let digest = verification(&events)?;
                let question = format!(
                    "Review this tested candidate independently. Task data: {}\nUse tools to read the changed line range (inclusive) with surrounding context. Guest programs must return the read pages covering every changed line. Check other files only if necessary. Stop once you can decide. Put all explanation inside reason. Your entire final answer must be ONE JSON object with fields approved (boolean) and reason (string). No other text or markdown.",
                    serde_json::json!({"goal":task.goal,"changed":assignment.file,"lines":lines,"question":assignment.review,"files":task.files})
                );
                let expected = child_id(&events)?;
                let reviewer = workflow::with_candidate(
                    &fix,
                    digest,
                    child::investigate(
                        &fix.join("tree"),
                        &dir.join("reviewer"),
                        task.files.clone(),
                        task.models.inspector(true),
                        &question,
                        expected,
                        |id| writer.pin(expected, id, true),
                    ),
                )
                .await?;
                require(
                    (lines.0..=lines.1).all(|n| {
                        reviewer.ranges.iter().any(|(file, first, last)| {
                            file == &assignment.file && (*first..=*last).contains(&n)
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

/// Discard a reviewed candidate even after a veto or an expired run grant.
/// Only the original reviewed digest can resume interrupted cleanup.
pub fn discard(dir: &Path, expected: &str) -> Result<Work> {
    let (mut writer, work) = Writer::open(dir)?;
    let verified = verification(&work.events)?;
    let starting = match work.events.as_slice() {
        [.., Event::Reviewed { .. }] if work.digest == expected => true,
        [.., Event::Discarding { approval }] if approval == expected => false,
        [.., Event::Discarding { approval }, Event::Discarded { .. }] if approval == expected => {
            return Ok(work);
        }
        _ => return Err(Error::other("stale or unavailable review")),
    };
    let current = work.fix.ok_or_else(|| Error::other("missing fix"))?;
    let fix = dir.join("draft/fix");
    let cleaned = match (starting, current.steps().last()) {
        (false, Some(Step::Cleaned)) => current,
        (false, Some(Step::Discarded)) => {
            workflow::decide(&fix, &current.digest, Decision::Discard)?
        }
        _ => workflow::decide_with(&fix, verified, Decision::Discard, || {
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
