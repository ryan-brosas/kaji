use super::*;
use crate::{actions::Span, guest::check::compile};
use serde_json::json;

const MIXED: &str = r#"{
    let branch = kaji.grep("fn replay(").await?;
    let test = kaji.grep("fn runs_example(").await?;
    let mut pages = kaji.collector(2)?;
    for lane in kaji.join2(kaji.read(branch, 3), kaji.read(test, 3)).await? {
        match lane {
            Ok(page) => pages.push(page)?,
            Err(error) => return Err(error),
        }
    }
    Ok(pages)
}"#;

const DEPENDENT: &str = r#"{
    let line = kaji.grep("fn rejects_extra_arguments").await?;
    let page = kaji.read(line, 3).await?;
    Ok(page)
}"#;

fn page(handle: &str, body: Option<&str>) -> Page {
    Page {
        items: vec![Span {
            handle: handle.into(),
            path: "source.rs".into(),
            revision: "v1".into(),
            line: 23,
            start: 0,
            end: 4,
        }],
        text: body.map(str::to_owned),
        partial: vec![],
        complete: true,
        next: None,
    }
}

#[test]
fn sdk_search_restores_signatures_across_a_real_suspension() {
    let image = compile(
        r#"{
        let methods = kaji.sdk_search("read_next");
        let hit = kaji.grep("needle").await?;
        Ok(methods)
    }"#,
    )
    .unwrap();
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    let calls = waiting(&mut vm, &image);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "grep");
    let mut vm = restore(&vm, &image);
    vm.settle(0, Ok(page("hit", None))).unwrap();
    let mut vm = restore(&vm, &image);
    assert!(matches!(vm.run(&image).unwrap(), Step::Complete(Ok(value))
        if value[0].as_str().unwrap().starts_with("kaji.read_next(")));
    assert_eq!(vm.charged(), 1);
}

#[test]
fn page_info_branches_on_the_restored_receipt() {
    let image = compile(
        r#"{
        let hit=kaji.grep("x").await?;
        let p=kaji.read(hit,1).await?;
        let last=if p.complete { p } else { kaji.read_next(p,1).await? };
        Ok((last.line,last.end))
    }"#,
    )
    .unwrap();
    let mut vm = Vm::new(&image, "fixture", 3).unwrap();
    waiting(&mut vm, &image);
    vm.settle(0, Ok(page("hit", None))).unwrap();
    waiting(&mut vm, &image);
    let mut first = page("read", Some("one\n"));
    let mut done = restore(&vm, &image);
    done.settle(1, Ok(first.clone())).unwrap();
    let mut done = restore(&done, &image);
    assert_eq!(
        done.run(&image).unwrap(),
        Step::Complete(Ok(json!([23, 4])))
    );
    assert_eq!(done.charged(), 2);

    first.complete = false;
    first.next = Some("offset".into());
    first.partial.push(crate::actions::Partial::PageLimit);
    vm.settle(1, Ok(first)).unwrap();
    let mut vm = restore(&vm, &image);
    let calls = waiting(&mut vm, &image);
    assert_eq!(
        calls[0].arguments,
        json!({"handle":"offset","count":1}).to_string()
    );
    assert_eq!(waiting(&mut restore(&vm, &image), &image), calls);
    assert_eq!(vm.charged(), 3);
}

#[test]
fn page_info_does_not_make_imported_queries_replayable() {
    let source = r#"{ let q=kaji.import_query("docs.lookup").await?;
        let h=kaji.grep(q).await?; let p=kaji.read(h,1).await?; Ok(p.complete) }"#;
    let (image, _) =
        crate::guest::check::compile_bound(source, Default::default(), Some("docs.lookup"))
            .unwrap();
    assert_eq!(image.profile(), crate::guest::ir::Profile::ImportQueryV2);
    let mut vm = Vm::new(&image, "fixture", 3).unwrap();
    assert_eq!(vm.run(&image).unwrap(), Step::ImportQuery);
    vm.accept_query(&image, "needle".to_owned()).unwrap();
    waiting(&mut vm, &image);
    assert_eq!(
        Vm::restore(&image, "fixture", &vm.save().unwrap(), || false).unwrap_err(),
        "import_not_replayable"
    );
}

#[test]
fn saved_query_can_continue_in_memory_but_cannot_replay_from_bytes() {
    let source = r#"{ let q=kaji.import_query("docs.lookup").await?;
        let hit=kaji.grep(q).await?; Ok(kaji.read(hit,1).await?) }"#;
    let (image, _) =
        crate::guest::check::compile_bound(source, Default::default(), Some("docs.lookup"))
            .unwrap();
    let mut vm = Vm::new(&image, "scope", 3).unwrap();
    assert_eq!(vm.run(&image).unwrap(), Step::ImportQuery);
    vm.accept_query(&image, "needle".to_owned()).unwrap();
    assert!(vm.accept_query(&image, "again".to_owned()).is_err());
    let search = waiting(&mut vm, &image);
    assert_eq!(search[0].name, "grep");
    let frame = vm.snapshot().unwrap();
    assert_eq!(
        Vm::restore(&image, "scope", &vm.save().unwrap(), || false).unwrap_err(),
        "import_not_replayable"
    );
    let mut live = frame.resume(&image, "scope", || false).unwrap();
    live.settle(search[0].ordinal, Ok(page("match", None)))
        .unwrap();
    assert_eq!(waiting(&mut live, &image)[0].name, "read");
    assert_eq!(live.pages().count(), 1);
}

fn waiting(vm: &mut Vm, image: &Image) -> Vec<Intent> {
    loop {
        match vm.run(image).unwrap() {
            Step::Yield => continue,
            Step::Waiting(intents) => return intents,
            other => panic!("expected child intents, got {other:?}"),
        }
    }
}

fn restore(vm: &Vm, image: &Image) -> Vm {
    let saved = vm.save().unwrap();
    let restored = Vm::restore(image, "fixture", &saved, || false).unwrap();
    assert_eq!(restored.save().unwrap(), saved);
    restored
}

fn inspector_image(trace: &str) -> Image {
    let source = format!("{{ Ok(kaji.duplicates({trace:?}).await?) }}");
    crate::guest::check::compile_inspector(&source, Default::default(), trace).unwrap()
}

fn duplicates(trace: &str) -> Duplicates {
    Duplicates {
        trace: trace.to_owned(),
        repeated: vec![42],
        total: 1,
        truncated: false,
    }
}

#[test]
fn duplicate_receipt_replays_without_redispatch_or_file_evidence() {
    let trace = "a".repeat(64);
    let image = inspector_image(&trace);
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    let calls = waiting(&mut vm, &image);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "duplicates");
    assert_eq!(calls[0].arguments, json!({"trace":trace}).to_string());
    assert_eq!(vm.charged(), 1);

    vm = restore(&vm, &image);
    assert_eq!(waiting(&mut vm, &image), calls);
    let report = duplicates(&trace);
    vm.settle_duplicates(0, report.clone()).unwrap();
    vm = restore(&vm, &image);
    assert_eq!(vm.unsettled().count(), 0);
    let output = Step::Complete(Ok(json!(report)));
    assert_eq!(vm.run(&image).unwrap(), output);
    let mut replay = restore(&vm, &image);
    assert_eq!(replay.run(&image).unwrap(), output);
    assert!(replay.returned_report);
    assert_eq!(vm.pages().count(), 0);
}

#[test]
fn replay_rejects_a_report_marker_without_a_returned_report() {
    let image = compile("{ Ok(true) }").unwrap();
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    assert_eq!(vm.run(&image).unwrap(), Step::Complete(Ok(json!(true))));
    vm.returned_report = true;
    let frame = vm.save().unwrap();
    assert_eq!(
        Vm::restore(&image, "fixture", &frame, || false),
        Err("invalid_frame")
    );
}

fn pending_inspector() -> (Vm, Duplicates) {
    let trace = "a".repeat(64);
    let image = inspector_image(&trace);
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    waiting(&mut vm, &image);
    (vm, duplicates(&trace))
}

#[test]
fn duplicate_receipt_requires_available_memory() {
    let (mut vm, report) = pending_inspector();
    vm.bytes_left = 0;
    assert_eq!(vm.settle_duplicates(0, report), Err("memory_limit"));
}

#[test]
fn duplicate_receipt_charges_retained_bytes_once() {
    let (mut vm, report) = pending_inspector();
    let before = vm.bytes_left;
    let charged = serde_json::to_vec(&Ok::<_, String>(&report)).unwrap().len();
    vm.settle_duplicates(0, report.clone()).unwrap();
    assert_eq!(vm.bytes_left, before - charged);
    vm.settle_duplicates(0, report).unwrap();
    assert_eq!(vm.bytes_left, before - charged);
}

#[test]
fn a_settled_receipt_cannot_be_replaced() {
    let (mut vm, mut report) = pending_inspector();
    vm.settle_duplicates(0, report.clone()).unwrap();
    report.repeated = vec![43];
    assert_eq!(vm.settle_duplicates(0, report), Err("receipt_conflict"));
}

#[test]
fn duplicate_receipt_requires_matching_intent_and_valid_report() {
    let trace = "a".repeat(64);
    let image = inspector_image(&trace);
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    waiting(&mut vm, &image);
    let report = duplicates(&trace);
    assert_eq!(
        vm.settle_duplicates(1, report.clone()),
        Err("unknown_child")
    );
    assert_eq!(vm.settle(0, Ok(page("file", None))), Err("invalid_receipt"));

    let mut wrong_trace = report.clone();
    wrong_trace.trace = "b".repeat(64);
    let mut duplicate_position = report.clone();
    duplicate_position.repeated = vec![42, 42];
    duplicate_position.total = 2;
    let mut bad_total = report.clone();
    bad_total.total = 2;
    for invalid in [wrong_trace, duplicate_position, bad_total] {
        assert_eq!(vm.settle_duplicates(0, invalid), Err("invalid_receipt"));
        assert_eq!(vm.unsettled().count(), 1);
    }
    vm.settle_duplicates(0, report.clone()).unwrap();

    let file_image = compile(r#"{ Ok(kaji.grep("x").await?) }"#).unwrap();
    let mut file_vm = Vm::new(&file_image, "fixture", 1).unwrap();
    waiting(&mut file_vm, &file_image);
    assert_eq!(file_vm.settle_duplicates(0, report), Err("invalid_receipt"));
    file_vm.settle(0, Ok(page("hit", None))).unwrap();
}

#[test]
fn duplicate_receipt_is_revalidated_during_frame_restore() {
    let trace = "a".repeat(64);
    let image = inspector_image(&trace);
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    waiting(&mut vm, &image);
    let report = duplicates(&trace);
    vm.settle_duplicates(0, report.clone()).unwrap();

    let mut wrong_trace = report.clone();
    wrong_trace.trace = "b".repeat(64);
    let mut bad_total = report;
    bad_total.total = 2;
    for invalid in [wrong_trace, bad_total] {
        let mut corrupted = vm.clone();
        corrupted.receipts[0] = Some(Ok(Success::Duplicates(invalid)));
        assert_eq!(
            Vm::restore(&image, "fixture", &corrupted.save().unwrap(), || false),
            Err("invalid_receipt")
        );
    }
    let mut corrupted = vm.clone();
    corrupted.receipts[0] = Some(Ok(Success::Page(page("file", None))));
    assert_eq!(
        Vm::restore(&image, "fixture", &corrupted.save().unwrap(), || false),
        Err("invalid_receipt")
    );

    let saved = vm.save().unwrap();
    let mut wire: serde_json::Value = serde_json::from_slice(&saved[..saved.len() - 32]).unwrap();
    wire["receipts"][0]["Ok"]["extra"] = json!(true);
    let mut malformed = serde_json::to_vec(&wire).unwrap();
    malformed.extend_from_slice(blake3::hash(&malformed).as_bytes());
    assert_eq!(
        Vm::restore(&image, "fixture", &malformed, || false),
        Err("invalid_frame")
    );
}

#[test]
fn duplicate_value_survives_a_yield_and_restores_from_receipt() {
    let trace = "a".repeat(64);
    let source = format!(
        "{{ let report = kaji.duplicates({trace:?}).await?; {} Ok(report) }}",
        "1;".repeat(QUANTUM)
    );
    let image =
        crate::guest::check::compile_inspector(&source, Default::default(), &trace).unwrap();
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    waiting(&mut vm, &image);
    let report = duplicates(&trace);
    vm.settle_duplicates(0, report.clone()).unwrap();
    let mut yielded = false;
    loop {
        match vm.run(&image).unwrap() {
            Step::Yield => {
                yielded = true;
                vm = restore(&vm, &image);
            }
            step => {
                assert_eq!(step, Step::Complete(Ok(json!(report))));
                break;
            }
        }
    }
    assert!(yielded);
}

#[test]
fn duplicate_failure_uses_the_existing_receipt_path() {
    let image = inspector_image(&"a".repeat(64));
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    waiting(&mut vm, &image);
    vm.settle(0, Err("denied".into())).unwrap();
    vm = restore(&vm, &image);
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Err("denied".into()))
    );
    assert_eq!(vm.pages().count(), 0);
}

#[test]
fn mixed_reverse_join_restores_only_the_missing_lane() {
    let image = compile(MIXED).unwrap();
    assert_eq!(image.cost.children, 4);
    assert_eq!(Vm::new(&image, "fixture", 3).unwrap_err(), "guest_budget");
    let mut vm = Vm::new(&image, "fixture", 4).unwrap();
    for (ordinal, handle) in [(0, "branch"), (1, "test")] {
        let calls = waiting(&mut vm, &image);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "grep");
        assert_eq!(calls[0].ordinal, ordinal);
        vm = restore(&vm, &image);
        vm.settle(ordinal, Ok(page(handle, None))).unwrap();
        vm = restore(&vm, &image);
    }
    let pair = waiting(&mut vm, &image);
    assert_eq!(pair.len(), 2);
    assert_eq!(pair[0].name, "read");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&pair[0].arguments).unwrap(),
        json!({"handle":"branch","count":3})
    );
    assert_eq!(vm.charged(), 4);
    let left = page("l", Some("left"));
    let right = page("r", Some("right"));
    let fuel = vm.fuel;
    vm.settle(3, Ok(right.clone())).unwrap();
    let mut restored = restore(&vm, &image);
    restored.settle(3, Ok(right.clone())).unwrap();
    assert_eq!(
        restored.settle(3, Ok(left.clone())),
        Err("receipt_conflict")
    );
    assert_eq!(waiting(&mut restored, &image), pair[..1]);
    assert_eq!(restored.fuel, fuel);
    assert_eq!(restored.charged(), 4);
    restored.settle(2, Ok(left.clone())).unwrap();
    let mut restored = restore(&restored, &image);
    let complete = Step::Complete(Ok(json!([left, right])));
    assert_eq!(restored.run(&image).unwrap(), complete);
    assert_eq!(restore(&restored, &image).run(&image).unwrap(), complete);
    assert_eq!(restored.pages().count(), 4);
}

#[test]
fn exact_reads_replay_the_original_line_and_only_the_unsettled_lane() {
    let image = compile(
        r#"{
        let first = kaji.file("source.rs").await?;
        let second = kaji.file("source.rs").await?;
        let mut pages = kaji.collector(2)?;
        for lane in kaji.join2(kaji.read_at(first, 23, 8), kaji.read(second, 1)).await? {
            pages.push(lane?)?;
        }
        Ok(pages)
    }"#,
    )
    .unwrap();
    assert_eq!(image.cost.children, 4);
    assert_eq!(image.cost.parallel, 2);
    assert_eq!(image.cost.page_bytes, 16384);
    assert_eq!(image.cost.constant_bytes, 2 * "source.rs".len());
    let mut vm = Vm::new(&image, "fixture", 4).unwrap();
    for (ordinal, handle) in [(0, "a"), (1, "b")] {
        let calls = waiting(&mut vm, &image);
        assert_eq!(calls[0].name, "find");
        assert_eq!(calls[0].arguments, r#"{"glob":"source.rs"}"#);
        vm.settle(ordinal, Ok(page(handle, None))).unwrap();
        vm = restore(&vm, &image);
    }
    let pair = waiting(&mut vm, &image);
    assert_eq!(pair[0].name, "read");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&pair[0].arguments).unwrap(),
        json!({"handle":"a","line":23,"count":8})
    );
    let left = page("l", Some("line 23"));
    let right = page("r", Some("line 1"));
    vm.settle(3, Ok(right.clone())).unwrap();
    vm = restore(&vm, &image);
    assert_eq!(waiting(&mut vm, &image), pair[..1]);
    vm.settle(2, Ok(left.clone())).unwrap();
    vm = restore(&vm, &image);
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Ok(json!([left, right])))
    );
    assert_eq!(vm.charged(), 4);
}

#[test]
fn exact_file_requires_one_complete_matching_receipt() {
    let image = compile(r#"{ Ok(kaji.file("source.rs").await?) }"#).unwrap();
    for reason in ["incomplete_search", "ambiguous_file", "invalid_file"] {
        let mut vm = Vm::new(&image, "fixture", 1).unwrap();
        waiting(&mut vm, &image);
        let mut files = page("file", None);
        match reason {
            "incomplete_search" => files.complete = false,
            "ambiguous_file" => files.items.push(files.items[0].clone()),
            _ => files.items[0].path = "other.rs".into(),
        }
        vm.settle(0, Ok(files)).unwrap();
        assert_eq!(vm.run(&image).unwrap(), Step::Complete(Err(reason.into())));
    }
}

#[test]
fn collection_keeps_complete_misses_distinct_from_unsettled_lanes() {
    let source =
        include_str!("../../../../../docs/planning/examples/native-guest/collection-guest.rs");
    let image = compile(source).unwrap();
    let mut vm = Vm::new(&image, "fixture", 4).unwrap();
    let mut handles = Vec::new();
    for _ in 0..2 {
        let calls = waiting(&mut vm, &image);
        assert_eq!(calls.len(), 2);
        for call in calls {
            let mut p = page(&format!("h{}", call.ordinal), None);
            if call.arguments.contains("missing_case") {
                p.items.clear();
            }
            handles.extend(p.items.clone());
            vm.settle(call.ordinal, Ok(p)).unwrap();
            vm = restore(&vm, &image);
        }
    }
    assert_eq!(handles.len(), 3);
    loop {
        let step = vm.run(&image).unwrap();
        if step != Step::Yield {
            assert_eq!(step, Step::Complete(Ok(json!(handles))));
            break;
        }
        vm = restore(&vm, &image);
    }
    assert_eq!(vm.charged(), 4);
}

#[test]
fn stale_image_changed_grant_bad_pc_and_exhausted_fuel_fail_closed() {
    let image = compile(DEPENDENT).unwrap();
    let mut vm = Vm::new(&image, "fixture", 2).unwrap();
    let mut no_fuel = vm.clone();
    no_fuel.fuel = 0;
    assert_eq!(no_fuel.run(&image), Err("fuel_exhausted"));
    assert_eq!(no_fuel.charged(), 0);
    waiting(&mut vm, &image);
    let mut saved = vm.save().unwrap();
    assert_eq!(
        Vm::restore(&image, "revoked", &saved, || false).unwrap_err(),
        "stale_frame"
    );
    let mut corrupt = image.clone();
    corrupt.code.clear();
    assert!(Vm::restore(&corrupt, "fixture", &saved, || false).is_err());
    saved[0] ^= 1;
    assert!(Vm::restore(&image, "fixture", &saved, || false).is_err());
    vm.pc = usize::MAX;
    assert!(Vm::restore(&image, "fixture", &vm.save().unwrap(), || false).is_err());
}

#[test]
fn incomplete_or_ambiguous_search_never_dispatches_a_read() {
    let image = compile(DEPENDENT).unwrap();
    for reason in ["incomplete_search", "ambiguous_hit", "missing_hit"] {
        let mut vm = Vm::new(&image, "fixture", 2).unwrap();
        waiting(&mut vm, &image);
        let mut p = page("hit", None);
        match reason {
            "incomplete_search" => p.complete = false,
            "ambiguous_hit" => p.items.push(p.items[0].clone()),
            _ => p.items.clear(),
        }
        vm.settle(0, Ok(p)).unwrap();
        assert_eq!(vm.run(&image).unwrap(), Step::Complete(Err(reason.into())));
        assert_eq!(vm.charged(), 1);
    }
}

#[test]
fn rejected_join_and_failed_lane_keep_distinct_charges() {
    let image = compile(MIXED).unwrap();
    let mut vm = Vm::new(&image, "fixture", 4).unwrap();
    let hits = [page("branch", None), page("test", None)];
    for (ordinal, hit) in (0..).zip(&hits) {
        waiting(&mut vm, &image);
        vm.settle(ordinal, Ok(hit.clone())).unwrap();
    }
    let mut refused = vm.clone();
    refused.limit = 3;
    assert_eq!(refused.run(&image), Err("child_limit"));
    assert_eq!(refused.charged(), 2);

    let calls = waiting(&mut vm, &image);
    assert_eq!(calls.len(), 2);
    assert_eq!(vm.charged(), 4);
    for (call, handle) in calls.iter().zip(["branch", "test"]) {
        assert_eq!(call.name, "read");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&call.arguments).unwrap(),
            json!({"handle":handle,"count":3})
        );
    }
    let left = page("l", Some("left"));
    let right = page("r", Some("right"));
    // Match the host faults and lane assignments in the dispatcher test.
    let denied = Err("Denied".to_owned());
    let stale = Err("Stale".to_owned());
    for (receipts, error, survivor) in [
        ([denied.clone(), Ok(right.clone())], "Denied", Some(&right)),
        ([Ok(left.clone()), stale.clone()], "Stale", Some(&left)),
        ([denied, stale], "Denied", None),
    ] {
        for (first, second) in [(0, 1), (1, 0)] {
            let mut resumed = vm.clone();
            resumed
                .settle(calls[first].ordinal, receipts[first].clone())
                .unwrap();
            resumed = restore(&resumed, &image);
            assert_eq!(waiting(&mut resumed, &image), calls[second..=second]);
            assert_eq!(resumed.charged(), 4);
            resumed
                .settle(calls[second].ordinal, receipts[second].clone())
                .unwrap();
            resumed = restore(&resumed, &image);
            assert_eq!(
                resumed.run(&image).unwrap(),
                Step::Complete(Err(error.into()))
            );
            assert_eq!(resumed.charged(), 4);
            assert!(resumed.pages().eq(hits.iter().chain(survivor)));
        }
    }
}

#[test]
fn suspension_drops_a_conditional_owner_on_either_edge() {
    for flag in [false, true] {
        let source = format!(
            r#"{{
            let unused = "dead";
            let retained = "live";
            if {flag} {{ unused; }}
            let hit = kaji.grep("lookup").await?;
            Ok((retained, hit))
        }}"#
        );
        let image = compile(&source).unwrap();
        let mut vm = Vm::new(&image, "fixture", 1).unwrap();
        let calls = waiting(&mut vm, &image);
        assert_eq!(calls.len(), 1);
        let values: Vec<_> = vm.registers.iter().flatten().collect();
        assert_eq!(values, [&Value::Text("live".into())]);
        let mut forged = vm.clone();
        forged.registers[0] = Some(Value::Text("dead".into()));
        assert_eq!(
            Vm::restore(&image, "fixture", &forged.save().unwrap(), || false),
            Err("invalid_frame")
        );
        vm = restore(&vm, &image);
        assert_eq!(waiting(&mut vm, &image), calls);
        vm.settle(0, Ok(page("hit", None))).unwrap();
        let mut resumed = restore(&vm, &image);
        assert!(
            matches!(resumed.run(&image).unwrap(), Step::Complete(Ok(value))
            if value[0] == "live" && value[1]["handle"] == "hit")
        );
        assert!(resumed.registers.iter().all(Option::is_none));
        assert_eq!(resumed.charged(), 1);
    }
}

#[test]
fn a_wait_inside_a_branch_keeps_only_the_selected_owner() {
    for (flag, expected) in [(true, "left"), (false, "right")] {
        // Each discarded literal takes two instructions. End the third
        // quantum at Unless and place both owners beyond register 64.
        let padding = "1;".repeat((3 * QUANTUM - 4) / 2);
        let source = format!(
            r#"{{
            {padding}
            let left = "left";
            let right = "right";
            let selected = if {flag} {{
                kaji.grep("left lookup").await?;
                left
            }} else {{
                kaji.grep("right lookup").await?;
                right
            }};
            Ok(selected)
        }}"#
        );
        let image = compile(&source).unwrap();
        let mut vm = Vm::new(&image, "fixture", 1).unwrap();
        assert!(matches!(image.code[3 * QUANTUM - 1], Op::Unless(..)));
        for _ in 0..3 {
            assert_eq!(vm.run(&image).unwrap(), Step::Yield);
            vm = restore(&vm, &image);
        }
        let yielded: Vec<_> = vm.registers.iter().flatten().collect();
        assert_eq!(yielded, [&Value::Text(expected.into())]);
        let calls = waiting(&mut vm, &image);
        assert_eq!(
            calls[0].arguments,
            json!({"query":format!("{expected} lookup")}).to_string()
        );
        let values: Vec<_> = vm.registers.iter().flatten().collect();
        assert_eq!(values, [&Value::Text(expected.into())]);
        vm = restore(&vm, &image);
        vm.settle(0, Ok(page("hit", None))).unwrap();
        assert_eq!(vm.run(&image).unwrap(), Step::Complete(Ok(json!(expected))));
    }
}

#[test]
fn old_frames_keep_their_original_registers_after_one_lane_settles() {
    let source = MIXED.replacen('{', r#"{ let extra = "old"; if false { extra; }"#, 1);
    let image = compile(&source).unwrap();
    let mut vm = Vm::start(&image, "fixture", 4, fingerprint(&image).unwrap(), 1).unwrap();
    for (ordinal, handle) in [(0, "a"), (1, "b")] {
        waiting(&mut vm, &image);
        vm.settle(ordinal, Ok(page(handle, None))).unwrap();
    }
    let pair = waiting(&mut vm, &image);
    let right = page("r", Some("right"));
    vm.settle(3, Ok(right.clone())).unwrap();
    let saved = vm.save().unwrap();
    // Captured at bcf7b95 with the right receipt committed and the left pending.
    assert_eq!(
        blake3::hash(&saved).to_hex().as_str(),
        "f32a0800a2227752d1d95eae044fc364f1dc4e29f6a0a49c984c2d0aef1ee2c0"
    );
    let mut resumed = restore(&vm, &image);
    assert_eq!(waiting(&mut resumed, &image), pair[..1]);
    let left = page("l", Some("left"));
    resumed.settle(2, Ok(left.clone())).unwrap();
    assert_eq!(
        resumed.run(&image).unwrap(),
        Step::Complete(Ok(json!([left, right])))
    );
    assert_eq!(resumed.registers[0], Some(Value::Text("old".into())));
}

#[test]
fn frame_rejects_budget_refills_and_tampered_operands() {
    let image = compile(DEPENDENT).unwrap();
    let mut vm = Vm::new(&image, "fixture", 2).unwrap();
    let mut corrupted = image.clone();
    corrupted.code[0] = Op::Jump(0);
    assert_eq!(vm.run(&corrupted), Err("stale_image"));
    waiting(&mut vm, &image);
    let mut exhausted = vm.clone();
    exhausted.bytes_left = 0;
    assert_eq!(
        exhausted.settle(0, Ok(page("hit", None))),
        Err("memory_limit")
    );
    vm.settle(0, Ok(page("hit", None))).unwrap();
    vm.bytes_left = MAX_OWNED;
    assert_eq!(
        Vm::restore(&image, "fixture", &vm.save().unwrap(), || false),
        Err("invalid_frame")
    );
}

#[test]
fn scoped_lookups_bind_distinct_files_and_reject_oversize_find() {
    let image = compile(
        r#"{
        let mut out=kaji.collector(8)?;
        for file in kaji.find("*.rs").await? {
            match kaji.lookup_in(file, "fn duplicate").await? {
                Some(hit)=>out.push(hit)?,
                None=>continue,
            }
        }
        Ok(out)
    }"#,
    )
    .unwrap();
    let mut vm = Vm::new(&image, "fixture", 32).unwrap();
    assert_eq!(waiting(&mut vm, &image)[0].name, "find");
    let mut over = vm.clone();
    let mut files = page("file_a", None);
    files.items.resize(
        crate::guest::ir::HANDLE_LIST_LIMIT + 1,
        files.items[0].clone(),
    );
    over.settle(0, Ok(files.clone())).unwrap();
    assert_eq!(
        over.run(&image).unwrap(),
        Step::Complete(Err("find_limit".into()))
    );
    files.items.truncate(2);
    files.items[1].handle = "file_b".into();
    vm.settle(0, Ok(files)).unwrap();
    let mut hits = Vec::new();
    for file in ["file_a", "file_b"] {
        let calls = waiting(&mut vm, &image);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "grep");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&calls[0].arguments).unwrap(),
            json!({"file":file,"query":"fn duplicate"})
        );
        let mut p = page(&format!("hit_{file}"), None);
        p.items[0].path = format!("{file}.rs");
        hits.extend(p.items.clone());
        vm.settle(calls[0].ordinal, Ok(p)).unwrap();
        vm = restore(&vm, &image);
    }
    assert_eq!(vm.run(&image).unwrap(), Step::Complete(Ok(json!(hits))));
    assert_eq!(vm.charged(), 3);
}

#[test]
fn bounded_find_rejects_more_than_the_explicit_limit() {
    let image = compile(r#"{ Ok(kaji.find("*.rs", 9).await?) }"#).unwrap();
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    assert_eq!(waiting(&mut vm, &image)[0].name, "find");
    let mut files = page("file_0", None);
    for n in 1..10 {
        let mut file = files.items[0].clone();
        file.handle = format!("file_{n}");
        file.path = format!("file_{n}.rs");
        files.items.push(file);
    }
    vm.settle(0, Ok(files)).unwrap();
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Err("find_limit".into()))
    );
}

#[test]
fn bounded_find_rejects_an_incomplete_page() {
    let image = compile(r#"{ Ok(kaji.find("*.rs", 32).await?) }"#).unwrap();
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    assert_eq!(waiting(&mut vm, &image)[0].name, "find");
    let mut files = page("file", None);
    files.complete = false;
    files.next = Some("offset".into());
    files.partial.push(crate::actions::Partial::PageLimit);
    vm.settle(0, Ok(files)).unwrap();
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Err("incomplete_search".into()))
    );
}

#[test]
fn pure_loop_can_resume_between_iterations_without_new_effects() {
    let image = compile(
        r#"{
        let mut out=kaji.collector(6)?;
        for n in [1,2,3,4,5,6] {
            if n==2 { continue; }
            if n==5 { break; }
            out.push(n)?;
        }
        Ok(out)
    }"#,
    )
    .unwrap();
    let mut vm = Vm::new(&image, "fixture", 0).unwrap();
    let mut yielded = false;
    loop {
        match vm.run(&image).unwrap() {
            Step::Yield => {
                yielded = true;
                let mut polls = 0;
                let saved = vm.save().unwrap();
                assert_eq!(
                    Vm::restore(&image, "fixture", &saved, || {
                        polls += 1;
                        polls == 2
                    }),
                    Err("guest_cancelled")
                );
                vm = restore(&vm, &image);
            }
            Step::Complete(Ok(values)) => {
                assert_eq!(values, json!([1, 3, 4]));
                break;
            }
            step => panic!("unexpected pure loop step {step:?}"),
        }
    }
    assert!(yielded);
    assert_eq!(vm.charged(), 0);
}

#[test]
fn live_and_persisted_frames_have_the_same_wire_format_and_authority() {
    let image = compile(DEPENDENT).unwrap();
    let mut vm = Vm::new(&image, "fixture", 2).unwrap();
    waiting(&mut vm, &image);
    let live = vm.snapshot().unwrap();
    let encoded = serde_json::to_vec(&live).unwrap();
    assert_eq!(encoded, serde_json::to_vec(&vm.save().unwrap()).unwrap());
    let decoded: Frame = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(live, decoded);
    assert!(live.0.live.is_some());
    assert!(decoded.0.live.is_none());
    let mut changed = image.clone();
    changed.code.clear();
    for frame in [live, decoded] {
        assert_eq!(frame.resume(&image, "fixture", || false).unwrap(), vm);
        assert_eq!(frame.resume(&image, "other", || false), Err("stale_frame"));
        assert_eq!(
            frame.resume(&changed, "fixture", || false),
            Err("stale_frame")
        );
    }
    let mut bytes = vm.save().unwrap();
    bytes[0] ^= 1;
    let corrupt: Frame = serde_json::from_value(serde_json::to_value(bytes).unwrap()).unwrap();
    assert_eq!(
        corrupt.resume(&image, "fixture", || false),
        Err("invalid_frame")
    );
}

#[test]
fn optional_bindings_and_owned_transforms_preserve_order_across_yields() {
    for (source, expected) in [
        (
            r#"{
            let mut out = kaji.collector(3)?;
            let xs = [Some((1,2)),None,Some((3,4)),Some((5,6))];
            for pair in xs.into_iter().skip(1).rev().take(3) {
                let Some((a,b)) = pair else { continue; };
                out.push((b,a))?;
            }
            Ok(out)
        }"#,
            json!([[6, 5], [4, 3]]),
        ),
        (
            r#"{ let x=3; if let Some(x)=None {Ok(1)} else {Ok(x)} }"#,
            json!(3),
        ),
        (r#"{ if let None = None {Ok(1)} else {Ok(2)} }"#, json!(1)),
        (
            r#"{ let mut c=kaji.collector(1)?; for x in [1].into_iter().skip(2) {c.push(x)?;} Ok(c) }"#,
            json!([]),
        ),
    ] {
        let image = compile(source).unwrap();
        let mut vm = Vm::new(&image, "fixture", 0).unwrap();
        loop {
            match vm.run(&image).unwrap() {
                Step::Yield => vm = restore(&vm, &image),
                Step::Complete(result) => {
                    assert_eq!(result.unwrap(), expected);
                    break;
                }
                Step::Waiting(_) | Step::ImportQuery => panic!("unexpected tool dispatch"),
            }
        }
    }
}

#[test]
fn collector_window_dispatches_only_the_selected_query() {
    let source = r#"{
        let mut queries = kaji.collector(3)?;
        queries.push(Some("first"))?;
        queries.push(None)?;
        queries.push(Some("last"))?;
        for entry in queries.into_iter().rev().take(1) {
            if let Some(query) = entry { kaji.grep(query).await?; }
        }
        Ok(true)
    }"#;
    let image = compile(source).unwrap();
    assert_eq!(image.cost.children, 1);
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    let calls = waiting(&mut vm, &image);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].arguments, r#"{"query":"last"}"#);
    let mut vm = restore(&vm, &image);
    vm.settle(0, Ok(page("hit", None))).unwrap();
    assert_eq!(vm.run(&image).unwrap(), Step::Complete(Ok(json!(true))));
}

#[test]
fn bounded_transforms_charge_work_even_when_the_loop_is_empty() {
    let source = r#"{ for n in [1,2].into_iter().skip(2) { kaji.grep("x").await?; } Ok(true) }"#;
    let image = compile(source).unwrap();
    assert_eq!(image.cost.parallel, 0);
    assert_eq!(image.cost.children, 0);
    let mut vm = Vm::new(&image, "fixture", 0).unwrap();
    assert_eq!(vm.run(&image).unwrap(), Step::Complete(Ok(json!(true))));
    assert_eq!(vm.fuel, 0);
}

#[test]
fn full_capacity_reverse_keeps_order_and_fuel_across_checkpoints() {
    let numbers = (1..=32)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let source = format!(
        "{{ let mut out=kaji.collector(32)?; for n in [{numbers}].into_iter().take(32).rev() {{ out.push(n)?; }} Ok(out) }}"
    );
    let image = compile(&source).unwrap();
    let mut vm = Vm::new(&image, "fixture", 0).unwrap();
    let mut yields = 0;
    loop {
        match vm.run(&image).unwrap() {
            Step::Yield => {
                yields += 1;
                vm = restore(&vm, &image);
            }
            Step::Complete(result) => {
                assert_eq!(result.unwrap(), json!((1..=32).rev().collect::<Vec<_>>()));
                break;
            }
            Step::Waiting(_) | Step::ImportQuery => panic!("unexpected tool dispatch"),
        }
    }
    assert!(yields > 0);
    assert_eq!(vm.fuel, 0);
}

#[test]
fn named_helpers_preserve_values_and_return_to_the_caller() {
    let source = r#"{
        struct Tagged<T> { revision: u64, value: T }
        enum Decision<T> { Keep(T), Skip }
        fn choose(n: u64) -> Decision<Tagged<u64>> {
            if n == 2 { return Decision::Skip; }
            Decision::Keep(tag(n))
        }
        fn tag<T>(value: T) -> Tagged<T> { Tagged { value, revision: 7 } }
        let mut out = kaji.collector(2)?;
        for n in [1,2,3].into_iter().rev().take(2) {
            match choose(n) {
                Decision::Keep(row) => out.push(row)?,
                Decision::Skip => continue,
            }
        }
        Ok((out, tag(true).value))
    }"#;
    let image = compile(source).unwrap();
    assert!(image.verify());
    let mut vm = Vm::new(&image, "fixture", 0).unwrap();
    loop {
        match vm.run(&image).unwrap() {
            Step::Yield => vm = restore(&vm, &image),
            Step::Complete(result) => {
                assert_eq!(result.unwrap(), json!([[{"revision":7, "value":3}], true]));
                break;
            }
            Step::Waiting(_) | Step::ImportQuery => panic!("unexpected tool dispatch"),
        }
    }
}

#[test]
fn helper_question_mark_only_exits_its_own_call() {
    let source = r#"{
        fn echo(x:Result<u64,ToolError>)->Result<u64,ToolError> { Ok(x?) }
        let a = match echo(Err("local")) { Ok(x) => x, Err(_) => 7 };
        Ok((a, echo(Ok(3))?))
    }"#;
    let image = compile(source).unwrap();
    let mut vm = Vm::new(&image, "fixture", 0).unwrap();
    loop {
        match vm.run(&image).unwrap() {
            Step::Yield => vm = restore(&vm, &image),
            step => {
                assert_eq!(step, Step::Complete(Ok(json!([7, 3]))));
                break;
            }
        }
    }
}

#[test]
fn helper_arguments_and_fields_run_once_in_written_order_across_checkpoints() {
    let source = r#"{
        struct Pair { left: Hit, right: Hit }
        fn swap(pair: Pair) -> Pair {
            let Pair {left, right} = pair;
            Pair {left: right, right: left}
        }
        Ok(swap(Pair {right: kaji.grep("first").await?, left: kaji.grep("second").await?}))
    }"#;
    let image = compile(source).unwrap();
    assert_eq!(image.cost.children, 2);
    let mut vm = Vm::new(&image, "fixture", 2).unwrap();
    for (ordinal, query) in [(0, "first"), (1, "second")] {
        let requests = waiting(&mut vm, &image);
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].ordinal, ordinal);
        assert_eq!(requests[0].arguments, json!({"query":query}).to_string());
        vm = restore(&vm, &image);
        vm.settle(ordinal, Ok(page(query, None))).unwrap();
    }
    loop {
        match vm.run(&image).unwrap() {
            Step::Yield => vm = restore(&vm, &image),
            Step::Complete(Ok(output)) => {
                assert_eq!(output["left"]["handle"], "first");
                assert_eq!(output["right"]["handle"], "second");
                assert_eq!(vm.charged(), 2);
                break;
            }
            step => panic!("{step:?}"),
        }
    }
}

#[test]
fn earlier_guest_images_keep_their_wire_fingerprints() {
    // Captured before ClosuresV1. Pending frames bind the complete image.
    for (source, expected) in [
        (
            DEPENDENT,
            "3ccdb4ef45c986908ef8081b09abb580c3d61e680a36db95af8fbe663878a596",
        ),
        (
            r#"{ for n in [1,2].into_iter().take(1) {} Ok(true) }"#,
            "0eb37765d966c66c61e7d9c34f869750c82e8d33e9d8b225a0ad63af4dbf75ad",
        ),
        (
            r#"{ struct R { hit: Hit } fn id(r: R) -> R { r } Ok(id(R { hit: kaji.grep("x").await? })) }"#,
            "87b6ceb292c67e57fee85e48be376ae727fbbbd74e0c498843f2d33cc47e4ba7",
        ),
        (
            r#"{ fn line(h: &Hit) -> u64 { h.line } let h = kaji.grep("x").await?; Ok(line(&h)) }"#,
            "d5db85d8d47f9daf48acbdfcdf75dae775df88bf65ca5e3848bc0a1808767162",
        ),
    ] {
        let image = compile(source).unwrap();
        let hash = blake3::Hash::from_bytes(fingerprint(&image).unwrap());
        assert_eq!(hash.to_hex().as_str(), expected);
        let vm = Vm::new(&image, "fixture", 2).unwrap();
        assert_eq!(restore(&vm, &image), vm);
    }
}

#[test]
fn shared_hit_and_record_reads_leave_one_handle_for_a_later_request() {
    let source = r#"{
        struct Snippet { hit: Hit, lines: u64 }
        fn count(s: &Snippet) -> u64 { s.lines }
        fn line(h: &Hit) -> u64 { h.line }
        fn compare(a: &Hit, b: &Hit) -> bool { line(a) == line(b) }
        let Some(hit) = kaji.lookup("load").await? else { return Err("missing"); };
        let s = Snippet { hit, lines: 3 };
        let n = count(&s);
        let found = line(&s.hit);
        if compare(&s.hit, &s.hit) {
            Ok((found, kaji.read(s.hit, n).await?))
        } else {
            Err("changed")
        }
    }"#;
    let image = compile(source).unwrap();
    assert_eq!(image.cost.children, 2);
    let mut vm = Vm::new(&image, "fixture", 2).unwrap();
    assert_eq!(waiting(&mut vm, &image)[0].name, "grep");
    let mut hit = page("handle", None);
    hit.items[0].line = 75_000;
    vm.settle(0, Ok(hit)).unwrap();
    vm = restore(&vm, &image);
    let read = waiting(&mut vm, &image);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].name, "read");
    assert_eq!(
        read[0].arguments,
        json!({"handle":"handle","count":3}).to_string()
    );
    let result = page("read", Some("body"));
    vm = restore(&vm, &image);
    vm.settle(1, Ok(result.clone())).unwrap();
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Ok(json!([75_000, result])))
    );
    assert_eq!(vm.charged(), 2);
}

#[test]
fn shared_inputs_support_disjoint_moves_and_resume_without_aliases() {
    let source = r#"{
        struct Pair { left: String, right: String }
        fn keep(s: &String, owned: String) -> String {
            if s.is_empty() { return "missing"; }
            owned
        }
        fn empty<T>(values: &[T]) -> bool { values.is_empty() }
        fn read(n: &u64) -> u64 { *n }
        fn same(b: &bool) -> bool { *b }
        let pair = Pair { left: "left", right: "right" };
        let right = keep(&pair.left, pair.right);
        let xs = [pair.left, right];
        let mut flags = kaji.collector(6)?;
        for n in [1,2,3,4,5,6] {
            let flag = if read(&n) == 3 { true } else { empty(&xs) };
            flags.push(same(&flag))?;
        }
        Ok((xs, flags))
    }"#;
    let image = compile(source).unwrap();
    let mut vm = Vm::new(&image, "fixture", 0).unwrap();
    let mut yields = 0;
    loop {
        match vm.run(&image).unwrap() {
            Step::Yield => {
                yields += 1;
                vm = restore(&vm, &image);
                // The loop's numeric cursor is also a list. Count the
                // borrowed string array independently of that cursor.
                let arrays = vm.registers.iter().filter(|r| {
                    matches!(r, Some(Value::List(xs)) if matches!(xs.front(), Some(Value::Text(_))))
                });
                assert_eq!(arrays.count(), 1);
            }
            Step::Complete(Ok(result)) => {
                assert_eq!(
                    result,
                    json!([["left", "right"], [false, false, true, false, false, false]])
                );
                break;
            }
            other => panic!("unexpected step {other:?}"),
        }
    }
    assert!(yields > 0);
    assert_eq!(vm.charged(), 0);
}

#[test]
fn callback_queues_restore_across_yields_and_consume_each_selected_hit_once() {
    let source = r#"{
        struct Plan { hit: Hit, lines: u64 }
        let target = 23;
        let lines = 2;
        let hits = [kaji.grep("a").await?, kaji.grep("b").await?, kaji.grep("c").await?];
        let mut pages = kaji.collector(2)?;
        for p in hits.into_iter()
            .filter(|h| h.line == target)
            .map(|h| Plan { hit: h, lines })
            .filter(|p| p.lines == lines)
            .rev().take(2)
        {
            pages.push(kaji.read(p.hit, p.lines).await?)?;
        }
        Ok(pages)
    }"#;
    let image = compile(source).unwrap();
    assert!(image.verify());
    assert_eq!(image.cost.children, 5);
    assert_eq!(image.cost.pushes, 2);
    let mut vm = Vm::new(&image, "fixture", 5).unwrap();
    let mut yields = 0;
    let mut calls = Vec::new();
    loop {
        let step = vm.run(&image).unwrap();
        vm = restore(&vm, &image);
        match step {
            Step::Yield => yields += 1,
            Step::Waiting(requests) => {
                let [intent] = &requests[..] else {
                    panic!("unexpected lanes")
                };
                assert_eq!(intent.ordinal as usize, calls.len());
                let args: serde_json::Value = serde_json::from_str(&intent.arguments).unwrap();
                let reply = if intent.name == "grep" {
                    let query = args["query"].as_str().unwrap();
                    let mut result = page(query, None);
                    if query == "b" {
                        result.items[0].line = 42;
                    }
                    result
                } else {
                    assert_eq!(intent.name, "read");
                    assert_eq!(args["count"], 2);
                    page(args["handle"].as_str().unwrap(), Some("text"))
                };
                calls.push(reply.items[0].handle.clone());
                vm.settle(intent.ordinal, Ok(reply)).unwrap();
                vm = restore(&vm, &image);
            }
            Step::Complete(Ok(output)) => {
                assert_eq!(
                    output,
                    json!([page("c", Some("text")), page("a", Some("text"))])
                );
                break;
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(yields > 0);
    assert_eq!(calls, ["a", "b", "c", "c", "a"]);
    assert_eq!(vm.charged(), 5);
}

#[test]
fn callback_captures_borrow_without_consuming_and_charge_exact_fuel() {
    for (skip, expected) in [
        ("", json!([["x", true], ["y", true]])),
        (".skip(2)", json!([])),
    ] {
        let source = format!(
            r#"{{
            fn empty(s:&String)->bool {{ s.is_empty() }}
            let label = "";
            let mut out = kaji.collector(2)?;
            for pair in ["x","y"].into_iter(){skip}.map(|word| (word, empty(&label))).filter(|_| true) {{
                out.push(pair)?;
            }}
            Ok((out,label))
        }}"#
        );
        let image = compile(&source).unwrap();
        let mut vm = Vm::new(&image, "fixture", 0).unwrap();
        loop {
            match vm.run(&image).unwrap() {
                Step::Yield => vm = restore(&vm, &image),
                Step::Complete(Ok(output)) => {
                    assert_eq!(output, json!([expected, ""]));
                    assert_eq!(vm.fuel, 0);
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
    }
}

#[test]
fn helpers_fill_unknown_arguments_and_nested_moves_preserve_siblings() {
    for (src, expected) in [
        (
            "{ fn f(x:Option<bool>)->u64 { match x { Some(true)=>1, Some(false)=>2, None=>3 } } Ok(f(None)) }",
            json!(3),
        ),
        (
            "{ fn f<T>(a:Option<T>, b:T)->T { match a { Some(x)=>x, None=>b } } Ok(f(None,true)) }",
            json!(true),
        ),
        (
            r#"{ struct Inner { a:String, b:String } struct Outer { inner:Inner }
             let o=Outer{inner:Inner{a:"a",b:"b"}}; Ok(((o.inner).a,(o).inner.b)) }"#,
            json!(["a", "b"]),
        ),
        (
            r#"{ struct Inner { a:String } struct Outer { inner:Inner }
             let o=Outer{inner:Inner{a:"a"}}; Ok(o) }"#,
            json!({"inner":{"a":"a"}}),
        ),
    ] {
        let image = compile(src).unwrap();
        let mut vm = Vm::new(&image, "fixture", 0).unwrap();
        loop {
            match vm.run(&image).unwrap() {
                Step::Yield => vm = restore(&vm, &image),
                Step::Complete(value) => {
                    assert_eq!(value.unwrap(), expected);
                    break;
                }
                Step::Waiting(_) | Step::ImportQuery => panic!("unexpected tool dispatch"),
            }
        }
    }
}

#[test]
fn sequence_lengths_survive_receipt_recovery_and_further_pushes() {
    let image = compile(
        r#"{
        let mut out = kaji.collector(3)?;
        let empty = out.is_empty();
        let before = out.len();
        out.push(1)?;
        let first = out.len();
        kaji.grep("x").await?;
        out.push(2)?;
        let stats = ((empty, before), (first, out.len()));
        Ok((stats, out))
    }"#,
    )
    .unwrap();
    assert_eq!(image.cost.pushes, 2);
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    assert_eq!(waiting(&mut vm, &image).len(), 1);
    vm = restore(&vm, &image);
    vm.settle(0, Ok(page("hit", None))).unwrap();
    vm = restore(&vm, &image);
    let complete = Step::Complete(Ok(json!([[[true, 0], [1, 2]], [1, 2]])));
    assert_eq!(vm.run(&image).unwrap(), complete);
    assert_eq!(restore(&vm, &image).run(&image).unwrap(), complete);
    assert_eq!(vm.charged(), 1);
}

#[test]
fn sequence_lengths_count_utf8_bytes_and_items_without_consuming_them() {
    let image = crate::guest::check::compile_with_payloads(
        r#"{
        struct Query { text: String }
        fn count<T>(xs:&[T])->u64 { xs.len() }
        let query = Query { text: kaji.payload("needle") };
        let bytes = query.text.len();
        let names = [query.text, "x"];
        let count = count(&names);
        let two = match names.len() { 2 => true, _ => false };
        Ok(((bytes, count), (two, names)))
    }"#,
        [("needle".into(), "三é".into())].into(),
    )
    .unwrap();
    let mut vm = Vm::new(&image, "fixture", 0).unwrap();
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Ok(json!([[5, 2], [true, ["三é", "x"]]])))
    );
}

#[test]
fn indexed_scalars_preserve_the_list_and_owned_selection_respects_adapter_order() {
    for (src, expected) in [
        (
            "{ fn first(xs:&[u64])->Option<u64> { xs.get(0).copied() }
               let xs=[3,4]; Ok((first(&xs),xs.into_iter().nth(1))) }",
            json!([3, 4]),
        ),
        (
            "{ let x=[2,3]; Ok((x.get(0).copied(),x.get(x.len()).copied())) }",
            json!([2, null]),
        ),
        (
            "{ let x=[true,false]; let s=\"x\"; Ok((x.get(s.len()).copied(),x.len())) }",
            json!([false, 2]),
        ),
        ("{ Ok([1,2,3].into_iter().rev().skip(1).nth(0)) }", json!(2)),
        (
            "{ Ok([1,2].into_iter().filter(|_|false).nth(0)) }",
            json!(null),
        ),
        (
            r#"{ let mut c=kaji.collector(2)?; c.push(1)?;
            let first=c.get(0).copied(); c.push(2)?;
            Ok((first,c.into_iter().nth(1))) }"#,
            json!([1, 2]),
        ),
    ] {
        let image = compile(src).unwrap();
        let mut vm = Vm::new(&image, "fixture", 0).unwrap();
        assert_eq!(
            vm.run(&image).unwrap(),
            Step::Complete(Ok(expected)),
            "{src}"
        );
    }
}

#[test]
fn borrowed_lookup_returns_owned_projections_and_releases_the_collection() {
    for (src, expected) in [
        (
            "{ fn number(n:&u64)->u64 { *n }
               let mut xs=kaji.collector(2)?; xs.push(7)?;
               let first=match xs.get(0) { Some(n)=>number(n), None=>1 };
               xs.push(9)?; Ok((first,xs)) }",
            json!([7, [7, 9]]),
        ),
        (
            "{ let flags=[false,true];
               let selected=if let Some(v)=flags.get(1) { *v } else { false };
               Ok((selected,flags)) }",
            json!([true, [false, true]]),
        ),
        (
            r#"{ let words=["三é",""];
                let info=match words.get(0) { Some(s)=>(s.len(),s.is_empty()), None=>(1,true) };
                let miss=if let Some(v)=words.get(words.len()) { v.len() } else { 7 };
                Ok((info,miss)) }"#,
            json!([[5, false], 7]),
        ),
    ] {
        let image = compile(src).unwrap();
        let mut vm = Vm::new(&image, "fixture", 0).unwrap();
        assert_eq!(
            vm.run(&image).unwrap(),
            Step::Complete(Ok(expected)),
            "{src}"
        );
    }
}

#[test]
fn ordered_comparison_restores_the_left_operand_while_the_right_waits() {
    let image =
        compile(r#"{ Ok(1 <= { let hits=kaji.grep_all("target").await?; hits.len() }) }"#).unwrap();
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    let query = waiting(&mut vm, &image);
    let mut vm = restore(&vm, &image);
    assert_eq!(waiting(&mut vm, &image), query);
    vm.settle(0, Ok(page("first", None))).unwrap();
    assert_eq!(vm.run(&image).unwrap(), Step::Complete(Ok(json!(true))));
    assert_eq!(vm.charged(), 1);
}

#[test]
fn ordered_lookup_compares_borrowed_and_indexed_hits_after_a_search_checkpoint() {
    let image = compile(
        r#"{
        fn number(h:&Hit)->u64 { h.line }
        let hits=kaji.grep_all("target").await?;
        let line=match hits.get(0) { Some(hit)=>hit.line, None=>1 };
        let Some(first)=hits.into_iter().nth(0) else { return Err("missing"); };
        Ok((line >= 44, (line < 44, number(&first) > 0)))
    }"#,
    )
    .unwrap();
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    assert_eq!(waiting(&mut vm, &image)[0].name, "grep");
    let mut vm = restore(&vm, &image);
    let mut hits = page("first", None);
    hits.items[0].line = 44;
    vm.settle(0, Ok(hits)).unwrap();
    let mut vm = restore(&vm, &image);
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Ok(json!([true, [false, true]])))
    );
    assert_eq!(vm.charged(), 1);
}

#[test]
fn borrowed_lookup_restores_the_line_and_reads_the_original_first_hit_once() {
    let image = compile(
        r#"{
        fn line(h:&Hit)->u64 { h.line }
        let hits=kaji.grep_all("target").await?;
        let second=match hits.get(1) { Some(hit)=>line(hit), None=>1 };
        let Some(first)=hits.into_iter().nth(0) else { return Err("missing"); };
        Ok((second,kaji.read(first,1).await?))
    }"#,
    )
    .unwrap();
    let mut vm = Vm::new(&image, "fixture", 2).unwrap();
    assert_eq!(waiting(&mut vm, &image)[0].name, "grep");
    assert_eq!(vm.charged(), 1);
    let mut hits = page("first", None);
    hits.items.extend(page("second", None).items);
    hits.items[1].line = 44;
    vm.settle(0, Ok(hits)).unwrap();
    let mut vm = restore(&vm, &image);
    let read = waiting(&mut vm, &image);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].name, "read");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&read[0].arguments).unwrap(),
        json!({"handle":"first","count":1})
    );
    let mut vm = restore(&vm, &image);
    assert_eq!(waiting(&mut vm, &image), read);
    let result = page("first", Some("body"));
    vm.settle(1, Ok(result.clone())).unwrap();
    let mut vm = restore(&vm, &image);
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Ok(json!([44, result])))
    );
    assert_eq!(vm.charged(), 2);
}

#[test]
fn indexed_hit_resumes_only_the_selected_read() {
    let image = compile(
        r#"{
        let hits=kaji.grep_all("target").await?;
        if let Some(hit)=hits.into_iter().rev().nth(0) {
            Ok(Some(kaji.read(hit,1).await?))
        } else { Ok(None) }
    }"#,
    )
    .unwrap();
    let mut vm = Vm::new(&image, "fixture", 2).unwrap();
    assert_eq!(waiting(&mut vm, &image)[0].name, "grep");
    let mut hits = page("first", None);
    hits.items.extend(page("last", None).items);
    vm.settle(0, Ok(hits)).unwrap();
    let mut vm = restore(&vm, &image);
    let read = waiting(&mut vm, &image);
    assert_eq!(read.len(), 1);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&read[0].arguments).unwrap(),
        json!({"handle":"last","count":1})
    );
    let mut vm = restore(&vm, &image);
    assert_eq!(waiting(&mut vm, &image), read);
    let result = page("line", Some("last line"));
    vm.settle(1, Ok(result.clone())).unwrap();
    let mut vm = restore(&vm, &image);
    assert_eq!(vm.run(&image).unwrap(), Step::Complete(Ok(json!(result))));
    assert_eq!(vm.charged(), 2);
}

#[test]
fn match_lists_resume_in_order_without_repeating_the_search() {
    let image = compile(
        r#"{
        let hits=kaji.grep_all("target").await?;
        let count=hits.len();
        let mut output=kaji.collector(8)?;
        for h in hits {
            output.push(kaji.read(h,1).await?)?;
        }
        Ok((count,output))
    }"#,
    )
    .unwrap();
    assert_eq!(image.cost.children, 9);
    let mut vm = Vm::new(&image, "fixture", 9).unwrap();
    let query = waiting(&mut vm, &image);
    assert_eq!(query[0].name, "grep");
    let mut response = page("first", None);
    response.items.extend(page("second", None).items);
    vm.settle(0, Ok(response)).unwrap();
    let reads = [
        page("one", Some("first line")),
        page("two", Some("second line")),
    ];
    for (i, handle) in ["first", "second"].into_iter().enumerate() {
        vm = restore(&vm, &image);
        let intent = waiting(&mut vm, &image);
        assert_eq!(intent.len(), 1);
        assert_eq!(intent[0].name, "read");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&intent[0].arguments).unwrap(),
            json!({"handle":handle,"count":1})
        );
        vm = restore(&vm, &image);
        assert_eq!(waiting(&mut vm, &image), intent);
        vm.settle((i + 1) as u32, Ok(reads[i].clone())).unwrap();
    }
    let mut vm = restore(&vm, &image);
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Ok(json!([2, reads])))
    );
    assert_eq!(vm.charged(), 3);
}

#[test]
fn a_resumed_listing_reuses_one_scoped_search_and_rejects_off_prefix_or_partial_pages() {
    let image = crate::guest::check::compile_with_payloads(
        r#"{ Ok(kaji.ls(kaji.payload("dir")).await?) }"#,
        [("dir".into(), "src".into())].into(),
    )
    .unwrap();
    let mut vm = Vm::new(&image, "fixture", 1).unwrap();
    let call = waiting(&mut vm, &image);
    assert_eq!(call.len(), 1);
    assert_eq!(call[0].name, "find");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&call[0].arguments).unwrap(),
        json!({"glob":"src/**"})
    );
    for (path, complete, expected) in [
        ("src/sub/f", true, Ok(json!(["sub/"]))),
        ("src/lib.rs", true, Ok(json!(["lib.rs"]))),
        ("src2/lib.rs", true, Err("invalid_listing".into())),
        ("src/../never", true, Err("invalid_listing".into())),
        ("src/part", false, Err("incomplete_search".into())),
    ] {
        let mut vm = restore(&vm, &image);
        assert_eq!(waiting(&mut vm, &image), call);
        let mut result = page("file", None);
        result.items[0].path = path.into();
        result.complete = complete;
        vm.settle(0, Ok(result)).unwrap();
        let mut vm = restore(&vm, &image);
        assert_eq!(vm.run(&image).unwrap(), Step::Complete(expected));
    }
}

#[test]
fn folds_restore_owned_accumulators_and_charge_every_iteration() {
    let words = ["\"one\"", "\"two\"", "\"three\"", "\"four\""]
        .repeat(8)
        .join(",");
    for (steps, expected) in [
        ("", "four"),
        (".skip(32)", "seed"),
        (".rev().take(2).map(|s|s)", "three"),
    ] {
        let src = format!(
            r#"{{
            let last = [{words}].into_iter(){steps}.fold("seed", |_, word| word);
            Ok(last)
        }}"#
        );
        let image = compile(&src).unwrap();
        let mut vm = Vm::new(&image, "fixture", 0).unwrap();
        let mut yields = 0;
        loop {
            match vm.run(&image).unwrap() {
                Step::Yield => {
                    yields += 1;
                    vm = restore(&vm, &image);
                }
                Step::Complete(Ok(output)) => {
                    assert_eq!(output, json!(expected));
                    assert_eq!(vm.fuel, 0);
                    if steps.is_empty() {
                        assert!(yields > 1);
                    }
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
    }
}
