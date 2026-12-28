//! Short-lived authority for a single reviewed assignment. A receipt
//! survives removal of its inputs, but never authorizes a second run.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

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
        grant.validate(decode(id, &rows)?)?;
        Ok(grant)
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
        match &review.view.outcome {
            Outcome::Reported { request, .. } if request == &self.digest => (),
            Outcome::Ready if review.digest == self.digest => {
                let assignment = &review.view.assignment;
                assignment.current()?;
                let files = assignment
                    .files
                    .iter()
                    .map(|(path, _)| path.clone())
                    .collect();
                if program::revisions(&assignment.root, files).map_err(Error::other)?
                    != assignment.files
                {
                    return Err(denied("review inputs changed"));
                }
            }
            _ => return Err(denied("review grant no longer current")),
        }
        self.active()?;
        Ok(review)
    }

    pub fn run(&self) -> Result<Review> {
        self.active()?;
        // Use the incarnation pinned at open. Two callers that each read
        // before acquiring the writer can deny one another's admission.
        let store = writer(&self.dir, self.id).map_err(|e| match e {
            crate::session::Error::Busy => Error::new(ErrorKind::WouldBlock, e),
            _ => Error::other(e),
        })?;
        self.active()?;
        let review = decide_locked(store, &self.digest, Action::Run)?;
        self.active()?;
        Ok(review)
    }
}
