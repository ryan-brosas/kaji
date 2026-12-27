//! Commit the complete waiting set before any child starts.
use super::{
    ir::Image,
    vm::{Frame, Intent, Step, Vm},
};
use crate::actions::{Inspector, Ledger, Page};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Program {
    pub(super) source: String,
}

pub(crate) fn valid(raw: &str) -> bool {
    raw.len() <= 65536
        && serde_json::from_str::<Program>(raw).is_ok_and(|program| program.source.len() <= 8192)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Progress {
    frame: Frame,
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
    image: Option<&Image>,
) -> Result<Vec<(Advance, Ledger)>, &'static str> {
    let program: Program = serde_json::from_str(raw).map_err(|_| "invalid_program")?;
    // The accepted outer call pins one image for the entire invocation.
    // Legacy calls without it remain inspectable, but cannot start or resume.
    let image = image.ok_or("missing_guest_image")?;
    if image.source != program.source {
        return Err("guest_source_mismatch");
    }
    let mut vm = match prior {
        None => Vm::new(image, scope, 32u32.saturating_sub(inspector.calls() as u32))?,
        Some(saved) => {
            let vm = saved.frame.resume(image, scope)?;
            if saved.charged != vm.charged() || !vm.unsettled().eq(&saved.waiting) {
                return Err("guest_intent_mismatch");
            }
            vm
        }
    };
    inspector
        .revalidate(vm.pages())
        .map_err(|_| "guest_evidence_revoked")?;
    let intents = loop {
        match vm.run(image)? {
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
            frame: vm.snapshot()?,
            charged: vm.charged(),
            waiting: intents,
            settled: None,
        };
        return Ok(vec![(Advance::Suspend(frame), inspector.ledger())]);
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
                frame: vm.snapshot()?,
                waiting: waiting.clone(),
                charged: vm.charged(),
                settled: Some(ordinal),
            }),
            ledger,
        ));
    }
    Ok(changes)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resumed_exact_read_revalidates_the_granted_revision_before_dispatch() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("demo");
        std::fs::write(&file, "first\nsecond").unwrap();
        let open = || Inspector::open(root.path(), vec!["demo".into()]).unwrap();
        let mut inspector = open();
        let source = r#"{ let f=kaji.file("demo").await?; Ok(kaji.read_at(f,2,1).await?) }"#;
        let raw = json!({"source":source}).to_string();
        let image = crate::guest::check::compile(source).unwrap();
        let mut prior = None;
        // Record the find intent, then its receipt, then the pending read.
        for _ in 0..3 {
            let steps =
                advance(&mut inspector, &raw, "scope", prior.as_ref(), Some(&image)).unwrap();
            let Advance::Suspend(saved) = &steps[0].0 else {
                panic!("expected a suspended program")
            };
            prior = Some(saved.clone());
        }
        let prior = prior.unwrap();
        assert_eq!(prior.waiting[0].name, "read");
        let saved = serde_json::to_vec(&(prior, inspector.ledger())).unwrap();
        let (saved, ledger): (Progress, Ledger) = serde_json::from_slice(&saved).unwrap();
        std::fs::write(file, "first\nchanged").unwrap();
        let mut resumed = open();
        resumed.restore(ledger).unwrap();
        assert_eq!(
            advance(&mut resumed, &raw, "scope", Some(&saved), Some(&image)),
            Err("guest_evidence_revoked")
        );
        assert_eq!(resumed.calls(), 1);
    }

    #[test]
    fn pending_calls_require_the_original_image_before_any_dispatch() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("demo"), "needle").unwrap();
        let mut inspector = Inspector::open(root.path(), vec!["demo".into()]).unwrap();
        let source = r#"{ Ok(kaji.grep("needle").await?) }"#;
        let raw = json!({"source":source}).to_string();
        let image = crate::guest::check::compile(source).unwrap();
        assert_eq!(
            advance(&mut inspector, &raw, "scope", None, None),
            Err("missing_guest_image")
        );
        let first = advance(&mut inspector, &raw, "scope", None, Some(&image)).unwrap();
        let Advance::Suspend(saved) = &first[0].0 else {
            panic!("expected a waiting frame")
        };
        let bytes = serde_json::to_vec(&(saved, image)).unwrap();
        let (restored, image): (Progress, Image) = serde_json::from_slice(&bytes).unwrap();
        let mut bad = image.clone();
        bad.code.clear();
        let mut no_intent = restored.clone();
        no_intent.waiting.clear();
        for (progress, pinned, expected) in [
            (saved, Some(&bad), "stale_frame"),
            (&restored, None, "missing_guest_image"),
            (&restored, Some(&bad), "stale_frame"),
            (&no_intent, Some(&image), "guest_intent_mismatch"),
        ] {
            assert_eq!(
                advance(&mut inspector, &raw, "scope", Some(progress), pinned),
                Err(expected)
            );
        }
        let other = raw.replace("needle", "other");
        assert_eq!(
            advance(
                &mut inspector,
                &other,
                "scope",
                Some(&restored),
                Some(&image)
            ),
            Err("guest_source_mismatch")
        );
        assert_eq!(inspector.calls(), 0);
        let next = advance(&mut inspector, &raw, "scope", Some(&restored), Some(&image)).unwrap();
        let Advance::Suspend(settled) = &next[0].0 else {
            panic!("expected a settled frame")
        };
        assert_eq!(settled.settled, Some(0));
        assert_eq!(inspector.calls(), 1);
    }
}
