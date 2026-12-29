#[cfg(feature = "guest")]
mod repeat;
use super::*;
use crate::{
    actions::{Ledger, Page},
    context::Exchange,
    model::stream::{Call, Terminal, TokenUsage},
    session::EvidenceId,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Turn {
    pub batches: Vec<Batch>,
    #[cfg(feature = "guest")]
    #[serde(default)]
    pub guest: Option<crate::guest::execute::Progress>,
    pub ledger: Ledger,
    pub attempts: usize,
    /// Complete exchanges absent from the latest prepared request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omitted: Option<usize>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Batch {
    calls: Vec<Call>,
    results: Vec<Outcome>,
    // Only the immediate sibling can finish before the pending call.
    // Keep the prefix in wire order, including across a checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ahead: Option<Outcome>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    rejected: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Outcome {
    content: String,
    pages: Vec<(EvidenceId, Page)>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    returned_report: bool,
}
impl Turn {
    pub(crate) const MAX_ATTEMPTS: usize = 8;

    pub(crate) fn repairs_left(&self) -> usize {
        2usize.saturating_sub(self.batches.iter().filter(|b| b.rejected).count())
    }
    /// A tool batch needs another request to consume its results. Reserve
    /// the final slot when a full four-call batch could no longer fit.
    pub(crate) fn answer_only(&self) -> bool {
        self.attempts >= Self::MAX_ATTEMPTS - 1 || !self.fits(4)
    }
    fn fits(&self, count: usize) -> bool {
        self.batches.iter().map(|b| b.calls.len()).sum::<usize>() + count <= 16
    }
    pub fn pending(&self) -> Option<&Call> {
        let batch = self.batches.last()?;
        batch.calls.get(batch.results.len())
    }
    pub(crate) fn read_pair(&self) -> Option<&[Call; 2]> {
        let batch = self.batches.last()?;
        let pair = batch.calls.get(batch.results.len()..)?.first_chunk::<2>()?;
        (batch.ahead.is_none() && pair.iter().all(|call| call.name == "read")).then_some(pair)
    }
    pub(crate) fn pending_read(&self) -> bool {
        self.pending().is_some_and(|call| {
            call.name == "duplicates" || crate::actions::CATALOG.contains(&call.name.as_str())
        })
    }
    pub fn exchanges(&self) -> Result<Vec<Exchange>, Error> {
        (0..self.batches.len()).map(|i| self.exchange(i)).collect()
    }

    pub(crate) fn exchange(&self, index: usize) -> Result<Exchange, Error> {
        let batch = self.batches.get(index).ok_or(Error::Conflict)?;
        if batch.ahead.is_some() {
            return Err(Error::Conflict);
        }
        let calls = batch
            .calls
            .iter()
            .map(|c| {
                (
                    c.wire_id.clone(),
                    c.name.clone(),
                    c.arguments.clone(),
                    c.wire_arguments.clone(),
                )
            })
            .collect();
        let results = batch
            .calls
            .iter()
            .zip(&batch.results)
            .map(|(call, result)| (call.wire_id.clone(), result.content.clone()))
            .collect();
        Ok(Exchange { calls, results })
    }

    /// Bind the whole cut, including applied steering, provider call IDs,
    /// original outcomes, page revisions and evidence IDs. A later cut
    /// cannot be substituted when the host asks to expand this range.
    pub(crate) fn fold(
        &self,
        owner: (SessionId, TurnId),
        prompt: &str,
        exchanges: usize,
    ) -> Result<crate::session::ContextFold, &'static str> {
        if exchanges == 0 || exchanges >= self.batches.len() {
            return Err("invalid_fold");
        }
        let prefix = &self.batches[..exchanges];
        let mut hash = blake3::Hasher::new_derive_key("kaji private turn fold v1");
        serde_json::to_writer(&mut hash, &(owner, prompt, exchanges, &self.batches))
            .map_err(|_| "invalid_fold")?;
        Ok(crate::session::ContextFold {
            session: owner.0,
            turn: owner.1,
            exchanges,
            calls: prefix.iter().map(|b| b.calls.len()).sum(),
            evidence: prefix
                .iter()
                .flat_map(|b| &b.results)
                .flat_map(|o| o.pages.iter().map(|(id, _)| *id))
                .collect(),
            digest: hash.finalize().to_hex().to_string(),
        })
    }

    pub fn pages(&self) -> impl Iterator<Item = &Page> {
        self.batches
            .iter()
            .flat_map(|b| b.results.iter().chain(&b.ahead))
            .flat_map(|o| o.pages.iter().map(|(_, page)| page))
    }
    fn visible_results(&self) -> impl Iterator<Item = &Outcome> {
        self.batches
            .iter()
            .skip(self.omitted.unwrap_or_default())
            .flat_map(|b| &b.results)
    }

    pub(crate) fn has_answer_evidence(&self) -> bool {
        self.visible_results().any(|result| {
            result.returned_report || result.pages.iter().any(|(_, page)| page.text.is_some())
        })
    }

    pub fn citations(&self) -> Vec<EvidenceId> {
        self.visible_results()
            .flat_map(|result| {
                result
                    .pages
                    .iter()
                    .filter(|(_, page)| page.text.is_some())
                    .map(|(id, _)| *id)
            })
            .collect()
    }

    /// Only expose a read when its complete page was part of that call's
    /// tool result. Guest code may discard successful reads.
    pub(crate) fn returned_reads(&self) -> Result<Vec<(EvidenceId, &Page)>, Error> {
        use serde_json::Value;

        fn contains_page(value: &Value, page: &Value) -> bool {
            match value {
                Value::Object(fields) => {
                    value == page || fields.values().any(|field| contains_page(field, page))
                }
                Value::Array(items) => items.iter().any(|item| contains_page(item, page)),
                _ => false,
            }
        }

        let mut returned = Vec::new();
        for result in self.batches.iter().flat_map(|batch| &batch.results) {
            let output = serde_json::from_str(&result.content).map_err(|_| Error::Conflict)?;
            for (id, page) in &result.pages {
                if page.text.is_some()
                    && contains_page(
                        &output,
                        &serde_json::to_value(page).map_err(|_| Error::Conflict)?,
                    )
                {
                    returned.push((*id, page));
                }
            }
        }
        Ok(returned)
    }
}

impl Journal {
    pub(super) fn charge_preparation(&mut self, turn: TurnId, bytes: usize) -> Result<(), Error> {
        if self.commit_version != 2
            || self.status != Status::Running(turn)
            || self.reserved
            || self.turn.pending().is_some()
            || self.turn.pages().next().is_none()
        {
            return Err(Error::Conflict);
        }
        self.turn_mut()
            .ledger
            .charge_recheck(bytes)
            .map_err(|_| Error::Conflict)
    }

    pub(super) fn prepared(
        &mut self,
        turn: TurnId,
        attempt: u64,
        (bytes, digest): (usize, String),
        ledger: Ledger,
        omitted: Option<usize>,
        steering: Option<CommandId>,
    ) -> Result<(), Error> {
        if self.turn.attempts >= Turn::MAX_ATTEMPTS
            || self.turn.pending().is_some()
            || steering.is_some_and(|id| self.next_steer(turn).map(|s| s.0) != Some(id))
            || omitted.is_some_and(|n| n == 0 || n >= self.turn.batches.len())
        {
            return Err(Error::Conflict);
        }
        self.reserve(turn, attempt)?;
        if steering.is_some() {
            self.apply_steering(self.head(), turn);
        }
        let state = self.turn_mut();
        state.attempts += 1;
        state.omitted = omitted;
        state.ledger = ledger;
        self.append(self.head(), Some(turn), Change::Prepared { bytes, digest });
        Ok(())
    }

    pub(super) fn http_429(
        &mut self,
        turn: TurnId,
        observation: crate::session::Http429,
    ) -> Result<(), Error> {
        // A bound response came from a successful stream, never a 429.
        if self
            .outstanding()?
            .is_some_and(|a| a.response_digest.is_some())
        {
            return Err(Error::Conflict);
        }
        let revision = self.record_usage(turn, None)?;
        self.append(revision, Some(turn), Change::Http429(observation));
        self.reconcile(turn, revision);
        Ok(())
    }

    // Token counts can arrive before stream completion. Commit them
    // alongside the decision so replay never sees half of the outcome.
    pub(super) fn model_failure(
        &mut self,
        turn: TurnId,
        code: &str,
        usage: TokenUsage,
    ) -> Result<(), Error> {
        let revision = self.record_usage(turn, Some(usage))?;
        if code == "interrupted" {
            self.reconcile(turn, revision);
        } else {
            self.finish(turn, Err(code.into()), revision);
        }
        Ok(())
    }

    pub(super) fn reject_batch(
        &mut self,
        turn: TurnId,
        usage: Option<TokenUsage>,
        diagnostic: Option<crate::session::Diagnostic>,
    ) -> Result<(), Error> {
        let revision = self.record_usage(turn, usage)?;
        if let Some(error) = diagnostic {
            self.append(revision, Some(turn), Change::GuestRejected(error));
        }
        self.finish(turn, Err("invalid_call".into()), revision);
        Ok(())
    }
    /// Close every sibling in order, without creating a dispatchable
    /// pending call or a receipt. Reprojection uses the original arguments.
    pub(super) fn feedback(
        &mut self,
        turn: TurnId,
        terminal: Terminal,
        diagnostic: Option<crate::session::Diagnostic>,
    ) -> Result<(), Error> {
        let count = terminal.calls.len();
        let remaining = self
            .turn
            .repairs_left()
            .checked_sub(1)
            .ok_or(Error::Conflict)?;
        if count == 0 || !self.turn.fits(count) {
            return self.reject_batch(turn, terminal.usage, diagnostic);
        }
        let revision = self.record_usage(turn, terminal.usage)?;
        self.reserved = false;
        let content = match diagnostic {
            Some(d) => {
                let explanation = format!(
                    "No calls ran. {} at bytes {}..{} expected {}. {} Submit a corrected program. Try one simple read at a time.",
                    d.code, d.start, d.end, d.expected, d.hint
                );
                self.append(revision, Some(turn), Change::GuestRejected(d));
                serde_json::json!({"Err":explanation}).to_string()
            }
            None => crate::context::DIRECT_REJECTION.to_owned(),
        };
        let results = vec![
            Outcome {
                content,
                pages: vec![],
                returned_report: false,
            };
            count
        ];
        self.turn_mut().batches.push(Batch {
            calls: terminal.calls,
            results,
            ahead: None,
            rejected: true,
        });
        self.append(
            revision,
            Some(turn),
            Change::BatchRejected { count, remaining },
        );
        self.apply_steering(revision, turn);
        Ok(())
    }

    fn record_usage(&mut self, turn: TurnId, usage: Option<TokenUsage>) -> Result<Revision, Error> {
        if !self.reserved || self.status != Status::Running(turn) {
            return Err(Error::Conflict);
        }
        let revision = Revision(self.head().0 + 1);
        if let Some(TokenUsage(input, output, cache)) = usage {
            self.append(
                revision,
                Some(turn),
                Change::Usage {
                    input,
                    output,
                    cache,
                },
            );
        }
        Ok(revision)
    }

    pub(super) fn terminal(&mut self, turn: TurnId, terminal: Terminal) -> Result<(), Error> {
        let revision = self.record_usage(turn, terminal.usage)?;
        if terminal.calls.is_empty() || self.stopping {
            self.finish(turn, Ok(terminal.text), revision);
        } else {
            self.reserved = false;
            let count = terminal.calls.len();
            if !self.turn.fits(count) {
                self.finish(turn, Err("operation_limit".into()), revision);
            } else {
                self.turn_mut().batches.push(Batch {
                    calls: terminal.calls,
                    results: vec![],
                    ahead: None,
                    rejected: false,
                });
                self.append(revision, Some(turn), Change::CallsAccepted { count });
            }
        }
        Ok(())
    }
    // Search hits settle too, but only a read has a citable excerpt. Keep
    // excerpt bytes and capability handles out of the public session feed.
    fn tool_settled(&mut self, turn: TurnId, revision: Revision) -> EvidenceId {
        let evidence = EvidenceId(self.events.len() as u128 + 1);
        self.append(revision, Some(turn), Change::ToolSettled { evidence });
        evidence
    }

    fn settle_page(&mut self, turn: TurnId, revision: Revision, page: Page) -> (EvidenceId, Page) {
        let evidence = self.tool_settled(turn, revision);
        if let (Some(text), [span]) = (&page.text, page.items.as_slice()) {
            self.append(
                revision,
                Some(turn),
                Change::Source {
                    evidence,
                    path: span.path.clone(),
                    first: span.line,
                    last: span.line + text.lines().count().saturating_sub(1),
                    start: span.start,
                    end: span.end,
                    revision: span.revision.clone(),
                },
            );
        }
        (evidence, page)
    }

    pub(super) fn tool(&mut self, turn: TurnId, page: Page, ledger: Ledger) -> Result<(), Error> {
        self.read_slot(turn, None, page, ledger)
    }

    pub(super) fn read_slot(
        &mut self,
        turn: TurnId,
        wire: Option<&str>,
        page: Page,
        ledger: Ledger,
    ) -> Result<(), Error> {
        let pending = self.turn.pending().ok_or(Error::Conflict)?;
        if self.status != Status::Running(turn)
            || !crate::actions::CATALOG.contains(&pending.name.as_str())
        {
            return Err(Error::Conflict);
        }
        let ahead = if let Some(id) = wire {
            let ahead = pending.wire_id != id;
            let call = if ahead {
                &self.turn.read_pair().ok_or(Error::Conflict)?[1]
            } else {
                pending
            };
            if call.name != "read"
                || call.wire_id != id
                || !ledger.proves_read(&self.turn.ledger, (id, &call.arguments), &page)
            {
                return Err(Error::Conflict);
            }
            ahead
        } else {
            false
        };
        let revision = Revision(self.head().0 + 1);
        let content = serde_json::to_string(&page).map_err(|_| Error::Conflict)?;
        let settled = self.settle_page(turn, revision, page);
        let outcome = Outcome {
            content,
            pages: vec![settled],
            returned_report: false,
        };
        if ahead {
            let state = self.turn_mut();
            state.ledger = ledger;
            state.batches.last_mut().ok_or(Error::Conflict)?.ahead = Some(outcome);
            return Ok(());
        }
        self.complete_tool(turn, revision, ledger, outcome)
    }

    pub(super) fn duplicates(
        &mut self,
        turn: TurnId,
        report: &crate::inspector::Duplicates,
        ledger: Ledger,
    ) -> Result<(), Error> {
        if self.status != Status::Running(turn)
            || self
                .turn
                .pending()
                .is_none_or(|call| call.name != "duplicates" || !report.matches(&call.arguments))
        {
            return Err(Error::Conflict);
        }
        let revision = Revision(self.head().0 + 1);
        let content = serde_json::to_string(report).map_err(|_| Error::Conflict)?;
        self.tool_settled(turn, revision);
        self.complete_tool(
            turn,
            revision,
            ledger,
            Outcome {
                content,
                pages: vec![],
                returned_report: true,
            },
        )
    }

    fn complete_tool(
        &mut self,
        turn: TurnId,
        revision: Revision,
        ledger: Ledger,
        outcome: Outcome,
    ) -> Result<(), Error> {
        let state = self.turn_mut();
        state.ledger = ledger;
        let batch = state.batches.last_mut().ok_or(Error::Conflict)?;
        batch.results.push(outcome);
        batch.results.extend(batch.ahead.take());
        if self.turn.pending().is_none() {
            self.apply_steering(revision, turn);
        }
        Ok(())
    }
}

#[cfg(feature = "guest")]
impl Journal {
    pub(super) fn guest(
        &mut self,
        turn: TurnId,
        change: crate::guest::execute::Advance,
        ledger: Ledger,
    ) -> Result<(), Error> {
        use crate::guest::execute::Advance;
        if self.status != Status::Running(turn)
            || self.turn.pending().is_none_or(|c| c.name != "fabric_exec")
            || !change.follows(self.turn.guest.as_ref())
        {
            return Err(Error::Conflict);
        }
        let revision = Revision(self.head().0 + 1);
        self.turn_mut().ledger = ledger;
        match change {
            Advance::Suspend(progress) => {
                let visible = match progress.settled {
                    Some(ordinal) => Change::GuestSettled { ordinal },
                    None => Change::GuestWaiting {
                        charged: progress.charged,
                    },
                };
                self.turn_mut().guest = Some(progress);
                self.append(revision, Some(turn), visible);
            }
            Advance::Finish(content, pages, returned_report) => {
                let mut evidence = Vec::new();
                for page in pages {
                    evidence.push(self.settle_page(turn, revision, page));
                }
                let state = self.turn_mut();
                state.guest = None;
                state
                    .batches
                    .last_mut()
                    .ok_or(Error::Conflict)?
                    .results
                    .push(Outcome {
                        content,
                        pages: evidence,
                        returned_report,
                    });
                self.append(revision, Some(turn), Change::GuestComplete);
                if self.turn.pending().is_none() {
                    self.apply_steering(revision, turn);
                }
            }
        }
        Ok(())
    }
}
