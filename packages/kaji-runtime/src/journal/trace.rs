//! Allowlisted structural projection. Never serialize a Committed value here.
use super::*;
use crate::session::{DeliveryReport, TracePage};
use serde::Serialize;

const TRACE_EVENTS_MAX: usize = 256;
const TRACE_UPDATE_EVENTS_MAX: usize = 32;
const TRACE_BYTES_MAX: usize = 64 * 1024;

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
        Change::PreparationDiscarded => "preparation_discarded",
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
    pub(crate) fn trace_updates(&self, after: &Cursor) -> Result<Option<TracePage>, Error> {
        let start = self.position(Some(after))?;
        self.updates_from(start, TRACE_BYTES_MAX)
    }

    pub(super) fn updates_from(
        &self,
        start: usize,
        limit: usize,
    ) -> Result<Option<TracePage>, Error> {
        if start == self.events.len() {
            return Ok(None);
        }

        let mut end = start
            .saturating_add(TRACE_UPDATE_EVENTS_MAX)
            .min(self.events.len());
        loop {
            match self.trace_window(start, end, limit.min(TRACE_BYTES_MAX)) {
                Ok(json) => {
                    return Ok(Some(TracePage {
                        json,
                        through: self.cursor(end),
                        older: (start > 0).then(|| self.cursor(start)),
                    }));
                }
                Err(Error::Denied) if start + 1 < end => end = start + (end - start) / 2,
                Err(error) => return Err(error),
            }
        }
    }

    pub(crate) fn trace_page(&self, through: Option<&Cursor>) -> Result<TracePage, Error> {
        let end = match through {
            Some(cursor) => self.position(Some(cursor))?,
            None => self.events.len(),
        };
        let mut start = end.saturating_sub(TRACE_EVENTS_MAX);
        // An append changes through_head from true to false. Reserve that
        // extra byte now so a pinned page always starts at the same event.
        let limit = TRACE_BYTES_MAX - usize::from(end == self.events.len());
        loop {
            match self.trace_window(start, end, limit) {
                Ok(json) => {
                    return Ok(TracePage {
                        json,
                        through: self.cursor(end),
                        older: (start > 0).then(|| self.cursor(start)),
                    });
                }
                Err(Error::Denied) if start + 1 < end => start = end - (end - start) / 2,
                Err(error) => return Err(error),
            }
        }
    }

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
        self.trace_window(start, end, TRACE_BYTES_MAX)
    }

    fn trace_window(&self, start: usize, end: usize, limit: usize) -> Result<Vec<u8>, Error> {
        let selected = self.events.get(start..end).ok_or(Error::ExpiredCursor)?;
        if selected.len() > TRACE_EVENTS_MAX {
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
        if json.len() > limit {
            return Err(Error::Denied);
        }
        Ok(json)
    }
}
