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
    let grant = RunGrant::open(dir, digest, until)?;
    loop {
        grant.active()?;
        // Observe the journal only. Idle polls must not acquire a writer
        // epoch or keep reopening the assigned program and source files.
        let (id, rows) =
            Store::view(dir, Some(PROFILE), Some(SessionId(grant.id))).map_err(Error::other)?;
        let review = decode(id, &rows)?;
        match &review.view.outcome {
            Outcome::Ready if review.digest == digest => {}
            Outcome::Queued { request } if request == digest => match grant.acquire() {
                // Recheck the queued row under the writer, just like a manual run.
                Ok(store) => return decide_locked(store, &review.digest, Action::Run),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            },
            Outcome::Reported {
                queued_by: Some(request),
                ..
            } if request == digest => {
                return Ok(review);
            }
            _ => return Err(denied("expected the assigned queue request")),
        }
        std::thread::sleep(Duration::from_millis(250));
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
        let grant = Self {
            id,
            dir: dir.into(),
            digest: digest.into(),
            until,
        };
        Ok((grant, decode(id, &rows)?))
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
        let store = self.acquire()?;
        let review = decide_locked(store, &self.digest, Action::Run)?;
        self.active()?;
        Ok(review)
    }
}
