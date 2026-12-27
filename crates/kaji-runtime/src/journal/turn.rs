use super::*;
use crate::{
    actions::{Ledger, Page},
    context::Exchange,
    model::stream::{Call, Terminal},
    session::EvidenceId,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Turn {
    pub batches: Vec<Batch>,
    pub ledger: Ledger,
    pub attempts: usize,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Batch {
    calls: Vec<Call>,
    pages: Vec<(EvidenceId, Page)>,
}
impl Turn {
    pub fn pending(&self) -> Option<&Call> {
        let batch = self.batches.last()?;
        batch.calls.get(batch.pages.len())
    }
    pub fn exchanges(&self) -> Result<Vec<Exchange>, Error> {
        self.batches
            .iter()
            .map(|batch| {
                let calls = batch
                    .calls
                    .iter()
                    .map(|c| (c.wire_id.clone(), c.name.clone(), c.arguments.clone()))
                    .collect();
                let results = batch
                    .calls
                    .iter()
                    .zip(&batch.pages)
                    .map(|(c, (_, page))| {
                        Ok((
                            c.wire_id.clone(),
                            serde_json::to_string(page).map_err(|_| Error::Conflict)?,
                        ))
                    })
                    .collect::<Result<_, Error>>()?;
                Ok(Exchange { calls, results })
            })
            .collect()
    }
    pub fn pages(&self) -> impl Iterator<Item = &Page> {
        self.batches
            .iter()
            .flat_map(|b| b.pages.iter().map(|(_, page)| page))
    }
    pub fn citations(&self) -> Vec<EvidenceId> {
        self.batches
            .iter()
            .flat_map(|b| {
                b.pages
                    .iter()
                    .filter(|(_, page)| page.text.is_some())
                    .map(|(id, _)| *id)
            })
            .collect()
    }
}

impl Journal {
    pub(super) fn prepared(
        &mut self,
        turn: TurnId,
        attempt: u64,
        bytes: usize,
        digest: String,
        ledger: Ledger,
    ) -> Result<(), Error> {
        if self.turn.attempts >= 8 || self.turn.pending().is_some() {
            return Err(Error::Conflict);
        }
        self.reserve(turn, attempt)?;
        self.turn.attempts += 1;
        self.turn.ledger = ledger;
        self.append(self.head(), Some(turn), Change::Prepared { bytes, digest });
        Ok(())
    }
    pub(super) fn terminal(&mut self, turn: TurnId, terminal: Terminal) -> Result<(), Error> {
        if !self.reserved || self.status != Status::Running(turn) {
            return Err(Error::Conflict);
        }
        let revision = Revision(self.head().0 + 1);
        if let Some((input, output)) = terminal.usage {
            self.append(revision, Some(turn), Change::Usage { input, output });
        }
        if terminal.calls.is_empty() || self.stopping {
            self.finish(turn, Ok(terminal.text), revision);
        } else {
            self.reserved = false;
            let count = terminal.calls.len();
            if self
                .turn
                .batches
                .iter()
                .map(|b| b.calls.len())
                .sum::<usize>()
                + count
                > 16
            {
                self.finish(turn, Err("operation_limit".into()), revision);
            } else {
                self.turn.batches.push(Batch {
                    calls: terminal.calls,
                    pages: vec![],
                });
                self.append(revision, Some(turn), Change::CallsAccepted { count });
            }
        }
        Ok(())
    }
    pub(super) fn tool(&mut self, turn: TurnId, page: Page, ledger: Ledger) -> Result<(), Error> {
        if self.status != Status::Running(turn) || self.turn.pending().is_none() {
            return Err(Error::Conflict);
        }
        let evidence = EvidenceId(self.events.len() as u128 + 1);
        self.turn.ledger = ledger;
        self.turn
            .batches
            .last_mut()
            .ok_or(Error::Conflict)?
            .pages
            .push((evidence, page));
        let revision = Revision(self.head().0 + 1);
        self.append(revision, Some(turn), Change::ToolSettled { evidence });
        if self.turn.pending().is_none() {
            self.apply_steering(revision, turn);
        }
        Ok(())
    }
}
