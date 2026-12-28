//! A work authorization consumes one durable reservation before child
//! admission. Never refund unknown usage or hold a board lock across I/O.
use super::*;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::fix) struct Claim {
    dir: PathBuf,
    board: String,
    task: String,
    owner: String,
    epoch: u32,
    budget: ModelBudget,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(in crate::fix) await_approval: bool,
}

impl Claim {
    pub(in crate::fix) fn task_on(&self, dir: &Path, board: &str) -> Result<&str> {
        require(
            self.dir == dir && self.board == board,
            "different team board",
        )?;
        Ok(&self.task)
    }

    pub(in crate::fix) fn pin(
        dir: &Path,
        task: &str,
        budget: ModelBudget,
        source: &Path,
    ) -> Result<Self> {
        let dir = dir.canonicalize()?;
        require(!dir.starts_with(source), "use a board outside the checkout")?;
        let board = show(&dir)?;
        require(
            board.remaining_models.is_some(),
            "missing team model budget",
        )?;
        let work = board
            .tasks
            .get(task)
            .filter(|w| w.status == Status::Claimed)
            .ok_or_else(|| denied("work requires an unsubmitted claim"))?;
        Ok(Self {
            dir,
            board: board.board,
            task: task.into(),
            owner: work
                .owner
                .clone()
                .ok_or_else(|| denied("missing task owner"))?,
            epoch: work.epoch,
            await_approval: false,
            budget,
        })
    }

    fn reservation(&self, authorization: &str) -> Result<(Board, Option<Request>)> {
        let board = show(&self.dir)?;
        require(
            board.board == self.board
                && board.tasks.get(&self.task).is_some_and(|work| {
                    work.owner.as_ref() == Some(&self.owner) && work.epoch == self.epoch
                }),
            "team claim changed",
        )?;
        // Keep the work authorization and all source paths off the board.
        let mut hash = blake3::Hasher::new_derive_key("kaji/team/1 work reservation");
        hash.update(authorization.as_bytes());
        let id = hash.finalize().to_hex().to_string();
        let action = Action::ReserveModels {
            task: self.task.clone(),
            epoch: self.epoch,
            budget: self.budget,
        };
        if let Some(prior) = board.log.iter().find(|r| r.request.id == id) {
            require(
                prior.request.actor == self.owner && prior.request.action == action,
                "wrong model reservation",
            )?;
            return Ok((board, None));
        }
        let request = Request {
            id,
            board: self.board.clone(),
            expected: board.revision,
            actor: self.owner.clone(),
            action,
        };
        Ok((board, Some(request)))
    }

    pub(in crate::fix) fn admit(&self, authorization: &str, may_reserve: bool) -> Result<()> {
        let (board, missing) = self.reservation(authorization)?;
        require(
            board.tasks[&self.task].status == Status::Claimed,
            "team claim changed",
        )?;
        if let Some(request) = missing {
            require(may_reserve, "lost team model reservation")?;
            submit(&self.dir, request, |_| Ok(()), evidence)?;
        }
        Ok(())
    }

    // Match the board decision to this exact fix journal. The work runner
    // checks the on-disk workspace separately before admitting any effect.
    pub(in crate::fix) fn approval(
        &self,
        authorization: &str,
        fix: &Path,
        session: &str,
        proposed: &str,
        pinned: Option<u64>,
        review: &Review,
    ) -> Result<Option<u64>> {
        let (board, missing) = self.reservation(authorization)?;
        require(missing.is_none(), "lost team model reservation")?;
        let task = &board.tasks[&self.task];
        require(review.session == session, "different fix session")?;
        if pinned.is_none() {
            require(
                review.digest == proposed,
                "team proposal changed before approval",
            )?;
            if task.status == Status::Claimed {
                return Ok(None);
            }
        }
        let plan = task
            .plan
            .as_ref()
            .ok_or_else(|| denied("missing team plan"))?;
        require(
            pinned.is_none_or(|p| p == plan.revision)
                && plan.fix_dir == fix.canonicalize()?
                && plan.proposal.session == session
                && plan.proposal.digest == proposed
                && plan.proposal.proposal_hash == proposal_hash(review)?,
            "different team plan or proposal",
        )?;
        if pinned.is_none() && task.status == Status::Submitted {
            return Ok(None);
        }
        require(
            task.status == Status::Approved
                && board
                    .verifications
                    .as_ref()
                    .is_none_or(|v| v.active.contains(&plan.revision)),
            "missing active team approval",
        )?;
        Ok(Some(plan.revision))
    }
}
