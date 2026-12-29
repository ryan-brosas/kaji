//! Commit the complete waiting set before any child starts.
use super::{
    Program,
    ir::Image,
    vm::{Frame, Intent, Step, Vm},
};
use crate::actions::{Inspector, Ledger, Page};
use serde::{Deserialize, Serialize};

pub(crate) fn valid(raw: &str) -> bool {
    Program::parse(raw).is_some()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Progress {
    frame: Frame,
    waiting: Vec<Intent>,
    pub charged: u32,
    pub settled: Option<u32>,
}

impl Progress {
    pub(crate) fn waiting_for_pair(&self) -> bool {
        self.waiting.len() == 2
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum Advance {
    Suspend(Progress),
    Finish(
        String,
        Vec<Page>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")] bool,
    ),
}

impl Advance {
    /// Check each journal transition against the last committed wait. A
    /// complete frame alone cannot tell which receipt arrived last.
    pub(crate) fn follows(&self, prior: Option<&Progress>) -> bool {
        let waiting = prior.map_or(&[][..], |p| p.waiting.as_slice());
        let charged = prior.map_or(0, |p| p.charged);
        let Self::Suspend(next) = self else {
            return waiting.is_empty();
        };
        if let Some(ordinal) = next.settled {
            return next.charged == charged
                && waiting.len() == next.waiting.len() + 1
                && waiting
                    .iter()
                    .filter(|i| i.ordinal != ordinal)
                    .eq(&next.waiting);
        }
        waiting.is_empty()
            && (1..=2).contains(&next.waiting.len())
            && next.charged <= 32
            && next
                .waiting
                .iter()
                .map(|i| i.ordinal)
                .eq(charged..next.charged)
    }
}

#[cfg(test)]
pub(crate) fn advance(
    inspector: &mut Inspector,
    raw: &str,
    scope: &str,
    prior: Option<&Progress>,
    image: Option<&Image>,
) -> Result<Vec<(Advance, Ledger)>, &'static str> {
    advance_with_query(inspector, raw, scope, prior, image, &mut None)
}

// Only the saved-program runner supplies this one-use capability. It never
// enters the image, a journal frame or a file dispatch.
pub(crate) type Query<'a> = Option<Box<dyn FnOnce() -> Result<String, &'static str> + 'a>>;

pub(crate) fn advance_with_query(
    inspector: &mut Inspector,
    raw: &str,
    scope: &str,
    prior: Option<&Progress>,
    image: Option<&Image>,
    query: &mut Query<'_>,
) -> Result<Vec<(Advance, Ledger)>, &'static str> {
    // A saved program has no async owner. Drive the same slices inline.
    let mut vm = start(inspector, raw, scope, prior, image)?;
    loop {
        if let Some(changes) = run_slice(&mut vm, inspector, prior, image, query)? {
            return Ok(changes);
        }
    }
}

pub(crate) fn start(
    inspector: &mut Inspector,
    raw: &str,
    scope: &str,
    prior: Option<&Progress>,
    image: Option<&Image>,
) -> Result<Vm, &'static str> {
    if inspector.cancelled() {
        return Err("guest_cancelled");
    }
    let program = Program::parse(raw).ok_or("invalid_program")?;
    // The accepted outer call pins one image for the entire invocation.
    // Legacy calls without it remain inspectable, but cannot start or resume.
    let image = image.ok_or("missing_guest_image")?;
    if image.profile().inspector() {
        let trace = inspector
            .grant
            .as_ref()
            .and_then(|grant| grant.trace().ok());
        if trace.is_none() || trace != image.code.iter().find_map(super::ir::Op::inspector_handle) {
            return Err("guest_inspector_denied");
        }
    }
    if image.source != program.source {
        return Err("guest_source_mismatch");
    }
    if image.payloads != program.payloads {
        return Err("guest_payload_mismatch");
    }
    let vm = match prior {
        None if inspector.has_reservation() => return Err("guest_ledger_mismatch"),
        None => Vm::new(image, scope, inspector.remaining_calls())?,
        Some(saved) => {
            let vm = saved.frame.resume(image, scope, || inspector.cancelled())?;
            if saved.charged != vm.charged() || !vm.unsettled().eq(&saved.waiting) {
                return Err("guest_intent_mismatch");
            }
            let reserved = inspector.has_reservation();
            if vm.dispatch_state(saved.settled, reserved)? != inspector.remaining_calls() {
                return Err("guest_ledger_mismatch");
            }
            if reserved {
                let calls: Vec<_> = saved
                    .waiting
                    .iter()
                    .map(|i| (i.name.as_str(), i.arguments.as_str()))
                    .collect();
                if !inspector.matches_reservation(&calls) {
                    return Err("guest_ledger_mismatch");
                }
            }
            vm
        }
    };
    inspector
        .revalidate(vm.pages())
        .map_err(|_| "guest_evidence_revoked")?;
    #[cfg(all(test, target_os = "linux"))]
    if prior.is_some_and(|saved| saved.settled.is_some() && saved.waiting.len() == 1)
        && inspector.has_reservation()
    {
        crate::driver::guest_tests::pause_partial_join(inspector);
    }
    Ok(vm)
}

type Changes = Vec<(Advance, Ledger)>;

// None returns the same live VM to its owner, without a journal transition.
// Keep the original image and prior frame pinned until this step settles.
pub(crate) fn run_slice(
    vm: &mut Vm,
    inspector: &mut Inspector,
    prior: Option<&Progress>,
    image: Option<&Image>,
    query: &mut Query<'_>,
) -> Result<Option<Changes>, &'static str> {
    let image = image.ok_or("missing_guest_image")?;
    let intents = loop {
        // Only the previously committed frame can be resumed. Discard pure
        // work on stop, before publishing a new waiting set or result.
        if inspector.cancelled() {
            return Err("guest_cancelled");
        }
        let step = vm.run(image)?;
        if inspector.cancelled() {
            return Err("guest_cancelled");
        }
        match step {
            Step::Yield => {
                #[cfg(all(test, target_os = "linux"))]
                crate::driver::guest_tests::pause_at_yield(inspector);
                return Ok(None);
            }
            Step::ImportQuery => {
                let lookup = query.take().ok_or("import_unavailable")?;
                vm.accept_query(image, lookup()?)?;
            }
            Step::Waiting(intents) => break intents,
            Step::Complete(result) => {
                let output = serde_json::to_string(&result).map_err(|_| "invalid_guest_output")?;
                let pages = vm.pages().cloned().collect();
                return Ok(Some(vec![(
                    Advance::Finish(output, pages, vm.returned_report),
                    inspector.ledger(),
                )]));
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
        return Ok(Some(vec![(Advance::Suspend(frame), inspector.ledger())]));
    }
    if let [one] = intents.as_slice()
        && one.name == "duplicates"
    {
        let report = inspector
            .duplicates(&one.arguments)
            .map_err(|_| "guest_inspector_denied")?;
        vm.settle_duplicates(one.ordinal, report)?;
        let frame = Progress {
            frame: vm.snapshot()?,
            charged: vm.charged(),
            waiting: vec![],
            settled: Some(one.ordinal),
        };
        return Ok(Some(vec![(Advance::Suspend(frame), inspector.ledger())]));
    }
    let replies = match intents.as_slice() {
        [one] => {
            let outcome = inspector.guest_call(&one.name, &one.arguments);
            if inspector.has_reservation() {
                return Err("guest_cancelled");
            }
            vec![(0, outcome, inspector.ledger())]
        }
        [a, b] => inspector
            .pair([(&a.name, &a.arguments), (&b.name, &b.arguments)])
            .map_err(|_| "join_denied")?,
        _ => return Err("guest_fanout"),
    };
    if replies.is_empty() {
        return Err("guest_cancelled");
    }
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
    Ok(Some(changes))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_completion_keeps_its_wire_shape_without_report_evidence() {
        let legacy = r#"{"Finish":["{\"Ok\":true}",[]]}"#;
        let change: Advance = serde_json::from_str(legacy).unwrap();
        assert!(matches!(change, Advance::Finish(_, _, false)));
        assert_eq!(serde_json::to_string(&change).unwrap(), legacy);
    }

    #[test]
    fn partial_join_requires_the_matching_dispatch_ledger() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("demo"), "left\nright").unwrap();
        let open = || Inspector::open(root.path(), vec!["demo".into()]).unwrap();
        let source = r#"{
            for lane in kaji.join2(kaji.grep("left"), kaji.grep("right")).await? { lane?; }
            Ok(true)
        }"#;
        let raw = json!({"source":source}).to_string();
        let image = crate::guest::validate(&raw).unwrap();
        let step = |inspector: &mut Inspector, prior: Option<&Progress>| {
            advance(inspector, &raw, "scope", prior, Some(&image))
        };
        let mut inspector = open();
        // A call from before this invocation also counts against the turn.
        assert!(inspector.execute("read", "{}").is_err());
        let start = step(&mut inspector, None).unwrap();
        let Advance::Suspend(pair) = &start[0].0 else {
            panic!("expected two waiting searches")
        };
        let replies = step(&mut inspector, Some(pair)).unwrap();
        let (Advance::Suspend(partial), ledger) = &replies[0] else {
            panic!("missing first receipt")
        };
        let wire = serde_json::to_value((partial, ledger)).unwrap();
        assert_eq!(wire[1]["calls"], 3);
        let resume = |data| {
            let (progress, ledger): (Progress, Ledger) = serde_json::from_value(data).unwrap();
            let mut restored = open();
            restored.restore(ledger).unwrap();
            let result = step(&mut restored, Some(&progress));
            (restored, result)
        };
        for (key, value) in [
            ("reserved_lane", json!(null)),
            ("reserved_lane", json!(vec![0; 32])),
            ("calls", json!(2)),
            ("calls", json!(4)),
        ] {
            let mut broken = wire.clone();
            broken[1][key] = value;
            let before: Ledger = serde_json::from_value(broken[1].clone()).unwrap();
            let (restored, result) = resume(broken);
            assert_eq!(
                result.err(),
                Some("guest_ledger_mismatch"),
                "{key} left {} calls",
                restored.calls()
            );
            assert_eq!(restored.ledger(), before);
        }

        for ordinal in [None, Some(partial.waiting[0].ordinal)] {
            let mut broken = wire.clone();
            broken[0]["settled"] = json!(ordinal);
            let (restored, result) = resume(broken);
            assert_eq!(result.err(), Some("guest_intent_mismatch"));
            assert_eq!(&restored.ledger(), ledger);
        }

        let (restored, result) = resume(wire);
        let replies = result.unwrap();
        assert_eq!(replies.len(), 1);
        let Advance::Suspend(done) = &replies[0].0 else {
            panic!("missing second receipt")
        };
        assert_eq!(done.settled, Some(partial.waiting[0].ordinal));
        assert!(done.waiting.is_empty());
        assert_eq!(restored.calls(), 3);
        assert!(!restored.has_reservation());
    }

    #[test]
    fn restored_payload_search_rejects_any_input_drift_before_dispatch() {
        use crate::guest::validate;
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("demo"), "first\nneedle").unwrap();
        let mut inspector = Inspector::open(root.path(), vec!["demo".into()]).unwrap();
        let source = r#"{ Ok(kaji.grep(kaji.payload("query")).await?) }"#;
        let raw = json!({"source":source,"payloads":{"extra":"x","query":"needle"}}).to_string();
        let image = validate(&raw).unwrap();
        let first = advance(&mut inspector, &raw, "scope", None, Some(&image)).unwrap();
        let Advance::Suspend(saved) = &first[0].0 else {
            panic!("expected a pending search")
        };
        assert_eq!(saved.waiting[0].arguments, r#"{"query":"needle"}"#);
        let wire = serde_json::to_vec(&(saved, image)).unwrap();
        let (saved, image): (Progress, Image) = serde_json::from_slice(&wire).unwrap();
        for changed in [
            raw.replace("needle", "first"),
            raw.replace("\"x\"", "\"y\""),
        ] {
            assert_eq!(
                advance(
                    &mut inspector,
                    &changed,
                    "scope",
                    Some(&saved),
                    Some(&image)
                ),
                Err("guest_payload_mismatch")
            );
            let other = validate(&changed).unwrap();
            assert_eq!(
                advance(
                    &mut inspector,
                    &changed,
                    "scope",
                    Some(&saved),
                    Some(&other)
                ),
                Err("stale_frame")
            );
            let mut tampered = image.clone();
            tampered.payloads = other.payloads;
            assert!(!tampered.verify());
            assert_eq!(inspector.calls(), 0);
        }
        let reordered = raw.replace(
            r#""extra":"x","query":"needle""#,
            r#""query":"needle","extra":"x""#,
        );
        assert_ne!(raw, reordered);
        let next = advance(
            &mut inspector,
            &reordered,
            "scope",
            Some(&saved),
            Some(&image),
        )
        .unwrap();
        let Advance::Suspend(settled) = &next[0].0 else {
            panic!("expected a settled search")
        };
        // The same inputs in Fabric's older encoding can settle the
        // restored frame without repeating the already completed search.
        let legacy =
            json!({"source":source, "strings":r#"{"query":"needle","extra":"x"}"#}).to_string();
        let done = advance(
            &mut inspector,
            &legacy,
            "scope",
            Some(settled),
            Some(&image),
        )
        .unwrap();
        let Advance::Finish(_, pages, _) = &done[0].0 else {
            panic!("expected completion")
        };
        assert_eq!(pages[0].items[0].line, 2);
        assert_eq!(inspector.calls(), 1);
    }

    #[test]
    fn a_pinned_file_input_survives_restart_without_adding_a_grant() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("sample"), "result").unwrap();
        std::fs::write(root.path().join("other"), "private").unwrap();
        let source = r#"{
            // kaji.payload("inComment") is not an input.
            let f = kaji.file(kaji.payload("file")).await?;
            Ok(kaji.read_at(f, 1, 1).await?)
        }"#;
        for name in ["sample", "other"] {
            let raw = json!({"source":source, "strings":{"file":name}}).to_string();
            let image = crate::guest::validate(&raw).unwrap();
            assert_eq!(image.cost.constant_bytes, name.len());
            let open = || Inspector::open(root.path(), vec!["sample".into()]).unwrap();
            let mut inspector = open();
            let mut prior = None;
            let mut intents = Vec::new();
            let mut remaining = 5;
            let output = loop {
                assert!(remaining > 0, "guest failed to finish");
                remaining -= 1;
                let mut steps =
                    advance(&mut inspector, &raw, "scope", prior.as_ref(), Some(&image)).unwrap();
                let (step, ledger) = steps.pop().unwrap();
                let saved = match step {
                    Advance::Suspend(saved) => saved,
                    Advance::Finish(output, _, _) => {
                        break serde_json::from_str::<serde_json::Value>(&output).unwrap();
                    }
                };
                if let Some(intent) = saved.waiting.first() {
                    intents.push(intent.name.clone());
                    if intent.name == "find" {
                        let changed = json!({"source":source, "strings":{"file":"unknown"}});
                        let changed = changed.to_string();
                        assert_eq!(
                            advance(
                                &mut inspector,
                                &changed,
                                "scope",
                                Some(&saved),
                                Some(&image)
                            ),
                            Err("guest_payload_mismatch")
                        );
                        assert_eq!(inspector.calls(), 0);
                    }
                }
                let wire = serde_json::to_vec(&(saved, ledger)).unwrap();
                let (saved, ledger) = serde_json::from_slice(&wire).unwrap();
                inspector = open();
                inspector.restore(ledger).unwrap();
                prior = Some(saved);
            };
            if name == "sample" {
                assert_eq!(intents, ["find", "read"]);
                assert_eq!(output["Ok"]["text"], "result");
            } else {
                assert_eq!(intents, ["find"]);
                assert_eq!(output, json!({"Err":"missing_file"}));
            }
            assert_eq!(inspector.calls(), intents.len());
        }
    }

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
    fn page_info_still_requires_the_inspector_grant_before_any_call() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("demo"), "needle").unwrap();
        let mut inspector = Inspector::open(root.path(), vec!["demo".into()]).unwrap();
        let trace = "a".repeat(64);
        let source = format!(
            r#"{{
            let f=kaji.file("demo").await?;
            let p=kaji.read(f,1).await?;
            Ok((p.complete,kaji.duplicates({trace:?}).await?))
        }}"#
        );
        let raw = json!({"source":source}).to_string();
        let image =
            crate::guest::check::compile_inspector(&source, Default::default(), &trace).unwrap();
        assert_eq!(image.profile(), crate::guest::ir::Profile::InspectorV2);
        assert_eq!(
            advance(&mut inspector, &raw, "scope", None, Some(&image)),
            Err("guest_inspector_denied")
        );
        assert_eq!(inspector.calls(), 0);
    }

    #[test]
    fn pending_continuation_survives_restart_but_rejects_changed_source() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("demo");
        std::fs::write(&file, "first\nsecond\nthird").unwrap();
        let open = || Inspector::open(root.path(), vec!["demo".into()]).unwrap();
        let source = r#"{ let f=kaji.file("demo").await?;
            let first=kaji.read(f,1).await?;
            Ok(kaji.read_next(first,2).await?) }"#;
        let raw = json!({"source":source}).to_string();
        let image = crate::guest::check::compile(source).unwrap();
        let mut inspector = open();
        let mut prior = None;
        for _ in 0..5 {
            let steps =
                advance(&mut inspector, &raw, "scope", prior.as_ref(), Some(&image)).unwrap();
            let Advance::Suspend(progress) = &steps[0].0 else {
                panic!("expected a suspended program")
            };
            prior = Some(progress.clone());
        }
        assert_eq!(inspector.calls(), 2);
        let wire = serde_json::to_vec(&(prior, inspector.ledger())).unwrap();
        let resume = || {
            let (saved, ledger): (Progress, Ledger) = serde_json::from_slice(&wire).unwrap();
            let mut inspector = open();
            inspector.restore(ledger).unwrap();
            let changes = advance(&mut inspector, &raw, "scope", Some(&saved), Some(&image));
            (inspector, changes)
        };
        let (mut resumed, changes) = resume();
        let Advance::Suspend(progress) = &changes.unwrap()[0].0 else {
            panic!("missing receipt")
        };
        let finished = advance(&mut resumed, &raw, "scope", Some(progress), Some(&image)).unwrap();
        let Advance::Finish(_, pages, _) = &finished[0].0 else {
            panic!("expected completion")
        };
        assert_eq!(pages[2].items[0].line, 2);
        assert_eq!(pages[2].text.as_deref(), Some("second\nthird"));
        assert_eq!(resumed.calls(), 3);

        std::fs::write(file, "first\nchanged").unwrap();
        let (resumed, changes) = resume();
        assert_eq!(changes, Err("guest_evidence_revoked"));
        assert_eq!(resumed.calls(), 2);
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
