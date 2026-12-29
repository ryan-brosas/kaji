//! A named, local read-only reviewer. Each session admits one report.
//! The operator selects the catalog or skill and file grants. A scoped
//! client may start one assigned review and recover its receipt.
mod grant;
#[cfg(feature = "fix")]
mod inbox;
#[cfg(feature = "fix")]
pub use grant::watch_inbox;
#[cfg(feature = "fix")]
pub use inbox::{InboxWatch, Message};
mod skill;
pub use grant::{RunGrant, watch, watch_all};
pub use skill::{Preview, Skill, SkillOrigin, skill};

use crate::{
    journal::sqlite::Store,
    program,
    session::{SessionId, Target},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{Error, ErrorKind, Result},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const PROFILE: &str = "kaji/review/1";

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub reviewer: String,
    pub program: PathBuf,
    pub root: PathBuf,
    root_id: (u64, u64),
    pub fingerprint: String,
    pub files: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check: Option<Check>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<SkillOrigin>,
    #[cfg(feature = "fix")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery: Option<inbox::Delivery>,
    #[cfg(feature = "fix")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    watch: Option<InboxWatch>,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Check {
    name: String,
    fingerprint: String,
}

/// A positive prerequisite result. The queued request stays open until
/// the second program reports or the operator cancels it.
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PassedCheck {
    pub request: String,
    pub calls: usize,
    pub bytes_read: usize,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields, tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Ready,
    Queued {
        request: String,
    },
    Cancelled,
    Reported {
        request: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queued_by: Option<String>,
        result: std::result::Result<serde_json::Value, String>,
        calls: usize,
        bytes_read: usize,
    },
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub session: String,
    pub revision: u64,
    pub assignment: Assignment,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed: Option<PassedCheck>,
    pub outcome: Outcome,
}

#[derive(Serialize, Debug)]
pub struct Review {
    pub digest: String,
    pub view: View,
}

fn denied(msg: &'static str) -> Error {
    Error::new(ErrorKind::PermissionDenied, msg)
}

fn decode(id: u128, rows: &[Vec<u8>]) -> Result<Review> {
    let bytes = rows
        .last()
        .ok_or_else(|| denied("missing reviewer assignment"))?;
    let view: View = serde_json::from_slice(bytes)?;
    if view.session != id.to_string() || view.revision != rows.len() as u64 {
        return Err(denied("inconsistent review journal"));
    }
    Ok(Review {
        digest: blake3::hash(bytes).to_hex().to_string(),
        view,
    })
}

pub fn show(dir: &Path) -> Result<Review> {
    let (id, rows) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
    decode(id, &rows)
}

/// Read the local operator's assignment history from one journal snapshot.
/// Each narrowing removes at least one of at most 32 files. At most one
/// queue admission, one successful check and one final outcome follow.
pub fn history(dir: &Path) -> Result<Vec<Review>> {
    let (id, rows) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
    if !(1..=35).contains(&rows.len()) {
        return Err(denied("invalid review history length"));
    }
    (1..=rows.len()).map(|n| decode(id, &rows[..n])).collect()
}

fn commit(mut store: Store, view: View) -> Result<Review> {
    let bytes = serde_json::to_vec(&view)?;
    if bytes.len() > 512 * 1024 {
        return Err(denied("review exceeds storage budget"));
    }
    store
        .append(view.revision - 1, &bytes)
        .map_err(Error::other)?;
    decode(store.incarnation(), &store.load().map_err(Error::other)?)
}

pub fn start(
    dir: &Path,
    root: &Path,
    catalog: &Path,
    name: &str,
    files: Vec<String>,
) -> Result<Review> {
    admit(dir, root, catalog, Selection::Catalog(name, None), files)
}

/// Queue-only local review. Both programs use the same file grants. Only
/// a check returning `Ok(true)` permits the second program to run.
pub fn start_checked(
    dir: &Path,
    root: &Path,
    catalog: &Path,
    check: &str,
    name: &str,
    files: Vec<String>,
) -> Result<Review> {
    if check == name {
        return Err(denied("expected two distinct reviewers"));
    }
    admit(
        dir,
        root,
        catalog,
        Selection::Catalog(name, Some(check)),
        files,
    )
}

/// Prepare a local review with named inputs from one addressed message.
/// This does not reserve the message or execute the program.
#[cfg(feature = "fix")]
pub fn start_message(
    dir: &Path,
    root: &Path,
    catalog: &Path,
    name: &str,
    message: Message,
    files: Vec<String>,
) -> Result<Review> {
    admit(dir, root, catalog, Selection::Inbox(name, message), files)
}

/// Pin a sender and the current board snapshot for one future local review.
/// No message is claimed and no program runs at this point.
#[cfg(feature = "fix")]
pub fn start_inbox(
    dir: &Path,
    root: &Path,
    catalog: &Path,
    name: &str,
    watch: InboxWatch,
    files: Vec<String>,
) -> Result<Review> {
    admit(dir, root, catalog, Selection::Watch(name, watch), files)
}

fn catalog_program(
    catalog: &Path,
    name: &str,
    allow_dots: bool,
) -> Result<(PathBuf, String, String)> {
    // An inbox recipient uses its full board name, including any dots.
    // Appending the suffix keeps even a dot-only name a single file.
    if name.is_empty()
        || name.len() > 64
        || !name.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || (allow_dots && b == b'.')
        })
    {
        return Err(denied("invalid reviewer name"));
    }
    let path = catalog.join(format!("{name}.kaji"));
    let (source, fingerprint) = program::source(&path)?;
    Ok((path, source, fingerprint))
}

/// Select the exact external package inspected by the operator.
pub fn start_skill(
    dir: &Path,
    root: &Path,
    package: &Path,
    digest: &str,
    files: Vec<String>,
) -> Result<Review> {
    admit(dir, root, package, Selection::Skill(digest), files)
}

enum Selection<'a> {
    Catalog(&'a str, Option<&'a str>),
    #[cfg(feature = "fix")]
    Inbox(&'a str, Message),
    #[cfg(feature = "fix")]
    Watch(&'a str, InboxWatch),
    Skill(&'a str),
}

fn admit(
    dir: &Path,
    root: &Path,
    external: &Path,
    selection: Selection<'_>,
    files: Vec<String>,
) -> Result<Review> {
    let root = root.canonicalize()?;
    let catalog = external.canonicalize()?;
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if dir.try_exists()?
        || dir.file_name().is_none()
        || parent.starts_with(&root)
        || catalog.starts_with(&root)
        || (matches!(selection, Selection::Skill(_)) && parent.starts_with(&catalog))
    {
        return Err(denied(
            "use an external catalog and new private state outside the workspace",
        ));
    }
    #[cfg(feature = "fix")]
    let mut delivery = None;
    #[cfg(feature = "fix")]
    let mut watch = None;
    let mut check = None;
    let (reviewer, path, fingerprint, skill) = match selection {
        #[cfg(feature = "fix")]
        Selection::Inbox(name, message) => {
            let (path, source, fingerprint) = catalog_program(&catalog, name, true)?;
            delivery = Some(message.pin(&root, name, &source, None)?);
            (name.into(), path, fingerprint, None)
        }
        #[cfg(feature = "fix")]
        Selection::Watch(name, selector) => {
            let (path, source, fingerprint) = catalog_program(&catalog, name, true)?;
            watch = Some(selector.pin(&root, name, &source)?);
            (name.into(), path, fingerprint, None)
        }
        Selection::Catalog(name, prerequisite) => {
            if let Some(name) = prerequisite {
                let (_, source, fingerprint) = catalog_program(&catalog, name, false)?;
                program::check(&source).map_err(Error::other)?;
                check = Some(Check {
                    name: name.into(),
                    fingerprint,
                });
            }
            let (path, source, fingerprint) = catalog_program(&catalog, name, false)?;
            program::check(&source).map_err(Error::other)?;
            (name.into(), path, fingerprint, None)
        }
        Selection::Skill(digest) => {
            let skill = skill(external)?.skill;
            if skill.origin.directory != catalog || skill.origin.digest != digest {
                return Err(denied("skill changed since inspection"));
            }
            (
                skill.origin.name.clone(),
                catalog.join(skill::PROGRAM),
                skill.fingerprint,
                Some(skill.origin),
            )
        }
    };
    let m = root.metadata()?;
    let assignment = Assignment {
        reviewer,
        program: path,
        root_id: (m.dev(), m.ino()),
        fingerprint,
        check,
        files: program::revisions(&root, files).map_err(Error::other)?,
        root,
        skill,
        #[cfg(feature = "fix")]
        delivery,
        #[cfg(feature = "fix")]
        watch,
    };
    if assignment.skill.is_some() || assignment.check.is_some() {
        assignment.current()?;
    }
    let store = Store::acquire(dir, PROFILE, Some(Target::New)).map_err(Error::other)?;
    let view = View {
        session: store.incarnation().to_string(),
        revision: 1,
        assignment,
        passed: None,
        outcome: Outcome::Ready,
    };
    commit(store, view)
}

pub enum Action {
    Narrow(Vec<String>),
    Check,
    Run,
    Cancel,
}

impl Assignment {
    pub fn requires_queue(&self) -> bool {
        self.check.is_some()
    }

    /// Inbox grants are local and cannot be presented over SSH or MCP.
    pub fn is_inbox_review(&self) -> bool {
        #[cfg(feature = "fix")]
        {
            self.delivery.is_some() || self.watch.is_some()
        }
        #[cfg(not(feature = "fix"))]
        {
            false
        }
    }

    fn check_files(&self) -> Result<()> {
        let files = self.files.iter().map(|(path, _)| path.clone()).collect();
        if program::revisions(&self.root, files).map_err(Error::other)? != self.files {
            return Err(denied("review inputs changed"));
        }
        Ok(())
    }

    fn execute(&self, _session: &str, source: &str) -> Result<program::Report> {
        #[cfg(feature = "fix")]
        if let Some(delivery) = &self.delivery {
            return delivery.run(_session, self, source);
        }
        program::run_pinned(&self.root, &self.files, source).map_err(Error::other)
    }

    fn current(&self) -> Result<(String, Option<String>)> {
        let (text, fingerprint) = match &self.skill {
            Some(pin) => {
                let skill = Skill::load(&pin.directory)?;
                if &skill.origin != pin
                    || pin.name != self.reviewer
                    || self.program != pin.directory.join(skill::PROGRAM)
                {
                    return Err(denied("assigned skill changed"));
                }
                (skill.program, skill.fingerprint)
            }
            None => program::source(&self.program)?,
        };
        let m = self.root.metadata()?;
        if (m.dev(), m.ino()) != self.root_id || fingerprint != self.fingerprint {
            return Err(denied("reviewer or workspace replaced"));
        }
        let prerequisite = if let Some(check) = &self.check {
            let catalog = self
                .program
                .parent()
                .ok_or_else(|| denied("missing catalog"))?;
            let (_, source, fingerprint) = catalog_program(catalog, &check.name, false)?;
            if fingerprint != check.fingerprint {
                return Err(denied("review check changed"));
            }
            Some(source)
        } else {
            None
        };
        Ok((text, prerequisite))
    }
}

pub fn decide(dir: &Path, digest: &str, action: Action) -> Result<Review> {
    let (id, _) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
    let store = writer(dir, id).map_err(Error::other)?;
    decide_locked(store, digest, action)
}

fn writer(dir: &Path, id: u128) -> std::result::Result<Store, crate::session::Error> {
    Store::acquire(dir, PROFILE, Some(Target::Existing(SessionId(id))))
}

fn decide_locked(store: Store, digest: &str, action: Action) -> Result<Review> {
    let rows = store.load().map_err(Error::other)?;
    let review = decode(store.incarnation(), &rows)?;
    let passed = review.view.passed.as_ref();
    let checked = review.view.assignment.requires_queue();
    // A lost reply can identify only the operation that consumed that digest.
    // In particular, a repeated check cannot start the named reviewer.
    if matches!(action, Action::Check)
        && !matches!(review.view.outcome, Outcome::Cancelled)
        && passed.is_some_and(|p| p.request == digest)
    {
        return Ok(review);
    }
    if let Outcome::Reported { request, .. } = &review.view.outcome
        && request == digest
        && if checked && passed.is_none() {
            matches!(action, Action::Check)
        } else {
            matches!(action, Action::Run)
        }
    {
        return Ok(review);
    }
    // Cancelled rows have no request field. Only the immediately preceding
    // pending row for the same assignment can identify a lost cancellation.
    if matches!(action, Action::Cancel)
        && matches!(review.view.outcome, Outcome::Cancelled)
        && let Some((_, previous)) = rows.split_last()
    {
        let pending = decode(store.incarnation(), previous)?;
        if pending.digest == digest
            && matches!(
                pending.view.outcome,
                Outcome::Ready | Outcome::Queued { .. }
            )
            && serde_json::to_vec(&pending.view.assignment)?
                == serde_json::to_vec(&review.view.assignment)?
        {
            return Ok(review);
        }
    }
    if review.digest != digest {
        return Err(denied("stale or final review"));
    }
    // Queue admission fixes the file set. Execution and cancellation
    // require a separate operator decision on the queued row.
    let queued_by = match &review.view.outcome {
        Outcome::Ready => None,
        Outcome::Queued { request } if !matches!(action, Action::Narrow(_)) => {
            Some(request.clone())
        }
        _ => return Err(denied("stale or final review")),
    };
    let mut view = review.view;
    let a = &mut view.assignment;
    match action {
        Action::Cancel => view.outcome = Outcome::Cancelled,
        Action::Narrow(files) => {
            program::validate_files(&files).map_err(Error::other)?;
            if files.len() >= a.files.len()
                || !files
                    .iter()
                    .all(|f| a.files.iter().any(|(name, _)| f == name))
            {
                return Err(denied("steering may only narrow the file set"));
            }
            a.files.retain(|(path, _)| files.contains(path));
        }
        Action::Check => {
            if queued_by.is_none() || view.passed.is_some() {
                return Err(denied("expected a queued prerequisite"));
            }
            let (_, check) = a.current()?;
            let source = check.ok_or_else(|| denied("no prerequisite assigned"))?;
            let report = program::run_pinned(&a.root, &a.files, &source).map_err(Error::other)?;
            a.current()?;
            if report.result == Ok(serde_json::Value::Bool(true)) {
                view.passed = Some(PassedCheck {
                    request: digest.into(),
                    calls: report.calls,
                    bytes_read: report.bytes_read,
                });
            } else {
                view.outcome = Outcome::Reported {
                    request: digest.into(),
                    queued_by,
                    result: Err(report
                        .result
                        .err()
                        .unwrap_or_else(|| "review check did not return true".into())),
                    calls: report.calls,
                    bytes_read: report.bytes_read,
                };
            }
        }
        Action::Run => {
            if checked && (queued_by.is_none() || view.passed.is_none()) {
                return Err(denied("review requires a passed check"));
            }
            let (text, _) = a.current()?;
            #[cfg(feature = "fix")]
            if let Some(watch) = &a.watch {
                let message = watch
                    .first(&a.reviewer)?
                    .ok_or_else(|| denied("no matching inbox message"))?;
                a.delivery = Some(message.pin(&a.root, &a.reviewer, &text, Some(&view.session))?);
            }
            let report = a.execute(&view.session, &text)?;
            a.current()?;
            view.outcome = Outcome::Reported {
                request: digest.into(),
                queued_by,
                result: report.result,
                calls: report.calls + view.passed.as_ref().map_or(0, |p| p.calls),
                bytes_read: report.bytes_read + view.passed.as_ref().map_or(0, |p| p.bytes_read),
            };
        }
    }
    view.revision += 1;
    commit(store, view)
}

#[cfg(all(test, feature = "fix"))]
#[test]
fn cancelling_an_admitted_inbox_review_preserves_its_reservation() -> Result<()> {
    use crate::fix::team;
    use serde_json::{from_value, json};
    use std::fs;

    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let repo = root.join("repo");
    let board = root.join("board");
    let dir = root.join("review");
    fs::create_dir(&repo)?;
    fs::write(repo.join("file"), "input")?;
    fs::write(
        root.join("lint.kaji"),
        r#"{Ok((kaji.payload("sender"),kaji.payload("message")))}"#,
    )?;
    let id = team::create(
        &board,
        from_value(json!({
            "id":"init","lead":"lead","peers":["lint"],"attempts":1,
            "tasks":[{"id":"task","requires":[]}]
        }))?,
    )?
    .board;
    team::send(
        &board,
        from_value(json!({
            "id":"question","actor":"lead","board":id,"expected":1,
            "action":{"type":"message","to":"lint","text":"private"}
        }))?,
    )?;
    let message = Message {
        dir: board.clone(),
        board: id,
        revision: 2,
    };
    let ready = start_message(&dir, &repo, root, "lint", message, vec!["file".into()])?;
    // Lose the local result after board admission, before committing a report.
    let assignment = &ready.view.assignment;
    assignment.execute(&ready.view.session, &assignment.current()?.0)?;
    let admitted = team::show(&board)?.log;
    assert!(matches!(&admitted.last().unwrap().request.action,
        team::Action::AdmitReview { message: 2, session } if session == &ready.view.session));
    let cancelled = decide(&dir, &ready.digest, Action::Cancel)?;
    assert_eq!(
        decide(&dir, &ready.digest, Action::Cancel)?.digest,
        cancelled.digest
    );
    assert!(decide(&dir, &ready.digest, Action::Run).is_err());
    assert_eq!(history(&dir)?.len(), 2);
    assert_eq!(team::show(&board)?.log, admitted);
    Ok(())
}
