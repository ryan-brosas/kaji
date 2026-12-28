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
            let kind = match &event.change {
                Change::Accepted(id) => {
                    commands.insert(*id, seq);
                    "accepted"
                }
                Change::Promoted(id)
                | Change::Steered(id)
                | Change::Withdrawn(id)
                | Change::Resumed(id) => {
                    links.push(commands.get(id).copied());
                    match event.change {
                        Change::Promoted(_) => "promoted",
                        Change::Steered(_) => "steered",
                        Change::Withdrawn(_) => "withdrawn",
                        _ => "resumed",
                    }
                }
                Change::Branched { from } => {
                    let parent = self.position(Some(from))?;
                    links.push(parent.checked_sub(start).filter(|n| *n > 0));
                    "branched"
                }
                Change::ToolSettled { evidence: id } => {
                    evidence.insert(*id, seq);
                    "tool_settled"
                }
                Change::Source { evidence: id, .. } => {
                    links.push(evidence.get(id).copied());
                    "source"
                }
                Change::Answer { cites, .. } => {
                    links.extend(cites.iter().map(|id| evidence.get(id).copied()));
                    "answer"
                }
                Change::GuestRejected(_) => "guest_rejected",
                Change::BatchRejected { .. } => "batch_rejected",
                Change::Reserved(_) => {
                    reservation = Some(seq);
                    "reserved"
                }
                Change::ResponseBound { .. } => {
                    links.push(reservation);
                    "response_bound"
                }
                Change::NotSent(_) => "not_sent",
                Change::ReplacementApproved(_) => "replacement_approved",
                Change::Prepared { .. } => "prepared",
                Change::CallsAccepted { .. } => "calls_accepted",
                Change::Usage { .. } => "usage",
                Change::LateUsage(report) => {
                    let reservation = self.position(Some(&report.reserved_cursor))?;
                    links.push(reservation.checked_sub(start).filter(|n| *n > 0));
                    "late_usage"
                }
                Change::GuestWaiting { .. } => "guest_waiting",
                Change::GuestSettled { .. } => "guest_settled",
                Change::GuestComplete => "guest_complete",
                Change::StopRequested => "stop_requested",
                Change::Failed { .. } => "failed",
                Change::Stopped => "stopped",
                Change::ReconciliationRequired => "reconciliation_required",
                Change::Http429(_) => "http_429",
            };
            events.push(Row {
                seq,
                commit,
                turn,
                kind,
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
