//! Watch a bounded, explicit set of proposals. Deadlines and results live
//! in the work journals. The board lock here only elects a supervisor.
use super::*;
use crate::fix::team;
use rustix::fs::{Mode, OFlags, open};
use std::{collections::BTreeSet, fs::File, io::Read};

/// One operator-selected set of recorded work authorizations. A timer reads
/// a fresh copy on every invocation. The board never supplies these paths.
pub struct WakeList {
    path: PathBuf,
    registration: Registration,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    board: PathBuf,
    proposals: Vec<Proposal>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    dir: PathBuf,
    authorization: String,
}

impl WakeList {
    /// Read a bounded, private operator file without echoing its contents.
    pub fn load(path: &Path) -> Result<Self> {
        const MAX_BYTES: usize = 64 * 1024;
        let parent = path
            .parent()
            .ok_or_else(|| Error::other("invalid wake list path"))?;
        team::peer::private(parent, true)?;
        let mut bytes = Vec::new();
        team::peer::private(path, false)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        require(bytes.len() <= MAX_BYTES, "wake list too large")?;
        let list: Registration =
            serde_json::from_slice(&bytes).map_err(|_| Error::other("invalid wake list"))?;
        require(
            (1..=team::MAX_TASKS).contains(&list.proposals.len()),
            "invalid wake list length",
        )?;
        team::peer::private(&list.board, true)?;
        require(!path.starts_with(&list.board), "wake list inside board")?;
        for entry in &list.proposals {
            team::peer::private(&entry.dir, true)?;
            require(
                !path.starts_with(&entry.dir),
                "wake list inside work directory",
            )?;
        }
        Ok(Self {
            path: path.to_owned(),
            registration: list,
        })
    }

    /// Revalidate the whole list and take the same lock as a foreground watcher.
    pub fn open(&self) -> Result<BoardSupervisor<'_>> {
        let proposals: Vec<_> = self
            .registration
            .proposals
            .iter()
            .map(|p| (p.dir.as_path(), p.authorization.as_str()))
            .collect();
        BoardSupervisor::open_group(&self.registration.board, &proposals, Some(&self.path))
    }
}

/// One scheduler for recorded proposals on one local team board.
/// Drop between polls to stop. Reopen with the original inputs to resume.
pub struct BoardSupervisor<'a> {
    _lock: BoardLock,
    pending: Vec<(usize, &'a Path, &'a str)>,
}

struct BoardLock(File);

impl Drop for BoardLock {
    fn drop(&mut self) {
        // A fork can keep the locked file open until exec, even with CLOEXEC.
        let _ = self.0.unlock();
    }
}

impl<'a> BoardSupervisor<'a> {
    /// Check every directory and authorization before admitting any work.
    /// Each task can appear once. The input order defines the result indices.
    pub fn open(board: &Path, proposals: &[(&'a Path, &'a str)]) -> Result<Self> {
        Self::open_group(board, proposals, None)
    }

    fn open_group(
        board: &Path,
        proposals: &[(&'a Path, &'a str)],
        list: Option<&Path>,
    ) -> Result<Self> {
        let board = board.canonicalize()?;
        let view = team::show(&board)?;
        require(
            !proposals.is_empty() && proposals.len() <= view.tasks.len(),
            "expected one proposal per selected task",
        )?;
        let mut tasks = BTreeSet::new();
        let mut pending = Vec::with_capacity(proposals.len());
        for (index, &(dir, authorization)) in proposals.iter().enumerate() {
            let work = show(dir)?;
            if let Some(path) = list {
                require(
                    !path.starts_with(&work.plan.source),
                    "wake list inside checkout",
                )?;
            }
            let task = recorded_claim(&work, authorization)?.task_on(&board, &view.board)?;
            require(proposal(&work.events).is_some(), "missing proposal")?;
            require(tasks.insert(task.to_owned()), "duplicate team task")?;
            pending.push((index, dir, authorization));
        }

        // The journal directory lock must stay available for lead decisions.
        let flags =
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let lock = File::from(open(
            board.join("supervisor.lock"),
            flags,
            Mode::RUSR | Mode::WUSR,
        )?);
        let meta = lock.metadata()?;
        require(
            meta.is_file()
                && meta.uid() == rustix::process::geteuid().as_raw()
                && meta.nlink() == 1
                && meta.mode() & 0o077 == 0,
            "invalid supervisor lock",
        )?;
        lock.try_lock()
            .map_err(|_| Error::other("board supervisor unavailable"))?;
        Ok(Self {
            _lock: BoardLock(lock),
            pending,
        })
    }

    /// True after every proposal has produced a result for this invocation.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Skip waiting proposals. Return at most one reviewed digest or failure
    /// per call so a shutdown can stop admission between verifications.
    /// A ready observation never substitutes for the runner's admission checks.
    pub async fn advance(&mut self) -> Option<(usize, Result<String>)> {
        for pos in 0..self.pending.len() {
            let (index, dir, authorization) = self.pending[pos];
            let result = match approval_status(dir, authorization) {
                Ok(ApprovalStatus::Waiting { .. }) => continue,
                Err(error) => Err(error),
                Ok(ApprovalStatus::Ready) => run(dir, authorization).await.and_then(|work| {
                    require(
                        matches!(work.events.last(), Some(Event::Reviewed { .. })),
                        "review incomplete",
                    )?;
                    Ok(work.digest)
                }),
            };
            self.pending.remove(pos);
            return Some((index, result));
        }
        None
    }
}

#[test]
fn dropping_the_supervisor_releases_the_lock_even_with_an_inherited_descriptor() {
    let path = tempfile::NamedTempFile::new().unwrap();
    let lock = path.reopen().unwrap();
    lock.try_lock().unwrap();
    let inherited = lock.try_clone().unwrap();
    let owner = BoardSupervisor {
        _lock: BoardLock(lock),
        pending: Vec::new(),
    };
    assert!(matches!(
        path.as_file().try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(owner);
    path.as_file().try_lock().unwrap();
    drop(inherited);
}
