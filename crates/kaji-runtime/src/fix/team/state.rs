use super::*;
use std::collections::HashSet;

pub(super) fn name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn distinct(values: &[String]) -> bool {
    values
        .iter()
        .enumerate()
        .all(|(i, s)| name(s) && !values[..i].contains(s))
}

fn content(text: &str) -> Result<()> {
    require(
        text.len() <= 2048
            && !text.trim().is_empty()
            && !text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
        "invalid or oversized message, plan or reason",
    )
}

fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Work {
    fn active(&self, epoch: u32) -> Result<()> {
        require(
            self.epoch == epoch
                && matches!(
                    self.status,
                    Status::Claimed | Status::Submitted | Status::Approved
                ),
            "stale or inactive task claim",
        )
    }

    fn owned(&self, actor: &str, epoch: u32) -> Result<()> {
        self.active(epoch)?;
        require(self.owner.as_deref() == Some(actor), "wrong task owner")
    }

    fn pending(&self, epoch: u32, plan: u64) -> Result<&Plan> {
        self.active(epoch)?;
        self.plan
            .as_ref()
            .filter(|p| self.status == Status::Submitted && p.revision == plan)
            .ok_or_else(|| denied("stale plan decision"))
    }
}

impl Board {
    pub(super) fn new(initial: Create) -> Result<Self> {
        let Create {
            id,
            lead,
            peers,
            attempts,
            tasks,
        } = initial;
        require(
            name(&id)
                && name(&lead)
                && (1..=8).contains(&peers.len())
                && distinct(&peers)
                && !peers.contains(&lead),
            "invalid team or duplicate member",
        )?;
        require(
            (1..=16).contains(&tasks.len()) && (tasks.len()..=32).contains(&(attempts as usize)),
            "invalid task count or attempt budget",
        )?;
        let mut graph = BTreeMap::new();
        for Task { id, requires } in tasks {
            require(
                name(&id) && !graph.contains_key(&id) && requires.len() < 16 && distinct(&requires),
                "invalid or duplicate task or dependency",
            )?;
            let status = if requires.is_empty() {
                Status::Ready
            } else {
                Status::Blocked
            };
            graph.insert(
                id,
                Work {
                    requires,
                    status,
                    owner: None,
                    epoch: 0,
                    plan: None,
                    completion: None,
                },
            );
        }
        // A missing dependency and a cycle both leave at least one task unresolved.
        let mut known = HashSet::new();
        while known.len() < graph.len() {
            let before = known.len();
            for (task, work) in &graph {
                if work.requires.iter().all(|id| known.contains(id)) {
                    known.insert(task.clone());
                }
            }
            require(known.len() > before, "cyclic or missing dependency")?;
        }
        Ok(Self {
            board: String::new(),
            revision: 1,
            id,
            lead,
            peers,
            attempts,
            remaining: attempts,
            tasks: graph,
            log: Vec::new(),
        })
    }

    fn member(&self, actor: &str) -> bool {
        self.lead == actor || self.peers.iter().any(|peer| peer == actor)
    }

    /// Route plan decisions to the submitting peer, even after a release.
    /// A restarted lead receives one receipt per committed completion.
    pub fn inbox(&self, actor: &str, board: &str, after: u64) -> Result<Inbox<'_>> {
        require(
            self.member(actor) && self.board == board && after <= self.revision,
            "unknown member or invalid inbox cursor",
        )?;
        let entries = self
            .log
            .iter()
            .filter(|r| {
                r.revision > after
                    && match &r.request.action {
                        Action::Message { to, .. } => to == actor,
                        Action::Plan { .. } | Action::Complete { .. } => self.lead == actor,
                        Action::Approve { plan, .. } | Action::Reject { plan, .. } => self
                            .log
                            .iter()
                            .any(|prior| prior.revision == *plan && prior.request.actor == actor),
                        _ => false,
                    }
            })
            .collect();
        Ok(Inbox {
            board: &self.board,
            revision: self.revision,
            entries,
        })
    }

    fn task(&mut self, id: &str) -> Result<&mut Work> {
        self.tasks.get_mut(id).ok_or_else(|| denied("unknown task"))
    }

    // Completion is terminal, so each prerequisite names one immutable fix digest.
    fn unblock(&mut self) {
        let done: HashSet<_> = self
            .tasks
            .iter()
            .filter(|(_, work)| work.status == Status::Completed)
            .map(|(id, _)| id.clone())
            .collect();
        for work in self.tasks.values_mut() {
            if work.status == Status::Blocked && work.requires.iter().all(|id| done.contains(id)) {
                work.status = Status::Ready;
            }
        }
    }

    pub(super) fn apply(
        &mut self,
        request: Request,
        observe: impl FnOnce(&Path, bool) -> Result<Artifact>,
    ) -> Result<&Receipt> {
        require(
            request.board == self.board && request.expected == self.revision,
            "stale team revision",
        )?;
        require(self.log.len() < MAX_LOG, "team history full")?;
        require(
            name(&request.id)
                && request.id != self.id
                && !self.log.iter().any(|r| r.request.id == request.id),
            "invalid or reused team request ID",
        )?;
        let actor = &request.actor;
        require(self.member(actor), "unknown team member")?;
        let lead = actor == &self.lead;
        let revision = self.revision + 1;
        let mut proposal = None;
        let mut completion = None;
        match &request.action {
            Action::Message { to, text } => {
                require(to != actor && self.member(to), "invalid message recipient")?;
                content(text)?;
            }
            Action::Claim { task } => {
                require(
                    !lead && self.remaining > 0,
                    "peer and remaining attempt required",
                )?;
                require(
                    !self
                        .tasks
                        .values()
                        .any(|w| w.owner.as_ref() == Some(actor) && w.status != Status::Completed),
                    "peer already has a claim",
                )?;
                let work = self.task(task)?;
                require(work.status == Status::Ready, "task is not ready")?;
                work.owner = Some(actor.clone());
                work.status = Status::Claimed;
                work.epoch += 1;
                self.remaining -= 1;
            }
            Action::Release { task, epoch } => {
                let work = self.task(task)?;
                work.active(*epoch)?;
                require(
                    lead || work.owner.as_ref() == Some(actor),
                    "release requires owner or lead",
                )?;
                work.owner = None;
                work.status = Status::Ready;
                work.plan = None;
            }
            Action::Plan {
                task,
                epoch,
                text,
                fix_dir,
                digest,
            } => {
                let work = self.task(task)?;
                work.owned(actor, *epoch)?;
                require(work.status == Status::Claimed, "plan already submitted")?;
                content(text)?;
                require(
                    fix_dir.is_absolute()
                        && fix_dir.as_os_str().len() < 4096
                        && valid_digest(digest),
                    "invalid fix location or digest",
                )?;
                let proof = observe(fix_dir, false)?;
                require(proof.digest == *digest, "stale fix proposal")?;
                // Keep reservations across release. A revision may reuse a preview
                // only within the original task and epoch.
                for prior in &self.log {
                    if let Action::Plan {
                        task: id,
                        epoch: claimed,
                        ..
                    } = &prior.request.action
                        && prior
                            .proposal
                            .as_ref()
                            .is_some_and(|p| p.session == proof.session)
                    {
                        require(
                            id == task && claimed == epoch,
                            "fix session already reserved",
                        )?;
                    }
                }
                let work = self.task(task)?;
                work.plan = Some(Plan {
                    revision,
                    text: text.clone(),
                    fix_dir: fix_dir.clone(),
                    proposal: proof.clone(),
                });
                work.status = Status::Submitted;
                proposal = Some(proof);
            }
            Action::Reject {
                task,
                epoch,
                plan,
                reason,
            } => {
                require(lead, "only the lead can reject a plan")?;
                content(reason)?;
                let work = self.task(task)?;
                work.pending(*epoch, *plan)?;
                work.plan = None;
                work.status = Status::Claimed;
            }
            Action::Approve { task, epoch, plan } => {
                require(lead, "only the lead can approve a plan")?;
                let work = self.task(task)?;
                let pending = work.pending(*epoch, *plan)?;
                let proof = observe(&pending.fix_dir, false)?;
                require(
                    proof == pending.proposal,
                    "fix changed since plan submission",
                )?;
                work.status = Status::Approved;
                proposal = Some(proof);
            }
            Action::Complete {
                task,
                epoch,
                fix_dir,
                digest,
            } => {
                let work = self.task(task)?;
                work.owned(actor, *epoch)?;
                let approved = work
                    .plan
                    .as_ref()
                    .filter(|_| work.status == Status::Approved)
                    .ok_or_else(|| denied("plan approval required"))?;
                require(
                    *fix_dir == approved.fix_dir && valid_digest(digest),
                    "wrong fix location or digest",
                )?;
                let proof = observe(fix_dir, true)?;
                require(
                    proof.session == approved.proposal.session
                        && proof.proposal_hash == approved.proposal.proposal_hash
                        && proof.digest == *digest,
                    "accepted fix differs from the approved plan",
                )?;
                work.status = Status::Completed;
                work.completion = Some(proof.clone());
                completion = Some(proof);
                self.unblock();
            }
        }
        self.revision = revision;
        self.log.push(Receipt {
            revision,
            request,
            proposal,
            completion,
        });
        self.log
            .last()
            .ok_or_else(|| denied("missing team receipt"))
    }
}
