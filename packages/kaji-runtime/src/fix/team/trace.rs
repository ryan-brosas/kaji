//! Project only the member's own receipts. Nothing in a row or position
//! should advance when a different member appends an unrelated command.
use super::{Action, Board, Receipt, denied, require, show};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{Error, ErrorKind, Result},
    path::Path,
};

const PAGE: usize = 64;

/// Read a local operator's structural trace through an optional inclusive
/// position. Recheck current membership even when reading an older page.
pub fn trace(dir: &Path, member: &str, board: &str, through: Option<&str>) -> Result<Value> {
    // A malformed private journal can include user input in a decoder error.
    let current = show(dir).map_err(|_| denied("cannot verify team board"))?;
    require(
        current.board == board && current.member(member),
        "invalid trace scope",
    )?;
    current.trace_page(member, None, through)
}

impl Board {
    pub(super) fn trace_page(
        &self,
        member: &str,
        binding: Option<&blake3::Hash>,
        through: Option<&str>,
    ) -> Result<Value> {
        let selected: Vec<_> = self
            .log
            .iter()
            .filter(|row| row.request.actor == member)
            .collect();
        let mut scope = blake3::Hasher::new_derive_key("kaji/team/1 trace position");
        scope.update(self.board.as_bytes());
        scope.update(&[0]);
        scope.update(member.as_bytes());
        if let Some(stamp) = binding {
            scope.update(&[0]);
            scope.update(stamp.as_bytes());
        }
        let cursor = |n: usize| {
            scope
                .clone()
                .update(&(n as u64).to_le_bytes())
                .finalize()
                .to_hex()
                .to_string()
        };
        // The validated board limits the scan to MAX_LOG + 1 positions.
        let end = match through {
            None => selected.len(),
            Some(value) => (0..=selected.len())
                .find(|n| cursor(*n) == value)
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid team trace cursor"))?,
        };
        let start = end.saturating_sub(PAGE);
        let events = rows(&selected[start..end]);
        let digest = blake3::hash(&serde_json::to_vec(&events)?);
        Ok(json!({
            "v":1, "kind":"team_trace", "through":cursor(end),
            "older":(start > 0).then(|| cursor(start)),
            "events":events, "blake3":digest.to_hex().as_str()
        }))
    }
}

fn rows(receipts: &[&Receipt]) -> Vec<Value> {
    use Action::*;

    let mut tasks = BTreeMap::new();
    // A message or plan revision identifies a thread. Link to its previous
    // visible action, never to an incoming message or an off-page revision.
    let mut threads = BTreeMap::new();
    let mut events = Vec::with_capacity(receipts.len());
    for receipt in receipts {
        let seq = events.len() + 1;
        let (kind, task, thread) = match &receipt.request.action {
            TransferLead { .. } => ("transfer_lead", None, None),
            Revoke { .. } => ("revoke", None, None),
            ReplaceReviewer { task, .. } => ("replace_reviewer", Some(task), None),
            LimitModels { .. } => ("limit_models", None, None),
            ReserveModels { task, .. } => ("reserve_models", Some(task), None),
            Assign { task, .. } => ("assign", Some(task), None),
            Unassign { task } => ("unassign", Some(task), None),
            Claim { task } => ("claim", Some(task), None),
            Release { task, .. } => ("release", Some(task), None),
            Plan { task, .. } => ("plan", Some(task), Some(receipt.revision)),
            Reject { task, plan, .. } => ("reject", Some(task), Some(*plan)),
            Approve { task, plan, .. } => ("approve", Some(task), Some(*plan)),
            Settle { plan, .. } => ("settle", None, Some(*plan)),
            RequestReview { task, plan, .. } => ("request_review", Some(task), Some(*plan)),
            Review { task, plan, .. } => ("review", Some(task), Some(*plan)),
            Complete { task, .. } => ("complete", Some(task), None),
            Message { .. } => ("message", None, Some(receipt.revision)),
            WithdrawMessage { message } => ("withdraw_message", None, Some(*message)),
            AdmitReview { message, .. } => ("admit_review", None, Some(*message)),
            Processed { message } => ("processed", None, Some(*message)),
            Reply { message, .. } => ("reply", None, Some(*message)),
        };
        let mut row = json!({"seq":seq, "kind":kind});
        if let Some(name) = task {
            let next = tasks.len() + 1;
            row["task"] = json!(tasks.entry(name).or_insert(next));
        }
        if let Some(thread) = thread
            && let Some(prior) = threads.insert(thread, seq)
        {
            row["link"] = json!(prior);
        }
        events.push(row);
    }
    events
}
