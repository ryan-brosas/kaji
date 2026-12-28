//! Allowlisted structural projection. Never serialize a Committed value here.
use super::*;
use crate::session::DeliveryReport;
use serde::Serialize;

#[derive(Serialize)]
struct Row {
    seq: usize,
    commit: usize,
    turn: Option<usize>,
    kind: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    links: Vec<Option<usize>>,
}

#[derive(Serialize)]
struct Trace {
    v: u8,
    kind: &'static str,
    from_origin: bool,
    through_head: bool,
    events: Vec<Row>,
    blake3: String,
}

fn event_kind(change: &Change) -> &'static str {
    match change {
        Change::Accepted(_) => "accepted",
        Change::Promoted(_) => "promoted",
        Change::Steered(_) => "steered",
        Change::Withdrawn(_) => "withdrawn",
        Change::Resumed(_) => "resumed",
        Change::Branched { .. } => "branched",
        Change::ToolSettled { .. } => "tool_settled",
        Change::Source { .. } => "source",
        Change::Answer { .. } => "answer",
        Change::GuestRejected(_) => "guest_rejected",
        Change::BatchRejected { .. } => "batch_rejected",
        Change::Reserved(_) => "reserved",
        Change::ResponseBound { .. } => "response_bound",
        Change::NotSent(_) => "not_sent",
        Change::ReplacementApproved(_) => "replacement_approved",
        Change::Prepared { .. } => "prepared",
        Change::CallsAccepted { .. } => "calls_accepted",
        Change::Usage { .. } => "usage",
        Change::LateUsage(_) => "late_usage",
        Change::GuestWaiting { .. } => "guest_waiting",
        Change::GuestSettled { .. } => "guest_settled",
        Change::GuestComplete => "guest_complete",
        Change::StopRequested => "stop_requested",
        Change::Failed { .. } => "failed",
        Change::Stopped => "stopped",
        Change::ReconciliationRequired => "reconciliation_required",
        Change::Http429(_) => "http_429",
    }
}

impl Journal {
    pub(crate) fn deliveries(&self, observed: &[Cursor]) -> Result<DeliveryReport, Error> {
        let mut first = HashMap::new();
        for (index, cursor) in observed.iter().enumerate() {
            let position = self.position(Some(cursor))?;
            // Position zero is a valid starting point, never an event.
            if position == 0 {
                return Err(Error::ExpiredCursor);
            }
            first
                .entry(position)
                .and_modify(|(_, repeated)| *repeated = true)
                .or_insert((index + 1, false));
        }
        let distinct = first.len();
        let mut repeated: Vec<_> = first
            .into_values()
            .filter_map(|(index, seen_again)| seen_again.then_some(index))
            .collect();
        repeated.sort_unstable();
        Ok(DeliveryReport {
            deliveries: observed.len(),
            distinct,
            repeated,
        })
    }

    pub(crate) fn delivery_kind(&self, cursor: &Cursor) -> Result<&'static str, Error> {
        let index = self
            .position(Some(cursor))?
            .checked_sub(1)
            .ok_or(Error::ExpiredCursor)?;
        let event = self.events.get(index).ok_or(Error::ExpiredCursor)?;
        Ok(event_kind(&event.change))
    }

    pub(crate) fn trace_json(
        &self,
        after: Option<&Cursor>,
        through: Option<&Cursor>,
    ) -> Result<Vec<u8>, Error> {
        let start = self.position(after)?;
        let end = match through {
            Some(cursor) => self.position(Some(cursor))?,
            None => self.events.len(),
        };
        let selected = self.events.get(start..end).ok_or(Error::ExpiredCursor)?;
        if selected.len() > 256 {
            return Err(Error::Denied);
        }

        // Assign aliases in order of first appearance within the window.
        // An unavailable parent is null, never a raw ID or an absolute offset.
        let mut turns = HashMap::new();
        let mut commands = HashMap::new();
        let mut evidence = HashMap::new();
        let mut reservation = None;
        let mut events = Vec::with_capacity(selected.len());
        let mut commit = 0;
        let mut last = None;
        for event in selected {
            let seq = events.len() + 1;
            if last != Some(event.revision) {
                commit += 1;
                last = Some(event.revision);
            }
            let next = turns.len() + 1;
            let turn = event.turn.map(|id| *turns.entry(id).or_insert(next));
            let mut links = Vec::new();
            match &event.change {
                Change::Accepted(id) => {
                    commands.insert(*id, seq);
                }
                Change::Promoted(id)
                | Change::Steered(id)
                | Change::Withdrawn(id)
                | Change::Resumed(id) => {
                    links.push(commands.get(id).copied());
                }
                Change::Branched { from } => {
                    let parent = self.position(Some(from))?;
                    links.push(parent.checked_sub(start).filter(|n| *n > 0));
                }
                Change::ToolSettled { evidence: id } => {
                    evidence.insert(*id, seq);
                }
                Change::Source { evidence: id, .. } => {
                    links.push(evidence.get(id).copied());
                }
                Change::Answer { cites, .. } => {
                    links.extend(cites.iter().map(|id| evidence.get(id).copied()));
                }
                Change::Reserved(_) => {
                    reservation = Some(seq);
                }
                Change::ResponseBound { .. } => {
                    links.push(reservation);
                }
                Change::LateUsage(report) => {
                    let reservation = self.position(Some(&report.reserved_cursor))?;
                    links.push(reservation.checked_sub(start).filter(|n| *n > 0));
                }
                _ => {}
            }
            events.push(Row {
                seq,
                commit,
                turn,
                kind: event_kind(&event.change),
                links,
            });
        }

        let rows = serde_json::to_vec(&events).map_err(|_| Error::Conflict)?;
        let trace = Trace {
            v: 1,
            kind: "trace",
            from_origin: start == 0,
            through_head: end == self.events.len(),
            events,
            blake3: blake3::hash(&rows).to_hex().to_string(),
        };
        let json = serde_json::to_vec(&trace).map_err(|_| Error::Conflict)?;
        if json.len() > 64 * 1024 {
            return Err(Error::Denied);
        }
        Ok(json)
    }
}
