//! A reviewed local fix has one durable writer. The original workspace is
//! an input only. Each step that can have an effect starts with a commit.
use super::{git, runner};
use crate::{
    journal::sqlite::Store,
    session::{SessionId, Target},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::{self, Error, ErrorKind, Result},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const PROFILE: &str = "kaji/fix/1";
const TIMEOUT: u64 = 30;
pub const MAX_PATCH: usize = 256 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    /// Digest of the exact, operator-approved edit request, when model-authored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
    /// Model-created paths that must remain absent through acceptance.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub required_absent: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Parent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration: Option<Integration>,
    pub source: PathBuf,
    device: u64,
    inode: u64,
    pub base: git::Snapshot,
    pub patch: String,
    pub argv: Vec<String>,
    pub timeout_seconds: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "step", deny_unknown_fields)]
pub enum Step {
    Preparing {
        proposal: Box<Proposal>,
    },
    Proposed {
        tree: String,
        expires: u64,
        device: u64,
        inode: u64,
    },
    TestingBase,
    Baseline {
        report: runner::Report,
    },
    Applying,
    TestingCandidate,
    Candidate {
        report: runner::Report,
    },
    Failed {
        reason: String,
    },
    Stopped,
    Accepted,
    Discarded,
    Cleaned,
}

#[derive(Debug, Serialize)]
pub struct Review {
    pub session: String,
    pub revision: u64,
    /// Binds a decision to the exact proposal and all observed evidence.
    pub digest: String,
    steps: Vec<Step>,
}

/// An independent local branch at the committed base with the accepted
/// tree in its index. No new commit or remote publication is implied.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct Checkout {
    pub digest: String,
    pub branch: String,
    pub base: String,
    pub tree: String,
}

fn denied(message: &'static str) -> Error {
    Error::new(ErrorKind::PermissionDenied, message)
}

pub(super) fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Error::other)?
        .as_secs())
}

pub(super) fn check_window(expires: u64) -> Result<()> {
    if now()? >= expires {
        return Err(denied("approval window expired"));
    }
    Ok(())
}

fn decode(id: u128, rows: Vec<Vec<u8>>) -> Result<Review> {
    let mut hash = blake3::Hasher::new_derive_key("kaji/fix/1 decision");
    hash.update(&id.to_be_bytes());
    let mut steps = Vec::new();
    for row in rows {
        hash.update(&(row.len() as u64).to_be_bytes());
        hash.update(&row);
        steps.push(serde_json::from_slice(&row)?);
    }
    if !matches!(steps.first(), Some(Step::Preparing { .. })) {
        return Err(denied("incomplete fix session"));
    }
    Ok(Review {
        session: id.to_string(),
        revision: steps.len() as u64,
        digest: hash.finalize().to_hex().to_string(),
        steps,
    })
}

impl Review {
    fn checkout_receipt(&self, expected: &str) -> Result<Checkout> {
        if self.digest != expected {
            return Err(denied("stale fix decision"));
        }
        self.accepted_patch()?;
        Ok(Checkout {
            digest: self.digest.clone(),
            branch: format!("kaji-review-{}", self.digest),
            base: self.proposal().base.head.clone(),
            tree: self.candidate()?.0.to_owned(),
        })
    }

    pub fn show(dir: &Path) -> Result<Self> {
        let (id, rows) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
        decode(id, rows)
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub fn proposal(&self) -> &Proposal {
        let Step::Preparing { proposal } = &self.steps[0] else {
            unreachable!("validated fix journal")
        };
        proposal
    }

    /// Export only the exact patch that was accepted. This never writes
    /// to the caller's checkout or publishes a Git ref.
    pub fn accepted_patch(&self) -> Result<&str> {
        if !matches!(self.steps.last(), Some(Step::Accepted)) {
            return Err(denied("proposal has not been accepted"));
        }
        Ok(&self.proposal().patch)
    }

    fn stop_path(&self, dir: &Path) -> Result<PathBuf> {
        let id = self.session.parse::<u128>().map_err(Error::other)?;
        Ok(dir.join(format!("stop-{id}")))
    }

    /// Request a stop without taking the verifier's writer lock. A request
    /// becomes a confirmed stop only when the writer commits Step::Stopped.
    pub fn request_stop(&self, dir: &Path) -> Result<()> {
        if matches!(
            self.steps.last(),
            Some(
                Step::Proposed { .. }
                    | Step::TestingBase
                    | Step::Baseline { .. }
                    | Step::Applying
                    | Step::TestingCandidate
            )
        ) {
            match fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(self.stop_path(dir)?)
            {
                Ok(file) => file.sync_all()?,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e),
            }
            fs::File::open(dir)?.sync_all()?;
        }
        Ok(())
    }

    /// A worker that lost its lease can leave a request unconfirmed.
    pub fn stop_requested(&self, dir: &Path) -> Result<bool> {
        match self.stop_path(dir)?.symlink_metadata() {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn verify_workspace(&self, dir: &Path) -> Result<()> {
        let Some(Step::Proposed { device, inode, .. }) = self.steps.get(1) else {
            return Err(denied("unconfirmed workspace, preserve for inspection"));
        };
        let m = dir.join("tree").symlink_metadata()?;
        if !m.is_dir() || (m.dev(), m.ino()) != (*device, *inode) {
            return Err(denied("workspace replaced, preserve for inspection"));
        }
        Ok(())
    }

    pub(super) fn check_pending(&self, dir: &Path) -> Result<()> {
        if !matches!(
            self.steps.as_slice(),
            [Step::Preparing { .. }, Step::Proposed { .. }]
        ) {
            return Err(denied("expected a pending fix proposal"));
        }
        self.check_base(dir)
    }

    fn check_base(&self, dir: &Path) -> Result<()> {
        let (_, expires) = self.candidate()?;
        check_window(expires)?;
        self.verify_workspace(dir)?;
        let proposal = self.proposal();
        proposal.verify_source()?;
        git::verify_base(dir, &proposal.base.head)?;
        check_window(expires)
    }

    pub(super) fn check_candidate(&self, dir: &Path) -> Result<&str> {
        if !matches!(self.steps.last(), Some(Step::Candidate { report })
            if report.success && !report.timed_out && !report.truncated && report.code == Some(0))
        {
            return Err(denied("expected a verified candidate awaiting acceptance"));
        }
        self.verify_workspace(dir)?;
        let (tree, expires) = self.candidate()?;
        let proposal = self.proposal();
        proposal.verify_source()?;
        git::verify_candidate(dir, &proposal.base.head, tree)?;
        check_window(expires)?;
        Ok(tree)
    }

    fn candidate(&self) -> Result<(&str, u64)> {
        match self.steps.get(1) {
            Some(Step::Proposed { tree, expires, .. }) => Ok((tree, *expires)),
            _ => Err(denied("proposal is incomplete")),
        }
    }
}

impl Proposal {
    fn regression(&self) -> Option<&Regression> {
        self.integration.as_ref()?.regression.as_ref()
    }

    fn verify_source(&self) -> Result<()> {
        let m = fs::symlink_metadata(&self.source)?;
        if m.dev() != self.device
            || m.ino() != self.inode
            || git::snapshot(&self.source)? != self.base
        {
            return Err(denied("source changed since preview"));
        }
        for name in &self.required_absent {
            git::require_absent(&self.source, name)?;
        }
        Ok(())
    }
}

struct Writer<'a> {
    dir: &'a Path,
    store: Store,
    revision: u64,
}

impl<'a> Writer<'a> {
    fn open(dir: &'a Path, expected: &str) -> Result<(Self, Review)> {
        let (id, _) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
        let store = Store::acquire(dir, PROFILE, Some(Target::Existing(SessionId(id))))
            .map_err(Error::other)?;
        let review = decode(id, store.load().map_err(Error::other)?)?;
        if review.digest != expected {
            return Err(denied("stale decision, inspect the current fix session"));
        }
        Ok((
            Self {
                dir,
                store,
                revision: review.revision,
            },
            review,
        ))
    }

    fn append(&mut self, event: Step) -> Result<()> {
        self.store
            .append(self.revision, &serde_json::to_vec(&event)?)
            .map_err(Error::other)?;
        self.revision += 1;
        Ok(())
    }

    fn finish(self) -> Result<Review> {
        decode(
            self.store.incarnation(),
            self.store.load().map_err(Error::other)?,
        )
    }

    fn test(
        &self,
        proposal: &Proposal,
        expected: &str,
        expires: u64,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<runner::Report>> {
        let root = self.dir.join("tree");
        runner::run(
            &root,
            &proposal.argv,
            Duration::from_secs(proposal.timeout_seconds),
            |copy| {
                git::verify_copy(&root, copy, expected)?;
                if expected == proposal.base.head
                    && let Some(test) = proposal.regression()
                {
                    git::stage_regression(&root, copy, test.patch.as_bytes(), &test.tree)?;
                }
                check_window(expires)
            },
            stop,
        )
    }

    fn verify(&mut self, review: &Review, stop: &dyn Fn() -> bool) -> Result<()> {
        let before = self.revision;
        if let Err(e) = self.run_tests(review, stop) {
            if self.revision > before {
                self.append(Step::Failed {
                    reason: if e.kind() == ErrorKind::Unsupported {
                        "sandbox unavailable".into()
                    } else {
                        e.to_string()
                    },
                })?;
            }
            return Err(e);
        }
        Ok(())
    }

    fn run_tests(&mut self, review: &Review, stop: &dyn Fn() -> bool) -> Result<()> {
        let p = review.proposal();
        let (tree, expires) = review.candidate()?;
        let reproduced = |report: &runner::Report| {
            !report.success
                && !report.timed_out
                && !report.truncated
                && matches!(report.code, Some(1..=124))
                && p.regression().is_none_or(|test| {
                    report
                        .stdout
                        .lines()
                        .chain(report.stderr.lines())
                        .any(|line| line == test.expected_failure)
                })
        };
        let failed = match review.steps() {
            [
                Step::Preparing { .. },
                Step::Proposed { .. },
                Step::TestingBase,
                Step::Baseline { report },
            ] => reproduced(report),
            _ => {
                review.check_pending(self.dir)?;
                if stop() {
                    return self.append(Step::Stopped);
                }
                self.append(Step::TestingBase)?;
                let Some(report) = self.test(p, &p.base.head, expires, stop)? else {
                    return self.append(Step::Stopped);
                };
                let failed = reproduced(&report);
                self.append(Step::Baseline { report })?;
                failed
            }
        };
        if !failed {
            if p.regression().is_some() {
                return Err(denied("regression did not reproduce the expected failure"));
            }
            return Err(denied("the original test did not reproduce a failure"));
        }
        review.check_base(self.dir)?;
        if stop() {
            return self.append(Step::Stopped);
        }
        self.append(Step::Applying)?;
        self.apply(p, tree, expires, stop)
    }

    fn apply(
        &mut self,
        p: &Proposal,
        tree: &str,
        expires: u64,
        stop: &dyn Fn() -> bool,
    ) -> Result<()> {
        if stop() {
            return self.append(Step::Stopped);
        }
        git::apply(self.dir, &p.base.head, p.patch.as_bytes(), tree)?;
        p.verify_source()?;
        git::verify_candidate(self.dir, &p.base.head, tree)?;
        self.append(Step::TestingCandidate)?;
        let Some(report) = self.test(p, tree, expires, stop)? else {
            return self.append(Step::Stopped);
        };
        git::verify_candidate(self.dir, &p.base.head, tree)?;
        p.verify_source()?;
        if stop() {
            return self.append(Step::Stopped);
        }
        let passed = report.success && !report.timed_out && report.code == Some(0);
        self.append(Step::Candidate { report })?;
        if !passed {
            return Err(denied("candidate test failed, inspect the recorded output"));
        }
        Ok(())
    }

    fn discard(&mut self, review: &Review) -> Result<()> {
        match review.steps.last() {
            Some(Step::Accepted | Step::Cleaned) => return Err(denied("decision already final")),
            Some(Step::Discarded) => (),
            _ => self.append(Step::Discarded)?,
        }
        for entry in fs::read_dir(self.dir)? {
            if entry?
                .file_name()
                .as_encoded_bytes()
                .starts_with(b"test-copy-")
            {
                return Err(denied(
                    "interrupted test copy in session, inspect before cleanup",
                ));
            }
        }
        let tree = self.dir.join("tree");
        match fs::symlink_metadata(&tree) {
            Ok(m) if m.is_dir() => {
                review.verify_workspace(self.dir)?;
                let base = &review.proposal().base.head;
                let (candidate, _) = review.candidate()?;
                git::verify_base(self.dir, base)
                    .or_else(|_| git::verify_candidate(self.dir, base, candidate))
                    .map_err(|_| denied("workspace changed, preserve for inspection"))?;
                review.verify_workspace(self.dir)?;
                fs::remove_dir_all(tree)?;
            }
            Ok(_) => return Err(denied("unexpected workspace type")),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        self.append(Step::Cleaned)
    }
}

/// Create a fresh private workspace from committed content. The preview
/// includes excluded files, the patch and the exact command for both runs.
pub fn propose(source: &Path, dir: &Path, patch: String, argv: Vec<String>) -> Result<Review> {
    if patch.is_empty() || patch.len() > MAX_PATCH || patch.contains('\0') {
        return Err(Error::new(ErrorKind::InvalidInput, "invalid patch"));
    }
    prepare(source, dir, argv, Origin::Patch, |root| {
        Ok((git::snapshot(root)?, patch))
    })
}

/// Preview one literal substitution in a clean tracked file. The decision
/// binds the generated patch, so verification never reads the snippets again.
pub fn replace(
    source: &Path,
    dir: &Path,
    name: &str,
    before: &Path,
    after: &Path,
    argv: Vec<String>,
) -> Result<Review> {
    prepare(source, dir, argv, Origin::Patch, |root| {
        git::replacement(root, name, before, after)
    })
}

pub(super) fn validate_command(argv: &[String]) -> Result<()> {
    if argv.is_empty()
        || argv.len() > 64
        || !Path::new(&argv[0]).is_absolute()
        || argv.iter().any(|s| s.len() > 4096 || s.contains('\0'))
        || argv.iter().map(String::len).sum::<usize>() > 16_384
    {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "invalid test argument list",
        ));
    }
    Ok(())
}

/// Ordered parent receipts and the strategy used to build a fresh proposal.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Integration {
    pub parents: [Parent; 2],
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regression: Option<Regression>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Regression {
    pub patch: String,
    pub tree: String,
    pub expected_failure: String,
}

pub(super) enum Origin {
    Patch,
    #[cfg(feature = "deepseek")]
    Draft {
        digest: String,
        create: Option<String>,
    },
    Fork(Parent),
    Integration(Integration, BTreeSet<String>),
}

pub(super) fn prepare(
    source: &Path,
    dir: &Path,
    argv: Vec<String>,
    origin: Origin,
    inputs: impl FnOnce(&Path) -> Result<(git::Snapshot, String)>,
) -> Result<Review> {
    validate_command(&argv)?;
    let source = source.canonicalize()?;
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if parent.starts_with(&source) || dir.file_name().is_none() || dir.try_exists()? {
        return Err(denied(
            "choose a fresh state directory outside the repository",
        ));
    }
    let m = source.metadata()?;
    let (base, patch) = inputs(&source)?;
    let (parent, draft, required_absent, integration) = match origin {
        Origin::Patch => (None, None, BTreeSet::new(), None),
        #[cfg(feature = "deepseek")]
        Origin::Draft { digest, create } => {
            (None, Some(digest), create.into_iter().collect(), None)
        }
        Origin::Fork(parent) => (Some(parent), None, BTreeSet::new(), None),
        Origin::Integration(inputs, paths) => (None, None, paths, Some(inputs)),
    };
    let p = Proposal {
        parent,
        integration,
        draft,
        required_absent,
        source,
        device: m.dev(),
        inode: m.ino(),
        base,
        patch,
        argv,
        timeout_seconds: TIMEOUT,
    };
    let store = Store::acquire(dir, PROFILE, Some(Target::New)).map_err(Error::other)?;
    let mut w = Writer {
        dir,
        store,
        revision: 0,
    };
    w.append(Step::Preparing {
        proposal: Box::new(p.clone()),
    })?;
    git::create(&p.source, &p.base.head, dir)?;
    let tree = git::preview(dir, &p.base.head, p.patch.as_bytes())?;
    git::verify_base(dir, &p.base.head)?;
    p.verify_source()?;
    let workspace = dir.join("tree").symlink_metadata()?;
    w.append(Step::Proposed {
        tree,
        device: workspace.dev(),
        inode: workspace.ino(),
        expires: now()? + 900,
    })?;
    w.finish()
}

#[derive(Clone, Copy, Debug)]
pub enum Decision {
    Verify,
    Resume,
    Accept,
    Discard,
}

// Hold the same writer lock as decisions. An observation never appends a
// decision, and a changed source or expired window invalidates the output.
pub(super) fn inspect_candidate<T>(
    dir: &Path,
    expected: &str,
    inspect: impl FnOnce(&Review, &str) -> Result<T>,
) -> Result<T> {
    let (_writer, review) = Writer::open(dir, expected)?;
    let result = inspect(&review, review.check_candidate(dir)?)?;
    review.check_candidate(dir)?;
    Ok(result)
}

#[cfg(all(feature = "deepseek", feature = "guest"))]
pub(super) async fn with_candidate<T>(
    dir: &Path,
    expected: &str,
    inspect: impl Future<Output = Result<T>>,
) -> Result<T> {
    let (_writer, review) = Writer::open(dir, expected)?;
    review.check_candidate(dir)?;
    let result = inspect.await?;
    review.check_candidate(dir)?;
    Ok(result)
}

// Only called on our newly generated checkout after the bounded tree
// and administration walks have rejected links and special files.
fn sync_checkout(root: &Path) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_checkout(&entry.path())?;
        } else {
            fs::File::open(entry.path())?.sync_all()?;
        }
    }
    fs::File::open(root)?.sync_all()
}

fn inside_repository(parent: &Path) -> bool {
    parent.ancestors().any(|dir| {
        let present = |name: &str| {
            !dir.join(name)
                .symlink_metadata()
                .is_err_and(|e| e.kind() == ErrorKind::NotFound)
        };
        // Bare repositories and separate Git directories have no .git child.
        dir.ends_with(".git")
            || present(".git")
            || (present("HEAD")
                && (present("commondir") || (present("objects") && present("refs"))))
    })
}

/// Publish a new review checkout under a private, canonical parent.
/// The original repository is read only. On an uncertain reply inspect
/// the destination with `verify_checkout` before deciding what to keep.
pub fn checkout(dir: &Path, expected: &str, destination: &Path) -> Result<Checkout> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use std::os::unix::fs::PermissionsExt;

    let review = Review::show(dir)?;
    let receipt = review.checkout_receipt(expected)?;
    let proposal = review.proposal();
    let parent = destination
        .parent()
        .ok_or_else(|| denied("missing checkout parent"))?;
    let name = destination
        .file_name()
        .ok_or_else(|| denied("missing checkout name"))?;
    let pin = super::team::peer::private(parent, true)?;
    if name.eq_ignore_ascii_case(".git")
        || parent.starts_with(&proposal.source)
        || parent.starts_with(dir.canonicalize()?)
        || parent.join(name).as_os_str() != destination.as_os_str()
        || inside_repository(parent)
    {
        return Err(denied(
            "use a new checkout outside repositories and fix state",
        ));
    }
    review.verify_workspace(dir)?;
    proposal.verify_source()?;
    git::verify_candidate(dir, &receipt.base, &receipt.tree)?;
    let stage = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    git::stage_checkout(
        &proposal.source,
        stage.path(),
        proposal.patch.as_bytes(),
        &receipt,
    )?;
    let tree = stage.path().join("tree");
    sync_checkout(&tree)?;
    proposal.verify_source()?;
    let current = super::team::peer::private(parent, true)?.metadata()?;
    let original = pin.metadata()?;
    if (current.dev(), current.ino()) != (original.dev(), original.ino())
        || inside_repository(parent)
    {
        return Err(denied("checkout parent changed"));
    }
    renameat_with(CWD, &tree, &pin, name, RenameFlags::NOREPLACE)?;
    fs::File::from(rustix::fs::openat(
        &pin,
        ".",
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::DIRECTORY,
        rustix::fs::Mode::empty(),
    )?)
    .sync_all()?;
    verify_checkout(dir, expected, destination)
}

/// Check the exact branch, staged tree and raw files after a lost reply.
/// Never repair, adopt, discard or overwrite an existing destination.
pub fn verify_checkout(dir: &Path, expected: &str, destination: &Path) -> Result<Checkout> {
    let receipt = Review::show(dir)?.checkout_receipt(expected)?;
    let root = super::team::peer::private(destination, true)?.metadata()?;
    git::verify_checkout(destination, &receipt)?;
    let current = super::team::peer::private(destination, true)?.metadata()?;
    if (current.dev(), current.ino()) != (root.dev(), root.ino()) {
        return Err(denied("checkout replaced"));
    }
    Ok(receipt)
}

pub fn decide(dir: &Path, expected: &str, decision: Decision) -> Result<Review> {
    decide_with(dir, expected, decision, || Ok(()))
}

// Record a coordinating session's intent only while holding the candidate
// writer at the expected digest. A stale or discarded child has no effect.
pub(super) fn decide_with(
    dir: &Path,
    expected: &str,
    decision: Decision,
    before_decision: impl FnOnce() -> Result<()>,
) -> Result<Review> {
    let (mut w, review) = Writer::open(dir, expected)?;
    let last = review.steps.last();
    let p = review.proposal();
    let stop = || review.stop_requested(dir).unwrap_or(true);
    match (decision, last) {
        (Decision::Verify, Some(Step::Proposed { .. }))
        | (Decision::Resume, Some(Step::Baseline { .. })) => {
            w.verify(&review, &stop)?;
        }
        (Decision::Resume, Some(Step::Applying)) => {
            review.verify_workspace(dir)?;
            let (tree, expires) = review.candidate()?;
            p.verify_source()?;
            check_window(expires)?;
            w.apply(p, tree, expires, &stop)?;
        }
        (Decision::Accept, _) => {
            review.check_candidate(dir)?;
            before_decision()?;
            w.append(Step::Accepted)?;
        }
        (Decision::Discard, _) => {
            before_decision()?;
            w.discard(&review)?;
        }
        _ => {
            return Err(denied(
                "decision unavailable, inspect the session before taking further action",
            ));
        }
    }
    w.finish()
}

/// Receipt for the revision that a new alternative was based on. No
/// directory is stored or opened implicitly when inspecting a branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parent {
    pub session: String,
    pub revision: u64,
    pub digest: String,
}

/// Try a different patch on the same committed base. No decisions, test
/// results or filesystem changes carry from one proposal to another.
pub fn fork(dir: &Path, expected: &str, child: &Path, patch: String) -> Result<Review> {
    let (_guard, review) = Writer::open(dir, expected)?;
    let p = review.proposal();
    if p.regression().is_some() {
        return Err(denied("pair a new fix with the original regression test"));
    }
    if !matches!(
        review.steps.last(),
        Some(Step::Proposed { .. } | Step::Candidate { .. } | Step::Failed { .. } | Step::Accepted)
    ) || patch.is_empty()
        || patch.len() > MAX_PATCH
        || patch.contains('\0')
        || patch == p.patch
    {
        return Err(denied("expected an alternate patch for a settled proposal"));
    }
    let parent = child
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    if parent.starts_with(dir.canonicalize()?) {
        return Err(denied("keep alternatives in separate directories"));
    }
    let origin = Origin::Fork(review.receipt());
    prepare(&p.source, child, p.argv.clone(), origin, |_| {
        p.verify_source()?;
        Ok((p.base.clone(), patch))
    })
}

/// Build a new candidate from two accepted proposals. A resolution is a
/// complete operator-supplied patch against their common committed base.
pub fn integrate(
    left: (&Path, &str),
    right: (&Path, &str),
    child: &Path,
    resolution: Option<String>,
) -> Result<Review> {
    combine(left, right, child, resolution, None)
}

/// Preview a pending fix and an independent pending regression test. Both
/// proposals must specify the same command against the same committed base.
pub fn regression(
    fix: (&Path, &str),
    test: (&Path, &str),
    child: &Path,
    expected_failure: &str,
) -> Result<Review> {
    if expected_failure.trim().is_empty()
        || expected_failure.len() > 512
        || expected_failure.contains(['\0', '\r', '\n'])
    {
        return Err(denied("expected a short failure message"));
    }
    combine(fix, test, child, None, Some(expected_failure))
}

fn combine(
    left: (&Path, &str),
    right: (&Path, &str),
    child: &Path,
    resolution: Option<String>,
    failure: Option<&str>,
) -> Result<Review> {
    let parent = std::path::absolute(child)?
        .parent()
        .ok_or_else(|| denied("missing parent"))?
        .canonicalize()?;
    let open = |(dir, expected): (&Path, &str)| -> Result<Review> {
        let review = Review::show(dir)?;
        if review.digest != expected || parent.starts_with(dir.canonicalize()?) {
            return Err(denied("stale input or nested integration directory"));
        }
        if review.proposal().regression().is_some() {
            return Err(denied("cannot drop an independent regression baseline"));
        }
        if failure.is_some() {
            review.check_pending(dir)?;
        } else {
            review.accepted_patch()?;
            review.verify_workspace(dir)?;
            let (tree, _) = review.candidate()?;
            git::verify_candidate(dir, &review.proposal().base.head, tree)?;
        }
        Ok(review)
    };
    let a = open(left)?;
    let b = open(right)?;
    a.compatible(&b)?;
    let first = a.candidate()?.0;
    let second = b.candidate()?.0;
    if a.session == b.session || first == second {
        return Err(denied("expected two distinct changes"));
    }
    let integration = Integration {
        parents: [a.receipt(), b.receipt()],
        resolved: resolution.is_some(),
        regression: failure.map(|message| Regression {
            patch: b.proposal().patch.clone(),
            tree: second.to_owned(),
            expected_failure: message.to_owned(),
        }),
    };
    let p = a.proposal();
    let absent = &p.required_absent | &b.proposal().required_absent;
    let origin = Origin::Integration(integration, absent);
    prepare(&p.source, child, p.argv.clone(), origin, |source| {
        p.verify_source()?;
        if !b.proposal().required_absent.is_empty() {
            b.proposal().verify_source()?;
        }
        let patch = git::integrate(
            source,
            &p.base.head,
            [(&p.patch, first), (&b.proposal().patch, second)],
            &parent,
            resolution,
            failure.is_some(),
        )?;
        Ok((p.base.clone(), patch))
    })
}

impl Review {
    fn receipt(&self) -> Parent {
        Parent {
            session: self.session.clone(),
            revision: self.revision,
            digest: self.digest.clone(),
        }
    }

    fn compatible(&self, other: &Self) -> Result<()> {
        let a = self.proposal();
        let b = other.proposal();
        if a.base != b.base
            || a.source != b.source
            || (a.device, a.inode) != (b.device, b.inode)
            || a.argv != b.argv
            || a.timeout_seconds != b.timeout_seconds
        {
            return Err(denied("proposals do not have the same source and test"));
        }
        Ok(())
    }

    /// Compare only runs with identical base, exclusions and command.
    /// Fold output into receipt metadata. Full output stays in each journal.
    pub fn compare(&self, other: &Self) -> Result<serde_json::Value> {
        self.compatible(other)?;
        Ok(serde_json::Value::Array(
            [self, other].map(|r| r.summary()).into(),
        ))
    }

    fn summary(&self) -> serde_json::Value {
        use serde_json::json;
        let p = self.proposal();
        let mut tests = Vec::new();
        let mut state = "preparing";
        for step in self.steps() {
            state = match step {
                Step::Preparing { .. } => "preparing",
                Step::Proposed { .. } => "proposed",
                Step::TestingBase => "testing_base",
                Step::Applying => "applying",
                Step::TestingCandidate => "testing_candidate",
                Step::Baseline { report } | Step::Candidate { report } => {
                    let kind = if matches!(step, Step::Baseline { .. }) {
                        "baseline"
                    } else {
                        "candidate"
                    };
                    tests.push(
                        json!({"kind":kind,"code":report.code,"success":report.success,
                        "timed_out":report.timed_out,"truncated":report.truncated}),
                    );
                    kind
                }
                Step::Failed { .. } => "failed",
                Step::Stopped => "stopped",
                Step::Accepted => "accepted",
                Step::Discarded => "discarded",
                Step::Cleaned => "cleaned",
            };
        }
        json!({"session":self.session,"revision":self.revision,"digest":self.digest,
            "parent":p.parent,"head":p.base.head,"state":state,"tests":tests,
            "patch_digest":blake3::hash(p.patch.as_bytes()).to_hex().to_string()})
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn expired_approval_prevents_dispatch() {
        assert_eq!(
            check_window(now().unwrap()).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        check_window(now().unwrap() + 60).unwrap();
    }

    #[test]
    fn interrupted_decision() {
        let Some(path) = std::env::var_os("KAJI_FIX_TEST_DIR") else {
            return;
        };
        let dir = Path::new(&path);
        let view = Review::show(dir).unwrap();
        let _ = decide(dir, &view.digest, Decision::Verify);
    }

    pub(in crate::fix) fn fixture() -> (tempfile::TempDir, PathBuf) {
        fixture_files(&[("file", "wrong\n")])
    }

    #[cfg(feature = "deepseek")]
    pub(in crate::fix) fn fixture_with_extra() -> (tempfile::TempDir, PathBuf) {
        fixture_files(&[("file", "wrong\n"), ("extra", "old\n")])
    }

    fn fixture_files(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        fs::create_dir(&repo).unwrap();
        for (name, text) in files {
            fs::write(repo.join(name), text).unwrap();
        }
        for args in [
            &["init", "-q"][..],
            &["add", "."],
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "test",
            ],
        ] {
            assert!(
                Command::new("git")
                    .env_clear()
                    .args(args)
                    .current_dir(&repo)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        (tmp, repo)
    }

    #[cfg(feature = "deepseek")]
    #[tokio::test]
    async fn interrupted_authoring_never_resends_or_reports_an_incomplete_preview() {
        use crate::fix::author::{self, Provider};
        if let Some(dir) = std::env::var_os("KAJI_AUTHOR_CUT_DIR") {
            let dir = Path::new(&dir);
            let plan = author::show(dir).unwrap();
            let reply = std::env::var("KAJI_AUTHOR_CUT_REPLY").unwrap();
            author::generate(dir, &plan.digest, Provider::Recorded, Some(&reply))
                .await
                .unwrap();
            panic!("did not interrupt generation");
        }
        let (tmp, repo) = fixture();
        // The draft journal appends the hold and reply at 2 and 3.
        // The separate fix journal starts at 1 with Preparing.
        for (cut, file) in [(2, "file"), (3, "file"), (1, "file"), (3, "new")] {
            let dir = tmp.path().join(format!("draft-{file}-{cut}"));
            let argv = ["/usr/bin/grep", "-q", "right", file]
                .map(String::from)
                .into();
            let create = file == "new";
            let draft = if create {
                author::draft_create
            } else {
                author::draft
            };
            let reply = if create {
                r#"{"content":"right\n"}"#
            } else {
                r#"{"before":"wrong","after":"right"}"#
            };
            let plan = draft(
                &repo,
                &dir,
                file,
                "Correct the test",
                argv,
                Provider::Recorded,
            )
            .unwrap();
            let child=Command::new(std::env::current_exe().unwrap())
                .args(["--exact","fix::workflow::tests::interrupted_authoring_never_resends_or_reports_an_incomplete_preview"])
                .env_clear()
                .env("KAJI_AUTHOR_CUT_DIR",&dir)
                .env("KAJI_AUTHOR_CUT_REPLY",reply)
                .env("KAJI_TEST_CUT",format!("after-{cut}")).output().unwrap();
            assert_eq!(child.status.code(), Some(71), "{child:?}");
            let evidence = serde_json::to_vec(&author::show(&dir).unwrap()).unwrap();
            if create {
                std::fs::write(repo.join(file), "occupied").unwrap();
                assert!(
                    author::generate(&dir, &plan.digest, Provider::Recorded, None)
                        .await
                        .is_err()
                );
                assert!(!dir.join("fix").exists());
                std::fs::remove_file(repo.join(file)).unwrap();
            }
            let retry = author::generate(
                &dir,
                &plan.digest,
                Provider::Recorded,
                Some(r#"{"before":"wrong","after":"substitute"}"#),
            )
            .await;
            let fix = dir.join("fix");
            match cut {
                2 => assert!(retry.is_err() && !fix.exists()),
                3 if create => {
                    let recovered = retry.unwrap();
                    assert!(recovered.proposal().required_absent.contains(file));
                    assert!(recovered.proposal().patch.ends_with("\n+right\n"));
                    assert!(!repo.join(file).exists());
                }
                3 => assert!(
                    retry
                        .unwrap()
                        .proposal()
                        .patch
                        .ends_with("-wrong\n+right\n")
                ),
                _ => {
                    assert!(retry.is_err());
                    assert!(matches!(
                        Review::show(&fix).unwrap().steps(),
                        [Step::Preparing { .. }]
                    ));
                }
            }
            assert_eq!(
                evidence,
                serde_json::to_vec(&author::show(&dir).unwrap()).unwrap()
            );
            assert_eq!(fs::read(repo.join("file")).unwrap(), b"wrong\n");
        }
    }

    #[test]
    fn resume_rechecks_the_recorded_regression_diagnostic() {
        let (tmp, repo) = fixture();
        let left = tmp.path().join("fix");
        let right = tmp.path().join("test");
        let argv = ["/usr/bin/python3", "-B", "check.py"].map(String::from);
        let patch = "--- a/file\n+++ b/file\n@@ -1 +1 @@\n-wrong\n+right\n";
        let check = "--- /dev/null\n+++ b/check.py\n@@ -0,0 +1 @@\n+assert open('file').read().strip() == 'right', 'boundary'\n";
        let a = propose(&repo, &left, patch.into(), argv.to_vec()).unwrap();
        let b = propose(&repo, &right, check.into(), argv.to_vec()).unwrap();
        for (name, reason, matches) in [
            ("unexpected", "boundary", false),
            ("matched", "AssertionError: boundary", true),
        ] {
            let dir = tmp.path().join(name);
            regression((&left, &a.digest), (&right, &b.digest), &dir, reason).unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "fix::workflow::tests::interrupted_decision"])
                .env("KAJI_FIX_TEST_DIR", &dir)
                .env("KAJI_TEST_CUT", "after-4")
                .output()
                .unwrap();
            let saved = Review::show(&dir).unwrap();
            if matches!(saved.steps().last(), Some(Step::Failed { reason }) if reason == "sandbox unavailable")
                && std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none()
            {
                return;
            }
            assert_eq!(out.status.code(), Some(71), "{saved:?} {out:?}");
            assert_eq!(saved.revision, 4);
            let resumed = decide(&dir, &saved.digest, Decision::Resume);
            if matches {
                assert_eq!(resumed.unwrap().revision, 7);
            } else {
                assert!(resumed.is_err());
                assert_eq!(Review::show(&dir).unwrap().digest, saved.digest);
                assert_eq!(fs::read(dir.join("tree/file")).unwrap(), b"wrong\n");
            }
        }
    }

    #[test]
    fn resume_requires_a_reproduced_baseline_and_no_in_flight_test() {
        let (tmp, repo) = fixture();
        let patch = "--- a/file\n+++ b/file\n@@ -1 +1 @@\n-wrong\n+right\n";
        for (cut, pattern) in [
            (3, "right"),
            (4, "right"),
            (4, "wrong"),
            (4, "stop"),
            (5, "stop"),
            (5, "right"),
            (6, "right"),
        ] {
            let dir = tmp.path().join(format!("state-{cut}-{pattern}"));
            let plan = propose(
                &repo,
                &dir,
                patch.into(),
                ["/usr/bin/grep", "-q", pattern, "file"]
                    .map(String::from)
                    .into(),
            )
            .unwrap();
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "fix::workflow::tests::interrupted_decision"])
                .env("KAJI_FIX_TEST_DIR", &dir)
                .env("KAJI_TEST_CUT", format!("after-{cut}"))
                .output()
                .unwrap();
            let view = Review::show(&dir).unwrap();
            if matches!(view.steps().last(), Some(Step::Failed { reason }) if reason=="sandbox unavailable")
                && std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none()
            {
                return;
            }
            assert_eq!(child.status.code(), Some(71), "{view:?} {child:?}");
            assert_eq!(view.revision, cut);
            assert!(decide(&dir, &plan.digest, Decision::Verify).is_err());
            assert!(decide(&dir, &plan.digest, Decision::Resume).is_err());
            if pattern == "stop" {
                view.request_stop(&dir).unwrap();
                let stopped = decide(&dir, &view.digest, Decision::Resume).unwrap();
                assert!(matches!(stopped.steps().last(), Some(Step::Stopped)));
                assert_eq!(stopped.revision, cut + 1);
                assert_eq!(fs::read(dir.join("tree/file")).unwrap(), b"wrong\n");
                continue;
            }
            if cut == 4 && pattern == "right" {
                for path in [repo.join("extra"), dir.join("tree/extra")] {
                    fs::write(&path, "changed\n").unwrap();
                    assert!(decide(&dir, &view.digest, Decision::Resume).is_err());
                    assert_eq!(Review::show(&dir).unwrap().digest, view.digest);
                    fs::remove_file(path).unwrap();
                }
            }
            let result = decide(&dir, &view.digest, Decision::Resume);
            if matches!(cut, 4 | 5) && pattern == "right" {
                let recovered = result.unwrap();
                let [
                    Step::Preparing { .. },
                    Step::Proposed { .. },
                    Step::TestingBase,
                    Step::Baseline { report: base },
                    Step::Applying,
                    Step::TestingCandidate,
                    Step::Candidate { report: candidate },
                ] = recovered.steps()
                else {
                    panic!("unexpected recovery steps: {:?}", recovered.steps());
                };
                assert_eq!(base.code, Some(1));
                assert!(candidate.success);
                assert!(decide(&dir, &view.digest, Decision::Resume).is_err());
                assert_eq!(recovered.revision, 7);
            } else {
                assert!(result.is_err());
                assert!(decide(&dir, &view.digest, Decision::Verify).is_err());
                assert_eq!(Review::show(&dir).unwrap().digest, view.digest);
                decide(&dir, &view.digest, Decision::Discard).unwrap();
            }
            assert_eq!(fs::read(repo.join("file")).unwrap(), b"wrong\n");
        }
    }
}
