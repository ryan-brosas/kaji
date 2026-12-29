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

pub(super) fn content(text: &str) -> Result<()> {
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
    fn release(&mut self) {
        self.owner = None;
        self.status = Status::Ready;
        self.plan = None;
    }

    fn active(&self, epoch: u32) -> Result<()> {
        require(
            self.epoch == epoch
                && matches!(
                    self.status,
                    Status::Claimed
                        | Status::Submitted
                        | Status::Approved
                        | Status::AwaitingReview
                        | Status::Reviewed
                ),
            "stale or inactive task claim",
        )
    }

    fn owned(&self, actor: &str, epoch: u32) -> Result<()> {
        self.active(epoch)?;
        require(self.owner.as_deref() == Some(actor), "wrong task owner")
    }

    pub(super) fn pending_review(
        &mut self,
        reviewer: &str,
        epoch: u32,
        plan: u64,
        digest: &str,
    ) -> Result<(&Path, &Artifact)> {
        require(
            self.reviewer.as_deref() == Some(reviewer) && self.status == Status::AwaitingReview,
            "assigned reviewer and review request required",
        )?;
        // Peer decisions attest to the recorded evidence without opening
        // a fix through another member's path.
        let pending = self.current_plan(epoch, plan)?;
        let proof = pending
            .verified
            .as_ref()
            .filter(|proof| proof.digest == digest)
            .ok_or_else(|| denied("wrong review digest"))?;
        Ok((&pending.fix_dir, proof))
    }

    fn current_plan(&mut self, epoch: u32, plan: u64) -> Result<&mut Plan> {
        self.active(epoch)?;
        self.plan
            .as_mut()
            .filter(|p| p.revision == plan)
            .ok_or_else(|| denied("stale plan decision"))
    }
}

impl Plan {
    fn accepted(
        &self,
        digest: &str,
        observe: impl FnOnce(&Path, Evidence) -> Result<Artifact>,
    ) -> Result<Artifact> {
        require(valid_digest(digest), "invalid fix digest")?;
        let proof = observe(&self.fix_dir, Evidence::Accepted)?;
        require(
            proof.session == self.proposal.session
                && proof.proposal_hash == self.proposal.proposal_hash
                && proof.digest == digest,
            "accepted fix differs from the approved plan",
        )?;
        Ok(proof)
    }
}

impl Board {
    pub(super) fn new(initial: Create) -> Result<Self> {
        let Create {
            id,
            lead,
            peers,
            attempts,
            verifications,
            tasks,
        } = initial;
        require(
            name(&id)
                && name(&lead)
                && (1..=MAX_PEERS).contains(&peers.len())
                && distinct(&peers)
                && !peers.contains(&lead),
            "invalid team or duplicate member",
        )?;
        require(
            (1..=MAX_TASKS).contains(&tasks.len())
                && (tasks.len()..=MAX_ATTEMPTS).contains(&(attempts as usize)),
            "invalid task count or attempt budget",
        )?;
        if let Some(limits) = &verifications {
            require(
                (1..=32).contains(&limits.total) && (1..=limits.total).contains(&limits.concurrent),
                "invalid verification limits",
            )?;
        }
        let mut graph = BTreeMap::new();
        for Task {
            id,
            requires,
            reviewer,
        } in tasks
        {
            require(
                name(&id)
                    && !graph.contains_key(&id)
                    && requires.len() < MAX_TASKS
                    && distinct(&requires),
                "invalid or duplicate task or dependency",
            )?;
            require(
                reviewer
                    .as_ref()
                    .is_none_or(|peer| peers.len() > 1 && peers.contains(peer)),
                "review needs an assigned peer and a separate owner",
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
                    reviewer,
                    status,
                    assignment: None,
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
            remaining_models: None,
            verifications: verifications.map(|limits| Verifications {
                remaining: limits.total,
                limits,
                active: Vec::new(),
            }),
            tasks: graph,
            log: Vec::new(),
        })
    }

    pub(super) fn message_capacity(&self) -> bool {
        self.log
            .iter()
            .filter(|r| matches!(r.request.action, Action::Message { .. }))
            .count()
            < MAX_MESSAGES
    }

    pub(crate) fn member(&self, actor: &str) -> bool {
        self.lead == actor || self.peers.iter().any(|peer| peer == actor)
    }

    fn retired_lead(&self, actor: &str) -> bool {
        self.log.iter().any(|row| {
            row.request.actor == actor && matches!(row.request.action, Action::TransferLead { .. })
        })
    }

    fn withdrawn(&self, message: u64) -> bool {
        self.log.iter().any(|r| {
            matches!(r.request.action,
            Action::WithdrawMessage { message: id } if id == message)
        })
    }

    fn direct(&self, message: u64) -> Result<(&str, &str, &str)> {
        let row = self
            .log
            .iter()
            .find(|r| r.revision == message)
            .ok_or_else(|| denied("missing message"))?;
        let Action::Message { to, text } = &row.request.action else {
            return Err(denied("expected direct message"));
        };
        let sender = row.request.actor.as_str();
        require(
            self.member(sender) && self.member(to) && !self.withdrawn(message),
            "unavailable message",
        )?;
        Ok((sender, to, text))
    }

    #[cfg(feature = "guest")]
    pub(crate) fn pending_message(&self, member: &str, message: u64) -> Result<(&str, &str)> {
        let (sender, to, text) = self.direct(message)?;
        require(
            to == member && !self.processed(message),
            "unavailable inbox message",
        )?;
        Ok((sender, text))
    }

    /// Route plan decisions to the submitting peer, even after a release.
    /// A restarted lead receives one receipt per committed completion.
    pub fn inbox(&self, actor: &str, board: &str, after: u64) -> Result<Inbox<'_>> {
        require(
            self.member(actor) && self.board == board && after <= self.revision,
            "unknown member or invalid inbox cursor",
        )?;
        let sent = |revision: u64| {
            self.log
                .iter()
                .any(|r| r.revision == revision && r.request.actor == actor)
        };
        let entries = self
            .log
            .iter()
            .filter(|r| {
                r.revision > after
                    // Preserve offers and plan decisions from retired leads.
                    // Private correspondence still requires active membership.
                    && (self.member(&r.request.actor)
                        || matches!(r.request.action, Action::Assign { .. } | Action::Approve { .. } | Action::Reject { .. })
                            && self.retired_lead(&r.request.actor))
                    && match &r.request.action {
                        Action::Assign { task, peer } => {
                            peer == actor
                                && self
                                    .tasks
                                    .get(task)
                                    .and_then(|work| work.assignment.as_ref())
                                    .is_some_and(|a| a.revision == r.revision)
                        }
                        Action::Message { to, .. } => to == actor && !self.withdrawn(r.revision),
                        Action::Plan { .. } | Action::Complete { .. } => self.lead == actor,
                        Action::RequestReview {
                            task, epoch, plan, ..
                        } => self.tasks.get(task).is_some_and(|work| {
                            work.reviewer.as_deref() == Some(actor)
                                && work.epoch == *epoch
                                && work.plan.as_ref().is_some_and(|p| p.revision == *plan)
                        }),
                        Action::Processed { message } | Action::Reply { message, .. } => {
                            sent(*message)
                        }
                        Action::Approve { plan, .. }
                        | Action::Reject { plan, .. }
                        | Action::Review { plan, .. } => sent(*plan),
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

    pub(crate) fn processed(&self, message: u64) -> bool {
        self.log
            .iter()
            .any(|r| matches!(r.request.action, Action::Processed { message: id } if id == message))
    }

    pub(super) fn task(&mut self, id: &str) -> Result<&mut Work> {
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
        observe: impl FnOnce(&Path, Evidence) -> Result<Artifact>,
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
        let mut verified = None;
        let mut completion = None;
        let mut settled = None;
        let mut finished = None;
        match &request.action {
            Action::TransferLead { successor } => {
                require(
                    lead && name(successor)
                        && !self.member(successor)
                        && !self.retired_lead(successor)
                        && !self.log.iter().any(|row| {
                            matches!(&row.request.action, Action::Revoke { peer } if peer == successor)
                        }),
                    "current lead and unused successor required",
                )?;
                require(
                    self.log
                        .iter()
                        .filter(|row| matches!(row.request.action, Action::TransferLead { .. }))
                        .count()
                        < MAX_TRANSFERS,
                    "lead transfer limit reached",
                )?;
                self.lead.clone_from(successor);
            }
            Action::Revoke { peer } => {
                require(
                    lead && self.peers.contains(peer),
                    "lead and active peer required",
                )?;
                self.peers.retain(|p| p != peer);
                for work in self
                    .tasks
                    .values_mut()
                    .filter(|w| w.status != Status::Completed)
                {
                    if work.assignment.as_ref().is_some_and(|a| a.peer == *peer) {
                        work.assignment = None;
                    }
                    // Leave spent budgets and unsettled verification slots intact.
                    if work.owner.is_some()
                        && (work.owner.as_ref() == Some(peer)
                            || work.reviewer.as_ref() == Some(peer))
                    {
                        work.release();
                    }
                }
            }
            Action::ReplaceReviewer { task, peer } => {
                require(
                    lead && self.peers.contains(peer),
                    "lead and active reviewer required",
                )?;
                let work = self
                    .tasks
                    .get_mut(task)
                    .ok_or_else(|| denied("unknown task"))?;
                require(
                    matches!(work.status, Status::Ready | Status::Blocked)
                        && work
                            .reviewer
                            .as_ref()
                            .is_some_and(|prior| !self.peers.contains(prior))
                        && !work.assignment.as_ref().is_some_and(|a| a.peer == *peer),
                    "expected a revoked reviewer and an independent replacement",
                )?;
                work.reviewer = Some(peer.clone());
            }
            Action::WithdrawMessage { message } => {
                let (from, _, _) = self.direct(*message)?;
                require(
                    from == actor
                        && !self.processed(*message)
                        && !self.log.iter().any(|r| {
                            matches!(r.request.action,
                        Action::AdmitReview {message: id, ..} if id == *message)
                        }),
                    "only the sender can withdraw an unprocessed, unadmitted message",
                )?;
            }
            Action::Message { to, text } => {
                require(self.message_capacity(), "team message limit reached")?;
                require(to != actor && self.member(to), "invalid message recipient")?;
                content(text)?;
            }
            Action::AdmitReview { message, .. }
            | Action::Processed { message }
            | Action::Reply { message, .. } => {
                let (_, to, _) = self.direct(*message)?;
                require(to == actor, "expected a direct message to this member")?;
                let processed = self.processed(*message);
                let answered = self.log.iter().any(|r| {
                    matches!(&r.request.action, Action::Reply { message: id, .. } if id == message)
                });
                if let Action::AdmitReview { session, .. } = &request.action {
                    require(
                        !processed
                            && session
                                .parse::<u128>()
                                .is_ok_and(|id| id.to_string() == *session),
                        "invalid review admission",
                    )?;
                    require(!self.log.iter().any(|r| matches!(&r.request.action,
                        Action::AdmitReview { message: id, session: prior } if id == message || session == prior
                    )), "message or reviewer already admitted")?;
                } else if let Action::Reply { text, .. } = &request.action {
                    require(processed, "process the message before replying")?;
                    content(text)?;
                    require(!answered, "message already answered")?;
                } else {
                    require(!processed, "message already processed")?;
                }
            }
            Action::LimitModels { budget } => {
                require(
                    lead && self.revision == 1 && budget.requests > 0,
                    "lead must set a positive request limit at board creation",
                )?;
                self.remaining_models = Some(*budget);
            }
            Action::ReserveModels {
                task,
                epoch,
                budget,
            } => {
                let work = self.task(task)?;
                work.owned(actor, *epoch)?;
                require(
                    work.status == Status::Claimed,
                    "work requires an unsubmitted claim",
                )?;
                let funded = self.log.iter().any(|row| {
                    matches!(&row.request.action,
                    Action::ReserveModels { task: id, epoch: previous, .. }
                        if id == task && previous == epoch)
                });
                require(!funded, "claim already funded")?;
                let remaining = self
                    .remaining_models
                    .as_mut()
                    .ok_or_else(|| denied("missing team model budget"))?;
                require(
                    budget.requests > 0
                        && budget.requests <= remaining.requests
                        && budget.cost_microusd <= remaining.cost_microusd,
                    "team model budget exhausted",
                )?;
                remaining.requests -= budget.requests;
                remaining.cost_microusd -= budget.cost_microusd;
            }
            Action::Assign { task, peer } => {
                require(
                    lead && self.peers.contains(peer),
                    "lead and eligible peer required",
                )?;
                require(self.remaining > 0, "no remaining attempts")?;
                let offers = self
                    .log
                    .iter()
                    .filter(|r| matches!(r.request.action, Action::Assign { .. }))
                    .count();
                require(offers < MAX_ASSIGNMENTS, "team assignment limit reached")?;
                let work = self.task(task)?;
                require(
                    matches!(work.status, Status::Ready | Status::Blocked),
                    "task cannot be assigned",
                )?;
                require(
                    work.reviewer.as_ref() != Some(peer),
                    "reviewer cannot own task",
                )?;
                require(
                    work.assignment.as_ref().is_none_or(|a| a.peer != *peer),
                    "task already assigned to peer",
                )?;
                work.assignment = Some(Assignment {
                    peer: peer.clone(),
                    revision,
                });
            }
            Action::Unassign { task } => {
                require(lead, "only lead can withdraw an assignment")?;
                let work = self.task(task)?;
                require(work.assignment.is_some(), "no pending assignment")?;
                work.assignment = None;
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
                let work = self
                    .tasks
                    .get_mut(task)
                    .ok_or_else(|| denied("unknown task"))?;
                require(work.status == Status::Ready, "task is not ready")?;
                require(
                    work.reviewer
                        .as_ref()
                        .is_none_or(|peer| self.peers.contains(peer)),
                    "replace the revoked reviewer before claiming",
                )?;
                require(
                    work.reviewer.as_ref() != Some(actor),
                    "reviewer cannot own task",
                )?;
                require(
                    work.assignment.as_ref().is_none_or(|a| a.peer == *actor),
                    "task assigned to another peer",
                )?;
                work.assignment = None;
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
                work.release();
            }
            Action::Plan {
                task,
                epoch,
                text,
                fix_dir,
                digest,
            } => {
                let plans = self
                    .log
                    .iter()
                    .filter(|r| matches!(r.request.action, Action::Plan { .. }))
                    .count();
                require(plans < MAX_PLANS, "team plan limit reached")?;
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
                let proof = observe(fix_dir, Evidence::Pending)?;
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
                            self.verifications
                                .as_ref()
                                .is_none_or(|v| !v.active.contains(&prior.revision)),
                            "verification still reserved",
                        )?;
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
                    verified: None,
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
                content(reason)?;
                let work = self.task(task)?;
                require(
                    (lead && work.status == Status::Submitted)
                        || work.reviewer.as_ref() == Some(actor),
                    "only lead on submission or assigned reviewer can reject",
                )?;
                work.current_plan(*epoch, *plan)?;
                work.plan = None;
                work.status = Status::Claimed;
            }
            Action::Approve { task, epoch, plan } => {
                require(lead, "only the lead can approve a plan")?;
                if let Some(v) = &self.verifications {
                    require(v.remaining > 0, "verification budget exhausted")?;
                    require(
                        v.active.len() < v.limits.concurrent as usize,
                        "verification slots busy",
                    )?;
                }
                let work = self.task(task)?;
                require(work.status == Status::Submitted, "plan submission required")?;
                let pending = work.current_plan(*epoch, *plan)?;
                let proof = observe(&pending.fix_dir, Evidence::Pending)?;
                require(
                    proof == pending.proposal,
                    "fix changed since plan submission",
                )?;
                work.status = Status::Approved;
                if let Some(v) = &mut self.verifications {
                    v.remaining -= 1;
                    v.active.push(*plan);
                }
                proposal = Some(proof);
            }
            Action::Settle { plan, digest } => {
                require(lead, "only the lead can settle a verification")?;
                require(
                    self.verifications
                        .as_ref()
                        .is_some_and(|v| v.active.contains(plan)),
                    "no active verification",
                )?;
                let row = self
                    .log
                    .iter()
                    .find(|r| r.revision == *plan)
                    .ok_or_else(|| denied("missing reserved plan"))?;
                let Action::Plan { fix_dir, .. } = &row.request.action else {
                    return Err(denied("missing plan location"));
                };
                let proof = observe(fix_dir, Evidence::Settled)?;
                require(
                    proof.digest == *digest
                        && row.proposal.as_ref().is_some_and(|p| {
                            p.session == proof.session && p.proposal_hash == proof.proposal_hash
                        }),
                    "settlement differs from reserved proposal",
                )?;
                settled = Some(proof);
                finished = Some(*plan);
            }
            Action::RequestReview {
                task,
                epoch,
                plan,
                digest,
            } => {
                let work = self.task(task)?;
                work.owned(actor, *epoch)?;
                require(
                    work.reviewer.is_some() && work.status == Status::Approved,
                    "review requires a reviewer and an approved plan",
                )?;
                let approved = work.current_plan(*epoch, *plan)?;
                let proof = approved.accepted(digest, observe)?;
                approved.verified = Some(proof.clone());
                work.status = Status::AwaitingReview;
                verified = Some(proof);
                finished = Some(*plan);
            }
            Action::Review {
                task,
                epoch,
                plan,
                digest,
            } => {
                let work = self.task(task)?;
                work.pending_review(actor, *epoch, *plan, digest)?;
                work.status = Status::Reviewed;
            }
            Action::Complete {
                task,
                epoch,
                fix_dir,
                digest,
            } => {
                let work = self.task(task)?;
                work.owned(actor, *epoch)?;
                let required = if work.reviewer.is_some() {
                    Status::Reviewed
                } else {
                    Status::Approved
                };
                let approved = work
                    .plan
                    .as_ref()
                    .filter(|_| work.status == required)
                    .ok_or_else(|| denied("missing plan approval or review"))?;
                require(*fix_dir == approved.fix_dir, "wrong fix location")?;
                let proof = approved.accepted(digest, observe)?;
                require(
                    work.reviewer.is_none() || approved.verified.as_ref() == Some(&proof),
                    "fix changed since review",
                )?;
                finished = Some(approved.revision);
                work.status = Status::Completed;
                work.completion = Some(proof.clone());
                completion = Some(proof);
                self.unblock();
            }
        }
        if let (Some(v), Some(plan)) = (&mut self.verifications, finished) {
            v.active.retain(|id| *id != plan);
        }
        self.revision = revision;
        self.log.push(Receipt {
            revision,
            request,
            proposal,
            verified,
            settled,
            completion,
        });
        self.log
            .last()
            .ok_or_else(|| denied("missing team receipt"))
    }
}
