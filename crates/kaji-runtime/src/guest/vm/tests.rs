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
    let restored = Vm::restore(image, "fixture", &saved).unwrap();
    assert_eq!(restored.save().unwrap(), saved);
    restored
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
        Vm::restore(&image, "revoked", &saved).unwrap_err(),
        "stale_frame"
    );
    let mut corrupt = image.clone();
    corrupt.code.clear();
    assert!(Vm::restore(&corrupt, "fixture", &saved).is_err());
    saved[0] ^= 1;
    assert!(Vm::restore(&image, "fixture", &saved).is_err());
    vm.pc = usize::MAX;
    assert!(Vm::restore(&image, "fixture", &vm.save().unwrap()).is_err());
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
    for ordinal in 0..2 {
        waiting(&mut vm, &image);
        vm.settle(ordinal, Ok(page("hit", None))).unwrap();
    }
    let mut refused = vm.clone();
    refused.limit = 3;
    assert_eq!(refused.run(&image), Err("child_limit"));
    assert_eq!(refused.charged(), 2);
    let calls = waiting(&mut vm, &image);
    vm.settle(2, Err("revoked".to_owned())).unwrap();
    assert_eq!(waiting(&mut vm, &image), calls[1..]);
    vm.settle(3, Ok(page("other", Some("survives")))).unwrap();
    let mut vm = restore(&vm, &image);
    assert_eq!(
        vm.run(&image).unwrap(),
        Step::Complete(Err("revoked".to_owned()))
    );
    assert_eq!(vm.charged(), 4);
    assert_eq!(vm.pages().count(), 3);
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
        Vm::restore(&image, "fixture", &vm.save().unwrap()),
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
    files
        .items
        .resize(crate::guest::ir::FIND_LIMIT + 1, files.items[0].clone());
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
        assert_eq!(frame.resume(&image, "fixture").unwrap(), vm);
        assert_eq!(frame.resume(&image, "other"), Err("stale_frame"));
        assert_eq!(frame.resume(&changed, "fixture"), Err("stale_frame"));
    }
    let mut bytes = vm.save().unwrap();
    bytes[0] ^= 1;
    let corrupt: Frame = serde_json::from_value(serde_json::to_value(bytes).unwrap()).unwrap();
    assert_eq!(corrupt.resume(&image, "fixture"), Err("invalid_frame"));
}
