//! One private event stream per session, with parent-linked questions.
//! The owner holds exclusive access for the whole compare-and-append.
use crate::session::{
    Change, Command, CommandId, Committed, Cursor, Error, Receipt, Revision, SessionId, Snapshot,
    Status, TurnId,
};
use std::{
    collections::{HashMap, VecDeque},
    hash::{BuildHasher, RandomState},
    sync::Arc,
};

mod branch;
mod trace;
mod turn;
mod usage;
pub(crate) use turn::Turn;
const QUEUE_LIMIT: usize = 32;
const RECENT_LIMIT: usize = 32;

#[derive(Clone)]
pub(crate) struct Journal {
    // Blocking workers can retain the current turn without copying the
    // ledger, evidence and guest state or holding a watch lock across I/O.
    pub(crate) turn: Arc<Turn>,
    pub(crate) attempt: u64,
    reserved: bool,
    commit_version: u8,
    session: SessionId,
    issuer: Option<RandomState>,
    events: Vec<Committed>,
    commands: HashMap<CommandId, (Command, Receipt)>,
    status: Status,
    stopping: bool,
    prompt: String,
    steering: VecDeque<(CommandId, String)>,
    follow_ups: VecDeque<(CommandId, String)>,
}

impl Journal {
    pub(crate) fn new(session: SessionId) -> Self {
        Self {
            session,
            turn: Arc::default(),
            issuer: Some(RandomState::new()),
            attempt: 0,
            reserved: false,
            commit_version: 2,
            events: Vec::new(),
            commands: HashMap::new(),
            status: Status::Idle,
            stopping: false,
            prompt: String::new(),
            steering: VecDeque::new(),
            follow_ups: VecDeque::new(),
        }
    }

    fn turn_mut(&mut self) -> &mut Turn {
        Arc::make_mut(&mut self.turn)
    }

    pub(crate) fn id(&self) -> SessionId {
        self.session
    }

    fn persistent(session: SessionId) -> Self {
        let mut journal = Self::new(session);
        journal.issuer = None;
        journal
    }

    pub(crate) fn reserve(&mut self, turn: TurnId, attempt: u64) -> Result<(), Error> {
        if self.reserved
            || self.stopping
            || self.status != Status::Running(turn)
            || self.attempt.checked_add(1) != Some(attempt)
        {
            return Err(Error::Conflict);
        }
        self.attempt = attempt;
        self.reserved = true;
        self.append(
            Revision(self.head().0 + 1),
            Some(turn),
            Change::Reserved(attempt),
        );
        Ok(())
    }

    // Only the live owner can attest to this cut. Recovery from a bare
    // reservation cannot tell it apart from a send with a lost reply.
    fn not_sent(&mut self, turn: TurnId, attempt: u64) -> Result<(), Error> {
        // A Stop admitted during the reservation writes Accepted and
        // StopRequested together. No other commit may intervene.
        let mut events = self.events.iter().rev();
        if self.stopping {
            let stop = events.next().ok_or(Error::Conflict)?;
            let accepted = events.next().ok_or(Error::Conflict)?;
            if stop.turn != Some(turn)
                || stop.change != Change::StopRequested
                || accepted.revision != stop.revision
                || !matches!(accepted.change, Change::Accepted(_))
            {
                return Err(Error::Conflict);
            }
        }
        if self.status != Status::Running(turn)
            || !self.reserved
            || self.attempt != attempt
            || !matches!(
                events.next().map(|row| &row.change),
                Some(Change::Reserved(_) | Change::Prepared { .. })
            )
        {
            return Err(Error::Conflict);
        }
        let revision = Revision(self.head().0 + 1);
        self.append(revision, Some(turn), Change::NotSent(attempt));
        self.stop_at(turn, revision);
        Ok(())
    }

    fn bind_response(&mut self, turn: TurnId, attempt: u64, digest: [u8; 32]) -> Result<(), Error> {
        if self.status != Status::Running(turn)
            || !self.outstanding()?.is_some_and(|current| {
                current.attempt == attempt
                    && current.prepared_bytes.is_some()
                    && current.response_digest.is_none()
            })
        {
            return Err(Error::Conflict);
        }
        self.append(
            Revision(self.head().0 + 1),
            Some(turn),
            Change::ResponseBound { attempt, digest },
        );
        Ok(())
    }

    pub(crate) fn needs_hold(&self) -> bool {
        matches!(self.status, Status::Running(_))
    }

    pub(crate) fn recover(&mut self) {
        if self.reserved
            && let Status::Running(turn) = self.status
        {
            self.reconcile(turn, Revision(self.head().0 + 1));
        } else {
            self.hold()
        }
    }

    fn reconcile(&mut self, turn: TurnId, revision: Revision) {
        self.stopping = false;
        self.status = Status::Uncertain(turn);
        self.append(revision, Some(turn), Change::ReconciliationRequired);
    }

    fn head(&self) -> Revision {
        self.events
            .last()
            .map_or(Revision(0), |event| event.revision)
    }

    // The issuer lives for exactly one in-memory feed. A cursor never
    // authorizes access, and positions from other feeds must not replay.
    fn cursor(&self, position: usize) -> Cursor {
        let Some(issuer) = &self.issuer else {
            let mut hash =
                blake3::Hasher::new_derive_key("kaji scripted local single-branch feed v1");
            hash.update(&self.session.0.to_le_bytes());
            hash.update(&(position as u64).to_le_bytes());
            return Cursor(format!("{position:x}.{}", hash.finalize().to_hex()));
        };
        let tag = issuer.hash_one((self.session, position));
        Cursor(format!("{position:x}.{tag:016x}"))
    }

    fn position(&self, after: Option<&Cursor>) -> Result<usize, Error> {
        let Some(cursor) = after else { return Ok(0) };
        cursor
            .as_str()
            .split_once('.')
            .and_then(|(index, _)| usize::from_str_radix(index, 16).ok())
            .filter(|&index| index <= self.events.len() && self.cursor(index) == *cursor)
            .ok_or(Error::ExpiredCursor)
    }

    pub(crate) fn next(&self, after: Option<&Cursor>) -> Result<Option<Committed>, Error> {
        Ok(self.events.get(self.position(after)?).cloned())
    }

    pub(crate) fn history(
        &self,
        after: Option<&Cursor>,
    ) -> Result<crate::session::HistoryPage, Error> {
        let start = self.position(after)?;
        let end = (start + RECENT_LIMIT).min(self.events.len());
        Ok(crate::session::HistoryPage {
            events: self.events[start..end].to_vec(),
            next: self.cursor(end),
            more: end < self.events.len(),
        })
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        let start = self.events.len().saturating_sub(RECENT_LIMIT);
        Snapshot {
            cursor: self.cursor(self.events.len()),
            revision: self.head(),
            status: self.status.clone(),
            recent: self.events[start..].to_vec(),
        }
    }

    pub(crate) fn outstanding(&self) -> Result<Option<crate::session::OutstandingAttempt>, Error> {
        use crate::session::{AttemptUsage, CacheSummary, OutstandingAttempt};
        if !self.reserved {
            return Ok(None);
        }
        let (turn, reconciliation_required) = match self.status {
            Status::Running(turn) => (turn, false),
            Status::Uncertain(turn) => (turn, true),
            _ => return Err(Error::Conflict),
        };
        // Queued input can push the reservation out of Snapshot::recent.
        // Stop at the latest reservation even when an older one has usage.
        let (index, reserved) = self
            .events
            .iter()
            .enumerate()
            .rev()
            .find(|(_, row)| matches!(row.change, Change::Reserved(_)))
            .ok_or(Error::Conflict)?;
        if reserved.turn != Some(turn) || reserved.change != Change::Reserved(self.attempt) {
            return Err(Error::Conflict);
        }
        let mut prepared_bytes = None;
        let mut response_digest = None;
        let mut http_429 = None;
        let mut usage = None;
        for row in &self.events[index + 1..] {
            match row.change {
                Change::Prepared { bytes, .. }
                    if row.revision == reserved.revision
                        && row.turn == Some(turn)
                        && prepared_bytes.is_none() =>
                {
                    prepared_bytes = Some(bytes);
                }
                Change::ResponseBound { attempt, digest } => {
                    if row.turn != Some(turn)
                        || attempt != self.attempt
                        || prepared_bytes.is_none()
                        || response_digest.replace(digest).is_some()
                    {
                        return Err(Error::Conflict);
                    }
                }
                Change::Usage {
                    input,
                    output,
                    cache,
                } if row.turn == Some(turn) && usage.is_none() => {
                    let mut counters = CacheSummary::default();
                    counters.record(input, cache);
                    usage = Some(AttemptUsage {
                        reviewed: false,
                        input,
                        output,
                        cache: counters,
                    });
                }
                Change::LateUsage(ref report) if report.attempt == self.attempt => {
                    if usage.is_some()
                        || report.reserved_cursor != reserved.cursor
                        || report.turn != turn
                    {
                        return Err(Error::Conflict);
                    }
                    let mut counters = CacheSummary::default();
                    counters.record(report.input, report.cache);
                    usage = Some(AttemptUsage {
                        reviewed: true,
                        input: report.input,
                        output: report.output,
                        cache: counters,
                    });
                }
                Change::Http429(observation)
                    if row.turn == Some(turn) && reconciliation_required && http_429.is_none() =>
                {
                    http_429 = Some(observation);
                }
                Change::Prepared { .. } | Change::Usage { .. } | Change::Http429(_) => {
                    return Err(Error::Conflict);
                }
                _ => {}
            }
        }
        Ok(Some(OutstandingAttempt {
            attempt: self.attempt,
            turn,
            reserved_at: reserved.revision,
            reserved_cursor: reserved.cursor.clone(),
            prepared_bytes,
            response_digest,
            http_429,
            usage,
            reconciliation_required,
        }))
    }

    pub(crate) fn pending_inputs(&self) -> crate::session::PendingInputs {
        crate::session::PendingInputs {
            revision: self.head(),
            cursor: self.cursor(self.events.len()),
            steering: self.steering.iter().map(|(id, _)| *id).collect(),
            follow_ups: self.follow_ups.iter().map(|(id, _)| *id).collect(),
        }
    }

    pub(crate) fn receipt(&self, id: CommandId) -> Option<Receipt> {
        self.commands.get(&id).map(|(_, receipt)| receipt.clone())
    }

    // Use the retained feed, not the last 32 display events. Steering and
    // stopping can share a turn with the command that started execution.
    pub(crate) fn execution_receipt(&self) -> Option<Receipt> {
        self.events
            .iter()
            .rev()
            .find_map(|event| match event.change {
                Change::Promoted(id) | Change::Resumed(id) => self.receipt(id),
                Change::Accepted(id) => match self.commands.get(&id) {
                    Some((Command::Ask { .. } | Command::Branch { .. }, receipt)) => {
                        Some(receipt.clone())
                    }
                    _ => None,
                },
                _ => None,
            })
    }

    fn append(&mut self, revision: Revision, turn: Option<TurnId>, change: Change) {
        // Preserve pre-citation feed positions and derived evidence IDs on replay.
        if self.commit_version == 1 && matches!(change, Change::Source { .. }) {
            return;
        }
        self.events.push(Committed {
            cursor: self.cursor(self.events.len() + 1),
            revision,
            turn,
            change,
        });
    }

    fn start(&mut self, text: String) -> TurnId {
        // A turn starts at exactly one event in this append-only session.
        let turn = TurnId(self.events.len() as u128 + 1);
        self.status = Status::Running(turn);
        self.turn = Arc::default();
        self.prompt = text;
        turn
    }

    pub(crate) fn lookup(&self, id: CommandId, cmd: &Command) -> Option<Result<Receipt, Error>> {
        self.commands.get(&id).map(|(original, receipt)| {
            if original == cmd {
                Ok(receipt.clone())
            } else {
                Err(Error::Conflict)
            }
        })
    }

    pub(crate) fn submit(&mut self, id: CommandId, cmd: Command) -> Result<Receipt, Error> {
        if let Some(result) = self.lookup(id, &cmd) {
            return result;
        }
        if let Command::SteerAt { expected, .. } | Command::FollowUpAt { expected, .. } = &cmd
            && self.head() != *expected
        {
            return Err(Error::Conflict);
        }
        if self.stopping {
            return Err(Error::Busy);
        }
        let revision = Revision(self.head().0 + 1);
        let turn = match &cmd {
            Command::Ask { text } => {
                if !matches!(self.status, Status::Idle | Status::Finished(_)) {
                    return Err(Error::Busy);
                }
                Some(self.start(text.clone()))
            }
            Command::Branch {
                from,
                expected,
                text,
            } => {
                if self.head() != *expected || !matches!(self.status, Status::Finished(_)) {
                    return Err(Error::Conflict);
                }
                let prompt = self.branch_prompt(from, text)?;
                Some(self.start(prompt))
            }
            Command::Steer { turn, text } | Command::SteerAt { turn, text, .. } => {
                if self.status != Status::Running(*turn) {
                    return Err(Error::Conflict);
                }
                if self.steering.len() >= QUEUE_LIMIT {
                    return Err(Error::Busy);
                }
                self.steering.push_back((id, text.clone()));
                Some(*turn)
            }
            Command::FollowUp { text } | Command::FollowUpAt { text, .. } => {
                let Status::Running(active) = self.status else {
                    return Err(Error::Conflict);
                };
                if matches!(&cmd, Command::FollowUpAt { turn, .. } if *turn != active) {
                    return Err(Error::Conflict);
                }
                if self.follow_ups.len() >= QUEUE_LIMIT {
                    return Err(Error::Busy);
                }
                self.follow_ups.push_back((id, text.clone()));
                None
            }
            Command::Withdraw { command, expected } => {
                if self.head() != *expected {
                    return Err(Error::Conflict);
                }
                let (original, receipt) = self.commands.get(command).ok_or(Error::Conflict)?;
                let queue = match original {
                    Command::Steer { .. } | Command::SteerAt { .. } => &mut self.steering,
                    Command::FollowUp { .. } | Command::FollowUpAt { .. } => &mut self.follow_ups,
                    _ => return Err(Error::Conflict),
                };
                let index = queue
                    .iter()
                    .position(|(id, _)| id == command)
                    .ok_or(Error::Conflict)?;
                queue.remove(index);
                receipt.turn
            }
            Command::Stop { turn } => {
                if self.status != Status::Running(*turn) {
                    return Err(Error::Conflict);
                }
                self.stopping = true;
                Some(*turn)
            }
            Command::Resume { turn, expected } => {
                if self.status != Status::Held(*turn) || *expected != self.head() {
                    return Err(Error::Conflict);
                }
                self.status = Status::Running(*turn);
                Some(*turn)
            }
            Command::RecordUsage(report) => {
                self.check_report(report)?;
                Some(report.turn)
            }
            Command::ReplaceUncertain {
                turn,
                attempt,
                expected,
            } => {
                if self.status != Status::Uncertain(*turn)
                    || *expected != self.head()
                    || !self.reserved
                    || *attempt != self.attempt
                {
                    return Err(Error::Conflict);
                }
                if self.turn.attempts >= Turn::MAX_ATTEMPTS {
                    return Err(Error::Denied);
                }
                // Keep the attempt counter, evidence and turn budget. The owner
                // will revalidate and prepare a new request on its normal path.
                self.reserved = false;
                self.status = Status::Running(*turn);
                Some(*turn)
            }
        };
        self.append(revision, turn, Change::Accepted(id));
        match &cmd {
            Command::Branch { from, .. } => {
                self.append(revision, turn, Change::Branched { from: from.clone() });
            }
            Command::Withdraw { command, .. } => {
                self.append(revision, turn, Change::Withdrawn(*command))
            }
            Command::RecordUsage(report) => {
                self.append(revision, turn, Change::LateUsage(report.clone()))
            }
            Command::Stop { .. } => self.append(revision, turn, Change::StopRequested),
            Command::Resume { turn, .. } | Command::ReplaceUncertain { turn, .. } => {
                if let Command::ReplaceUncertain { attempt, .. } = &cmd {
                    self.append(revision, Some(*turn), Change::ReplacementApproved(*attempt));
                }
                self.append(revision, Some(*turn), Change::Resumed(id));
                self.apply_steering(revision, *turn);
            }
            _ => {}
        }
        let receipt = Receipt {
            command: id,
            turn,
            revision,
            cursor: self.cursor(self.events.len()),
        };
        self.commands.insert(id, (cmd, receipt.clone()));
        Ok(receipt)
    }

    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping
    }

    pub(crate) fn running(&self) -> Option<(TurnId, String)> {
        match self.status {
            Status::Running(turn) if !self.stopping => Some((turn, self.prompt.clone())),
            _ => None,
        }
    }

    /// A host may inspect only a complete cut of the active turn.
    pub(crate) fn context(&self) -> Result<(TurnId, &str), Error> {
        if self.turn.pending().is_some() || self.steering_pending() {
            return Err(Error::Busy);
        }
        match self.status {
            Status::Idle => Err(Error::Conflict),
            Status::Running(id)
            | Status::Held(id)
            | Status::Finished(id)
            | Status::Uncertain(id) => Ok((id, &self.prompt)),
        }
    }

    // Preparation renders before charging the attempt. A reserved request
    // (including the cut immediately before Answer) and a finished answer
    // both include that charge. Undo it only in the private projection.
    pub(crate) fn input_turn(&self) -> std::borrow::Cow<'_, Turn> {
        let mut turn = std::borrow::Cow::Borrowed(self.turn.as_ref());
        if (self.reserved || matches!(self.status, Status::Finished(_))) && turn.attempts > 0 {
            turn.to_mut().attempts -= 1;
        }
        turn
    }

    pub(crate) fn steering_pending(&self) -> bool {
        !self.steering.is_empty()
    }

    /// A completed batch, answer or resume may already have applied the
    /// next instruction. Those events survive checkpoint and tail replay.
    pub(crate) fn next_steer(&self, turn: TurnId) -> Option<(CommandId, &str)> {
        let (id, text) = self.steering.front()?;
        let applied = self
            .events
            .iter()
            .rev()
            .take_while(|event| !matches!(event.change, Change::Prepared { .. }))
            .any(|event| event.turn == Some(turn) && matches!(event.change, Change::Steered(_)));
        (!applied).then_some((*id, text))
    }

    fn apply_steering(&mut self, revision: Revision, turn: TurnId) {
        if let Some((id, text)) = self.steering.pop_front() {
            self.prompt.push('\n');
            self.prompt.push_str(&text);
            self.append(revision, Some(turn), Change::Steered(id));
        }
    }

    pub(crate) fn settle(&mut self, turn: TurnId, result: Result<String, String>) {
        self.finish(turn, result, Revision(self.head().0 + 1));
    }

    fn finish(&mut self, turn: TurnId, result: Result<String, String>, revision: Revision) {
        if self.status != Status::Running(turn) {
            return;
        }
        if self.stopping {
            self.stop_at(turn, revision);
            return;
        }
        self.reserved = false;
        match result {
            Err(code) => {
                self.status = Status::Held(turn);
                self.append(revision, Some(turn), Change::Failed { code });
            }
            Ok(_) if !self.steering.is_empty() => self.apply_steering(revision, turn),
            Ok(text) => {
                self.status = Status::Finished(turn);
                self.append(
                    revision,
                    Some(turn),
                    Change::Answer {
                        text,
                        cites: self.turn.citations(),
                    },
                );
                if let Some((id, text)) = self.follow_ups.pop_front() {
                    let next = self.start(text);
                    self.append(revision, Some(next), Change::Promoted(id));
                }
            }
        }
    }

    pub(crate) fn hold(&mut self) {
        if let Status::Running(turn) = self.status {
            self.stop_at(turn, Revision(self.head().0 + 1));
        }
    }

    fn stop_at(&mut self, turn: TurnId, revision: Revision) {
        self.stopping = false;
        self.reserved = false;
        self.status = Status::Held(turn);
        self.append(revision, Some(turn), Change::Stopped);
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod recovery;
#[cfg(test)]
mod restart_tests;
pub(crate) mod sqlite;

pub(crate) mod writer;
