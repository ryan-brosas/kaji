//! Short-lived authority for a single reviewed assignment. A receipt
//! survives removal of its inputs, but never authorizes a second run.
use super::*;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// As the operator, wait for one local queue request and run its assignment.
///
/// Supply the original assignment digest and an absolute Unix deadline at
/// most one hour away. The deadline limits admission to the writer. Once
/// admitted, a run can finish after expiry. Restart with the same digest
/// and a fresh deadline to recover a queued report after a lost reply.
/// Cancellation, reassignment, inbox work and direct reports are refused.
pub fn watch(dir: &Path, digest: &str, until: u64) -> Result<Review> {
    let grant = RunGrant::for_queue(dir, digest, until)?;
    loop {
        if let Some(report) = grant.poll_queue()? {
            return Ok(report);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Watch up to 16 distinct local assignments under one admission deadline.
/// Check every binding before running any review. Emit each private report
/// as soon as it is available. An error stops polling without rolling back
/// previous commits. Retry with the original assignment digests.
pub fn watch_all(
    assignments: &[(&Path, &str)],
    until: u64,
    mut emit: impl FnMut(Review) -> Result<()>,
) -> Result<()> {
    if !(1..=16).contains(&assignments.len()) {
        return Err(denied("expected 1 to 16 review assignments"));
    }
    let mut pending = Vec::new();
    for &(dir, digest) in assignments {
        let grant = RunGrant::for_queue(dir, digest, until)?;
        if pending.iter().any(|other: &RunGrant| other.id == grant.id) {
            return Err(denied("duplicate review session"));
        }
        pending.push(grant);
    }
    while !pending.is_empty() {
        let mut i = 0;
        while i < pending.len() {
            if let Some(report) = pending[i].poll_queue()? {
                pending.remove(i);
                emit(report)?;
            } else {
                i += 1;
            }
        }
        if !pending.is_empty() {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    Ok(())
}

impl RunGrant {
    fn for_queue(dir: &Path, digest: &str, until: u64) -> Result<Self> {
        let (grant, review) = Self::bind(dir, digest, until)?;
        let review = grant.validate(review)?;
        if matches!(
            review.view.outcome,
            Outcome::Reported {
                queued_by: None,
                ..
            }
        ) {
            return Err(denied("expected the assigned queue request"));
        }
        Ok(grant)
    }

    fn poll_queue(&self) -> Result<Option<Review>> {
        self.active()?;
        // Observe the journal only. Idle polls must not acquire a writer
        // epoch or keep reopening the assigned program and source files.
        let (id, rows) = Store::view(&self.dir, Some(PROFILE), Some(SessionId(self.id)))
            .map_err(Error::other)?;
        let review = decode(id, &rows)?;
        match &review.view.outcome {
            Outcome::Ready if review.digest == self.digest => Ok(None),
            Outcome::Queued { request } if request == &self.digest => match self.acquire() {
                // Recheck the queued row under the writer, just like a manual run.
                Ok(store) => {
                    let action = if review.view.assignment.requires_queue()
                        && review.view.passed.is_none()
                    {
                        Action::Check
                    } else {
                        Action::Run
                    };
                    let next = decide_locked(store, &review.digest, action)?;
                    // Recheck the deadline and acquire a fresh writer for step two.
                    Ok(matches!(next.view.outcome, Outcome::Reported { .. }).then_some(next))
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(None),
                Err(e) => Err(e),
            },
            Outcome::Reported {
                queued_by: Some(request),
                ..
            } if request == &self.digest => Ok(Some(review)),
            _ => Err(denied("expected the assigned queue request")),
        }
    }
}

/// Wait locally for the first direct message matching the pinned sender
/// and board cursor. The Unix deadline limits entry to the writer, as in
/// `watch`. Only the original assignment digest can recover the report.
#[cfg(feature = "fix")]
pub fn watch_inbox(dir: &Path, digest: &str, until: u64) -> Result<Review> {
    let (grant, mut review) = RunGrant::bind(dir, digest, until)?;
    loop {
        grant.active()?;
        let assignment = &review.view.assignment;
        let watch = assignment
            .watch
            .as_ref()
            .ok_or_else(|| denied("expected an inbox watch"))?;
        match &review.view.outcome {
            Outcome::Reported { request, .. } if request == digest => return Ok(review),
            Outcome::Ready if review.digest == digest => {
                if watch.first(&assignment.reviewer)?.is_some() {
                    let result = grant
                        .acquire()
                        .and_then(|store| decide_locked(store, digest, Action::Run));
                    // Retry only contention at a journal writer (review or
                    // board). An arbitrary I/O error can follow execution.
                    if !matches!(
                        result
                            .as_ref()
                            .err()
                            .and_then(Error::get_ref)
                            .and_then(|e| e.downcast_ref()),
                        Some(crate::session::Error::Busy)
                    ) {
                        return result;
                    }
                }
            }
            _ => return Err(denied("inbox watch no longer current")),
        }
        std::thread::sleep(Duration::from_millis(250));
        let (id, rows) =
            Store::view(dir, Some(PROFILE), Some(SessionId(grant.id))).map_err(Error::other)?;
        review = decode(id, &rows)?;
    }
}

pub struct RunGrant {
    dir: PathBuf,
    queue_only: bool,
    id: u128,
    digest: String,
    until: u64,
}

impl RunGrant {
    /// Use the digest of the operator's pending assignment, including
    /// after a lost reply. A report's own digest cannot start another run.
    pub fn open(dir: &Path, digest: &str, until: u64) -> Result<Self> {
        let (grant, review) = Self::bind(dir, digest, until)?;
        grant.validate(review)?;
        Ok(grant)
    }

    fn bind(dir: &Path, digest: &str, until: u64) -> Result<(Self, Review)> {
        if !dir.is_absolute() || dir.canonicalize()?.as_os_str() != dir.as_os_str() {
            return Err(denied("expected a canonical review directory"));
        }
        let (id, rows) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
        let review = decode(id, &rows)?;
        let grant = Self {
            queue_only: review.view.assignment.requires_queue(),
            id,
            dir: dir.into(),
            digest: digest.into(),
            until,
        };
        Ok((grant, review))
    }

    pub fn requires_queue(&self) -> bool {
        self.queue_only
    }

    fn active(&self) -> Result<()> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(Error::other)?
            .as_secs();
        if !(1..=3600).contains(&self.until.saturating_sub(now)) {
            return Err(denied("invalid review grant deadline"));
        }
        Ok(())
    }

    pub fn get(&self) -> Result<Review> {
        self.active()?;
        self.validate(show(&self.dir)?)
    }

    fn validate(&self, review: Review) -> Result<Review> {
        self.active()?;
        if review.view.assignment.is_inbox_review() {
            return Err(denied("local inbox review"));
        }
        match &review.view.outcome {
            Outcome::Queued { request } if request == &self.digest => (),
            Outcome::Reported {
                request, queued_by, ..
            } if queued_by.as_ref().unwrap_or(request) == &self.digest => (),
            Outcome::Ready if review.digest == self.digest => {
                let assignment = &review.view.assignment;
                assignment.current()?;
                assignment.check_files()?;
            }
            _ => return Err(denied("review grant no longer current")),
        }
        self.active()?;
        Ok(review)
    }

    fn acquire(&self) -> Result<Store> {
        self.active()?;
        // Use the incarnation pinned at open. Two callers that each read
        // before acquiring the writer can deny one another's admission.
        let store = writer(&self.dir, self.id).map_err(|e| match e {
            crate::session::Error::Busy => Error::new(ErrorKind::WouldBlock, e),
            _ => Error::other(e),
        })?;
        self.active()?;
        Ok(store)
    }

    /// Record a single request without running the program. Retries use
    /// the original assignment digest, even after the operator runs it.
    pub fn queue(&self) -> Result<Review> {
        let store = self.acquire()?;
        let rows = store.load().map_err(Error::other)?;
        let review = self.validate(decode(store.incarnation(), &rows)?)?;
        if !matches!(review.view.outcome, Outcome::Ready) {
            return Ok(review);
        }
        let mut view = review.view;
        view.revision += 1;
        view.outcome = Outcome::Queued {
            request: self.digest.clone(),
        };
        let queued = commit(store, view)?;
        self.active()?;
        Ok(queued)
    }

    pub fn run(&self) -> Result<Review> {
        if self.queue_only {
            return Err(denied("expected a queue request"));
        }
        let store = self.acquire()?;
        let review = decide_locked(store, &self.digest, Action::Run)?;
        self.active()?;
        Ok(review)
    }
}
