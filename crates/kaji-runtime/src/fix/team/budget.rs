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
}

impl Claim {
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
            budget,
        })
    }

    pub(in crate::fix) fn admit(&self, authorization: &str, may_reserve: bool) -> Result<()> {
        let board = show(&self.dir)?;
        require(
            board.board == self.board
                && board.tasks.get(&self.task).is_some_and(|work| {
                    work.status == Status::Claimed
                        && work.owner.as_ref() == Some(&self.owner)
                        && work.epoch == self.epoch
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
            return require(
                prior.request.actor == self.owner && prior.request.action == action,
                "wrong model reservation",
            );
        }
        require(may_reserve, "lost team model reservation")?;
        let request = Request {
            id,
            board: self.board.clone(),
            expected: board.revision,
            actor: self.owner.clone(),
            action,
        };
        submit(&self.dir, request, |_| Ok(()), evidence)?;
        Ok(())
    }
}
