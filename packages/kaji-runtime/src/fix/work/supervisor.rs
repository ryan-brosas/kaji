//! Watch a bounded, explicit set of proposals. Deadlines and results live
//! in the work journals. The board lock here only elects a supervisor.
use super::*;
use crate::fix::team;
use rustix::fs::{Mode, OFlags, open};
use std::{collections::BTreeSet, fs::File};

/// One foreground scheduler for recorded proposals on one local team board.
/// Drop between polls to stop. Reopen with the original inputs to resume.
pub struct BoardSupervisor<'a> {
    _lock: File,
    pending: Vec<(usize, &'a Path, &'a str)>,
}

impl<'a> BoardSupervisor<'a> {
    /// Check every directory and authorization before admitting any work.
    /// Each task can appear once. The input order defines the result indices.
    pub fn open(board: &Path, proposals: &[(&'a Path, &'a str)]) -> Result<Self> {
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
            _lock: lock,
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
