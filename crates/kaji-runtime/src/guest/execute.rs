//! Commit the complete waiting set before any child starts.
use super::{
    check,
    vm::{Intent, Step, Vm},
};
use crate::actions::{Inspector, Ledger, Page};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Program {
    source: String,
}

pub(crate) fn valid(raw: &str) -> bool {
    raw.len() <= 65536
        && serde_json::from_str::<Program>(raw)
            .is_ok_and(|program| check::compile(&program.source).is_ok())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Progress {
    frame: Vec<u8>,
    waiting: Vec<Intent>,
    pub charged: u32,
    pub settled: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum Advance {
    Suspend(Progress),
    Finish(String, Vec<Page>),
}

pub(crate) fn advance(
    inspector: &mut Inspector,
    raw: &str,
    scope: &str,
    prior: Option<&Progress>,
) -> Result<Vec<(Advance, Ledger)>, &'static str> {
    let program: Program = serde_json::from_str(raw).map_err(|_| "invalid_program")?;
    let image = check::compile(&program.source).map_err(|e| e.code)?;
    let mut vm = match prior {
        Some(saved) => Vm::restore(&image, scope, &saved.frame)?,
        None => Vm::new(
            &image,
            scope,
            32u32.saturating_sub(inspector.calls() as u32),
        )?,
    };
    for page in vm.pages() {
        inspector
            .revalidate(page)
            .map_err(|_| "guest_evidence_revoked")?;
    }
    let intents = loop {
        match vm.run(&image)? {
            Step::Yield => continue,
            Step::Waiting(intents) => break intents,
            Step::Complete(result) => {
                let output = serde_json::to_string(&result).map_err(|_| "invalid_guest_output")?;
                let pages = vm.pages().cloned().collect();
                return Ok(vec![(Advance::Finish(output, pages), inspector.ledger())]);
            }
        }
    };
    if prior.is_none_or(|saved| saved.waiting.is_empty()) {
        let frame = Progress {
            frame: vm.save()?,
            charged: vm.charged(),
            waiting: intents,
            settled: None,
        };
        return Ok(vec![(Advance::Suspend(frame), inspector.ledger())]);
    }
    if !prior.is_some_and(|saved| saved.waiting == intents && saved.charged == vm.charged()) {
        return Err("guest_intent_mismatch");
    }
    let replies = match intents.as_slice() {
        [one] => {
            let outcome = if inspector.has_reservation() {
                inspector.resume_lane(&one.name, &one.arguments)
            } else {
                inspector.execute(&one.name, &one.arguments)
            };
            vec![(0, outcome, inspector.ledger())]
        }
        [a, b] => inspector
            .pair([(&a.name, &a.arguments), (&b.name, &b.arguments)])
            .map_err(|_| "join_denied")?,
        _ => return Err("guest_fanout"),
    };
    let mut changes = Vec::new();
    let mut waiting = intents.clone();
    for (index, result, ledger) in replies {
        let ordinal = intents[index].ordinal;
        vm.settle(ordinal, result.map_err(|fault| format!("{fault:?}")))?;
        waiting.retain(|intent| intent.ordinal != ordinal);
        changes.push((
            Advance::Suspend(Progress {
                frame: vm.save()?,
                waiting: waiting.clone(),
                charged: vm.charged(),
                settled: Some(ordinal),
            }),
            ledger,
        ));
    }
    Ok(changes)
}
