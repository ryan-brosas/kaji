use super::*;

const TRACE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn page_info_borrows_live_pages_and_keeps_offsets_out_of_read_counts() {
    let source = r#"{
        struct Chunk { page: Page, complete: bool }
        fn done(p: &Page) -> bool { p.complete }
        let f = kaji.file("demo").await?;
        let chunk = Chunk { page: kaji.read(f, 1).await?, complete: false };
        Ok(((chunk.complete, done(&chunk.page)), (chunk.page.end > chunk.page.start, chunk.page)))
    }"#;
    assert!(compile(source).unwrap().verify());
    for (tail, code) in [
        ("let moved=p; Ok(p.complete)", "T004"),
        ("Ok(p.next)", "N001"),
        ("Ok(p.text)", "N001"),
        ("let n=p.end; Ok(kaji.read_next(p,n).await?)", "T002"),
    ] {
        let source =
            format!(r#"{{ let h=kaji.grep("x").await?; let p=kaji.read(h,1).await?; {tail} }}"#);
        assert_eq!(compile(&source).unwrap_err().code, code, "{tail}");
    }
}

#[test]
fn inspector_charges_one_child_and_the_literal_handle() {
    let source = format!("{{ Ok(kaji.duplicates({TRACE:?}).await?) }}");
    let image = compile_inspector(&source, Default::default(), TRACE).unwrap();
    assert!(image.verify());
    assert_eq!(image.profile(), ir::Profile::InspectorV1);
    assert_eq!(image.cost.children, 1);
    assert_eq!(image.cost.parallel, 1);
    assert_eq!(image.cost.page_bytes, 0);
    assert_eq!(image.cost.constant_bytes, TRACE.len());
}

#[test]
fn unbound_routes_cannot_compile_duplicates() {
    let source = format!("{{ Ok(kaji.duplicates({TRACE:?}).await?) }}");
    assert!(compile(&source).is_err());
    assert!(compile_bound(&source, Default::default(), Some("docs.lookup")).is_err());
}

#[test]
fn duplicates_require_the_exact_literal_handle() {
    for invalid in [
        format!("{{ let h={TRACE:?}; Ok(kaji.duplicates(h).await?) }}"),
        format!("{{ Ok(kaji.duplicates({TRACE:?}suffix).await?) }}"),
        format!("{{ Ok(kaji.duplicates({:?}).await?) }}", "b".repeat(64)),
        "{ Ok(kaji.duplicates(kaji.payload(\"trace\")).await?) }".to_owned(),
    ] {
        assert!(
            compile_inspector(&invalid, [("trace".into(), TRACE.into())].into(), TRACE).is_err(),
            "{invalid}"
        );
    }
    let invalid = "{ Ok(kaji.duplicates(\"invalid\").await?) }";
    assert!(compile_inspector(invalid, Default::default(), "invalid").is_err());
}

#[test]
fn inspector_cannot_import_queries() {
    assert!(
        compile_inspector(
            r#"{ Ok(kaji.import_query("docs.lookup").await?) }"#,
            Default::default(),
            TRACE
        )
        .is_err()
    );
}

#[test]
fn duplicates_cannot_run_in_either_join_lane() {
    for request in [
        format!("kaji.join2(kaji.duplicates({TRACE:?}),kaji.duplicates({TRACE:?}))"),
        format!("kaji.join2(kaji.grep(\"x\"),kaji.duplicates({TRACE:?}))"),
        format!("kaji.join2(kaji.duplicates({TRACE:?}),kaji.grep(\"x\"))"),
    ] {
        let source = format!("{{ {request}.await?; Ok(true) }}");
        assert_eq!(
            compile_inspector(&source, Default::default(), TRACE)
                .unwrap_err()
                .code,
            "S001"
        );
    }
}

#[test]
fn opaque_reports_are_owned_values_without_file_access() {
    for (tail, code) in [
        ("let moved=d; Ok(d)", "T004"),
        ("Ok(kaji.read(d,1).await?)", "T002"),
        ("Ok(kaji.grep_in(d,\"x\").await?)", "T002"),
        ("Ok(d.line)", "T002"),
    ] {
        let source = format!("{{ let d=kaji.duplicates({TRACE:?}).await?; {tail} }}");
        assert_eq!(
            compile_inspector(&source, Default::default(), TRACE)
                .unwrap_err()
                .code,
            code,
            "{source}"
        );
    }
}

#[test]
fn reports_can_be_returned_alongside_files() {
    let source = format!(
        "{{ let f=kaji.file(\"a\").await?; let d=kaji.duplicates({TRACE:?}).await?; Ok((f,d)) }}"
    );
    assert!(
        compile_inspector(&source, Default::default(), TRACE)
            .unwrap()
            .verify()
    );
}

#[test]
fn inspector_accepts_explicit_result_handling() {
    let source =
        format!("{{ match kaji.duplicates({TRACE:?}).await {{ Ok(d)=>Ok(d), Err(e)=>Err(e) }} }}");
    assert!(
        compile_inspector(&source, Default::default(), TRACE)
            .unwrap()
            .verify()
    );
}

#[test]
fn unused_inspector_context_preserves_images() {
    for source in [
        "{ Ok(true) }",
        "{ struct Duplicates { x:u64 } Ok(Duplicates{x:1}) }",
        "{ let xs=[1,2]; let n=xs.len(); Ok(n>0) }",
    ] {
        let regular = compile(source).unwrap();
        let inspector = compile_inspector(source, Default::default(), TRACE).unwrap();
        assert_eq!(inspector, regular);
        assert!(inspector.verify());
    }
}

#[test]
fn repeated_inspector_calls_charge_each_iteration() {
    let repeated =
        format!("{{ for n in [1,2] {{ kaji.duplicates({TRACE:?}).await?; }} Ok(true) }}");
    let image = compile_inspector(&repeated, Default::default(), TRACE).unwrap();
    assert!(image.verify());
    assert_eq!(image.cost.children, 2);
    assert_eq!(image.cost.parallel, 1);
    assert_eq!(image.cost.constant_bytes, TRACE.len() * 2);
}

#[test]
fn empty_loops_do_not_charge_inspector_calls() {
    let empty = format!(
        "{{ for n in [1,2].into_iter().skip(2) {{ kaji.duplicates({TRACE:?}).await?; }} Ok(true) }}"
    );
    let image = compile_inspector(&empty, Default::default(), TRACE).unwrap();
    assert!(image.verify());
    assert_eq!(image.cost.children, 0);
    assert_eq!(image.cost.constant_bytes, 0);
}

#[test]
fn collection_and_dependent_reads_share_one_entry_point() {
    let collection = compile(include_str!(
        "../../../../../docs/planning/examples/native-guest/collection-guest.rs"
    ))
    .unwrap();
    assert_eq!(collection.cost.children, 4);
    assert_eq!(collection.cost.parallel, 2);
    assert_eq!(collection.cost.pushes, 4);
    assert!(collection.verify());
    let two = compile(include_str!(
        "../../../../../docs/planning/examples/native-guest/async-guest.rs"
    ))
    .unwrap();
    assert_eq!(two.cost.page_bytes, 16384);
    assert_eq!(two.cost.parallel, 1);
}

#[test]
fn exact_reads_check_paths_ranges_types_and_ownership() {
    for path in [
        "",
        "*.rs",
        "a?",
        "[ab]",
        "{a,b}",
        "a\\b",
        "/a",
        "a/../b",
        "./a",
        "a//b",
        "a/",
        "a\nb",
        &"a".repeat(129),
    ] {
        let source = format!("{{ Ok(kaji.file({path:?}).await?) }}");
        assert_eq!(compile(&source).unwrap_err().code, "T009", "{source}");
    }
    for (expr, code) in [
        (r#"kaji.file(if true {"a"} else {"b"})"#, "T009"),
        ("kaji.read_at(f,0,1)", "T008"),
        ("kaji.read_at(f,1,0)", "T008"),
        ("kaji.read_at(f,1,if true {1} else {65})", "T002"),
        ("kaji.read_at(f,true,1)", "T002"),
        (r#"kaji.read_at(kaji.grep("x").await?,1,1)"#, "T002"),
        ("kaji.join2(kaji.read_at(f,1,1),kaji.read(f,2))", "T004"),
    ] {
        let source = format!(r#"{{ let f=kaji.file("a").await?; {expr}.await?; Ok(true) }}"#);
        assert_eq!(compile(&source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn guest_request_type_errors_point_to_the_offending_input() {
    for (call, input) in [
        ("kaji.read(true, 2)", "true"),
        ("kaji.read_at(f, false, 1)", "false"),
        ("kaji.read_at(f, 1, 65)", "65"),
        ("kaji.lookup_in(f, 123)", "123"),
        (r#"kaji.grep_in("path", "text")"#, r#""path""#),
        (
            r#"kaji.join2(kaji.grep("x"), kaji.lookup("y"))"#,
            r#"kaji.lookup("y")"#,
        ),
    ] {
        let source = format!(r#"{{ let f=kaji.file("a").await?; {call}.await?; Ok(true) }}"#);
        let error = compile(&source).unwrap_err();
        assert_eq!(error.code, "T002", "{source}");
        assert_eq!(&source[error.range], input, "{source}");
    }
}

#[test]
fn branches_charge_the_maximum_and_check_skipped_bodies() {
    let source = r#"{ let hit = if true { kaji.grep("a").await? } else { kaji.grep("b").await? }; Ok(kaji.read(hit, 1).await?) }"#;
    let image = compile(source).unwrap();
    assert_eq!(image.cost.children, 2);
    assert_eq!(image.cost.page_bytes, 8192);
    assert_eq!(
        compile(&source.replace("grep(\"b\")", "shell(\"b\")"))
            .unwrap_err()
            .code,
        "S001"
    );
    assert_eq!(
        compile(&source.replace("kaji.grep(\"b\").await?", "false"))
            .unwrap_err()
            .code,
        "T002"
    );
}

#[test]
fn consumed_hits_cannot_cross_joins_or_loop_back_edges() {
    for use_site in [
        r#"let _a = kaji.join2(kaji.read(h,1),kaji.read(h,1)).await?;"#,
        r#"if false { kaji.read(h,1).await?; } kaji.read(h,1).await?;"#,
        r#"for n in [1,2] { kaji.read(h,n).await?; }"#,
    ] {
        let source = format!(r#"{{ let h = kaji.grep("a").await?; {use_site} Ok(true) }}"#);
        let problem = compile(&source).unwrap_err();
        assert_eq!(problem.code, "T004");
        assert_eq!(&source[problem.range], "h");
    }
}

#[test]
fn rejects_missing_error_paths_and_inconsistent_collector_types() {
    for source in [
        r#"{ let unused = kaji.grep("x").await; Ok(true) }"#,
        r#"{ let x = kaji.lookup("x").await?; match x { Some(h) => Ok(h) } }"#,
        r#"{ kaji.grep("x").await; Ok(1) }"#,
    ] {
        assert_eq!(compile(source).unwrap_err().code, "T003");
    }
    let mismatch =
        r#"{ let mut out = kaji.collector(2)?; out.push(1)?; out.push(false)?; Ok(out) }"#;
    assert_eq!(compile(mismatch).unwrap_err().code, "T002");
    let overflow =
        r#"{ let mut out = kaji.collector(1)?; for n in [1,2] {out.push(n)?;} Ok(out) }"#;
    assert_eq!(compile(overflow).unwrap_err().code, "T008");
}

#[test]
fn diagnostics_are_utf8_byte_ranges_and_bound_parser_work() {
    let source = "{\r\n // 🦀 café\r\n Ok(kaji.read(1)?)\r\n}";
    let problem = compile(source).unwrap_err();
    assert_eq!(problem.code, "A001");
    assert_eq!(&source[problem.range], "kaji.read(1)");
    for source in [
        " ".repeat(8193),
        format!("{{ Ok({}1{}) }}", "(".repeat(35), ")".repeat(35)),
        format!("{{ {}Ok(1) }}", "let x=1;".repeat(230)),
        format!("{{ {}Ok(1) }}", "return ".repeat(100)),
    ] {
        assert_eq!(compile(&source).unwrap_err().code, "L001");
    }
}

#[test]
fn image_verification_rejects_instruction_and_credit_substitution() {
    let mut image = compile("{ Ok(if true {1} else {2}) }").unwrap();
    let copy = serde_json::from_slice::<Image>(&serde_json::to_vec(&image).unwrap()).unwrap();
    assert!(copy.verify());
    image.code[0] = Op::Jump(usize::MAX);
    assert!(!image.verify());
    image = copy;
    image.cost.fuel += 1;
    assert!(!image.verify());
}

#[test]
fn limits_apply_through_locals_and_skipped_paths() {
    assert!(compile(r#"{ let q = if true {"x"} else {""}; Ok(kaji.grep(q).await?) }"#).is_err());
    assert!(
        compile(
            r#"{ let n = if false {65} else {1}; Ok(kaji.read(kaji.grep("x").await?,n).await?) }"#
        )
        .is_err()
    );
    assert!(compile(r#"{ if false { unsafe {1;} } Ok(1) }"#).is_err());
    let repeated = format!("{{ let x = 1; {} Ok(x) }}", "let x = (x,x);".repeat(24));
    assert_eq!(compile(&repeated).unwrap_err().code, "T008");
}

#[test]
fn nested_results_must_be_handled_on_every_success_path() {
    let join = r#"kaji.join2(kaji.grep("x"), kaji.grep("y")).await?"#;
    for program in [
        format!("let _ = {join};"),
        format!("let unused = {join};"),
        format!("{join};"),
        format!("let rows = {join}; if true {{ for row in rows {{ row?; }} }}"),
        format!("for row in {join} {{ row?; break; }}"),
        format!("for _ in {join} {{}}"),
        r#"let _ = Some(kaji.grep("x").await);"#.into(),
        r#"let unused = (true, [kaji.grep("x").await]);"#.into(),
        r#"let mut out = kaji.collector(1)?; out.push(kaji.grep("x").await)?;"#.into(),
    ] {
        let source = format!("{{ {program} Ok(true) }}");
        assert_eq!(compile(&source).unwrap_err().code, "T003", "{source}");
    }
    for source in [
        format!("{{ Ok({join}) }}"),
        format!(r#"{{ let unused = {join}; if true {{ Err("failure") }} else {{ Ok(true) }} }}"#),
        r#"{ Ok(Some(kaji.grep("x").await)) }"#.into(),
        r#"{ let mut out = kaji.collector(1)?; out.push(kaji.grep("x").await)?; Ok(out) }"#.into(),
    ] {
        assert_eq!(compile(&source).unwrap_err().code, "T003", "{source}");
    }
}

#[test]
fn explicit_handling_discharges_nested_results() {
    for source in [
        r#"{ let rows=kaji.join2(kaji.grep("x"),kaji.grep("y")).await?;
            for row in rows.into_iter().rev() { row?; } Ok(true) }"#,
        r#"{ let x=Some(kaji.grep("x").await);
            match x { Some(row)=>{row?;}, None=>{} } Ok(true) }"#,
        r#"{ let mut out=kaji.collector(1)?; out.push(kaji.grep("x").await)?;
            for row in out { row?; } Ok(true) }"#,
        r#"{ let mut out=kaji.collector(1)?; out.push(1)?; let _=out; Ok(true) }"#,
    ] {
        assert!(compile(source).unwrap().verify(), "{source}");
    }
}

#[test]
fn raw_results_and_nested_dispatched_join_arguments_are_rejected() {
    for source in [
        r#"{ kaji.grep("x").await }"#,
        r#"{ Ok(kaji.grep("x").await) }"#,
        r#"{ let a=kaji.grep("x").await; a }"#,
        r#"{ Ok(kaji.join2(kaji.read(kaji.grep("x").await?,1),kaji.read(kaji.grep("y").await?,1)).await?) }"#,
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}

#[test]
fn nested_branches_and_match_bindings_have_one_owner_per_path() {
    let src = r#"{
        let h = kaji.lookup("case").await?;
        let flag = (1 == 2);
        let answer = match h {
            Some(item) => if flag {kaji.read(item,1).await?} else {kaji.read(item,2).await?},
            None => return Err("missing"),
        };
        Ok(answer)
    }"#;
    let image = compile(src).unwrap();
    assert_eq!(image.cost.children, 2);
    assert_eq!(image.cost.page_bytes, 8192);
}

#[test]
fn scalar_patterns_peek_before_consuming_the_selected_payload() {
    use crate::guest::vm::{Step, Vm};
    for source in [
        r#"{Ok(match Some(false) {Some(true)=>1, Some(false)=>2, None=>3})}"#,
        r#"{Ok(match 8 {1=>1,8=>2,_=>3})}"#,
        r#"{Ok(match Some("abc") {Some("missing")=>1,Some(text)=>if text=="abc" {2}else{3},None=>4})}"#,
    ] {
        let image = compile(source).unwrap();
        let mut vm = Vm::new(&image, "test", 32).unwrap();
        assert_eq!(
            vm.run(&image).unwrap(),
            Step::Complete(Ok(serde_json::json!(2)))
        );
    }
    for source in [
        r#"{Ok(match 2 {1=>true,2=>false})}"#,
        r#"{Ok(match "a" {"a"=>true,"a"=>false,_=>true})}"#,
        r#"{Ok(match Some(true) {Some(false)=>1, None=>2})}"#,
    ] {
        assert_eq!(compile(source).unwrap_err().code, "T003");
    }
}

#[test]
fn bounded_find_preserves_import_and_inspector_requirements() {
    let source = r#"{ let q=kaji.import_query("docs.lookup").await?;
        let files=kaji.find("*.rs",9).await?;
        let hit=kaji.grep(q).await?; let p=kaji.read(hit,1).await?;
        Ok((files.len(),p.complete)) }"#;
    let (image, _) = compile_bound(source, Default::default(), Some("docs.lookup")).unwrap();
    assert_eq!(image.profile(), ir::Profile::ImportQueryV3);
    assert!(image.verify());
    let source = format!(
        r#"{{ let files=kaji.find("*.rs",9).await?;
        Ok((files.len(),kaji.duplicates({TRACE:?}).await?)) }}"#
    );
    let image = compile_inspector(&source, Default::default(), TRACE).unwrap();
    assert_eq!(image.profile(), ir::Profile::InspectorV3);
    assert!(image.verify());
}

#[test]
fn find_accepts_literal_result_bounds() {
    for limit in 1..=32 {
        let source = format!(r#"{{ Ok(kaji.find("*.rs", {limit}).await?) }}"#);
        let image = compile(&source).unwrap();
        assert!(image.verify(), "{source}");
        assert_eq!(image.cost.children, 1, "{source}");
    }
}

#[test]
fn find_rejects_invalid_result_bounds() {
    for (limit, code) in [
        ("0", "T008"),
        ("33", "T008"),
        ("9u64", "T008"),
        ("n", "T002"),
        ("if true { 1 } else { 2 }", "T002"),
    ] {
        let source = format!(r#"{{ let n=9; Ok(kaji.find("*.rs", {limit}).await?) }}"#);
        assert_eq!(compile(&source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn find_result_bounds_control_per_file_costs() {
    for (args, children) in [
        (r#""*.rs""#, 9),
        (r#""*.rs", 1"#, 2),
        (r#""*.rs", 9"#, 10),
        (r#""*.rs", 31"#, 32),
    ] {
        let source = format!(
            r#"{{ for file in kaji.find({args}).await? {{ kaji.lookup_in(file, "x").await?; }} Ok(true) }}"#
        );
        let image = compile(&source).unwrap();
        assert!(image.verify(), "{source}");
        assert_eq!(image.cost.children, children, "{source}");
    }
}

#[test]
fn find_loop_respects_call_budget_and_take() {
    let source = r#"{
        for file in kaji.find("*.rs", 32).await? {
            kaji.lookup_in(file, "x").await?;
        }
        Ok(true)
    }"#;
    assert_eq!(compile(source).unwrap_err().code, "T008");
    let bounded = source.replace(
        r#"find("*.rs", 32).await?"#,
        r#"find("*.rs", 32).await?.into_iter().take(2)"#,
    );
    let image = compile(&bounded).unwrap();
    assert!(image.verify());
    assert_eq!(image.cost.children, 3);
}

#[test]
fn list_windows_bound_work_before_dispatch() {
    let source = r#"{
        let mut pages = kaji.collector(2)?;
        for file in kaji.find("*.rs").await?.into_iter().rev().skip(1).take(2) {
            if let Some(hit) = kaji.lookup_in(file, "fn test").await? {
                pages.push(kaji.read(hit, 1).await?)?;
            }
        }
        Ok(pages)
    }"#;
    let image = compile(source).unwrap();
    assert!(image.verify());
    assert_eq!(image.cost.children, 5);
    assert_eq!(image.cost.pushes, 2);
    assert_eq!(image.cost.page_bytes, 2 * 8192);
    assert_eq!(
        compile(&source.replace("take(2)", "take(3)"))
            .unwrap_err()
            .code,
        "T008"
    );
}

#[test]
fn optional_bindings_and_transforms_cannot_hide_moves_or_errors() {
    for source in [
        r#"{ if let Some(h) = kaji.lookup("x").await { Ok(h) } else { Err("no") } }"#,
        r#"{ let h = Some("x"); if let Some(x) = h {} Ok(h) }"#,
        r#"{ if let Some(x) = Some(1) {} Ok(x) }"#,
        r#"{ if let Some((x,x)) = Some((1,2)) {} Ok(true) }"#,
        r#"{ let Some(x) = Some(1) else { false }; Ok(x) }"#,
        r#"{ if let None = Some(kaji.grep("x").await) {} Ok(true) }"#,
        r#"{ let x = [1,2]; for n in x.into_iter().take(1) {} Ok(x) }"#,
        r#"{ for n in [1,2].into_iter().skip(2) { kaji.shell("bad").await?; } Ok(true) }"#,
        r#"{ for lane in kaji.join2(kaji.grep("x"),kaji.grep("y")).await?.into_iter().take(1) { lane?; } Ok(true) }"#,
        r#"{ let mut c=kaji.collector(2)?; c.push(1)?; for n in c {} Ok(c) }"#,
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
    for chain in [
        "take(1)",
        "into_iter().skip(0)",
        "into_iter().take(33)",
        "into_iter().rev(1)",
        "into_iter().skip(n)",
        "into_iter().map(1)",
        "into_iter(1)",
    ] {
        let source = format!("{{ let n=1; for x in [1,2].{chain} {{}} Ok(true) }}");
        assert!(compile(&source).is_err(), "{chain}");
    }
}

#[test]
fn named_declarations_are_nominal_complete_and_acyclic() {
    for (source, code) in [
        (
            "{ struct A { x:u64 } struct B { x:u64 } fn f(a:A)->u64 {a.x} Ok(f(B{x:1})) }",
            "T002",
        ),
        ("{ struct A { x:u64, y:bool } Ok(A{x:1}) }", "T002"),
        ("{ struct A { x:u64, y:u64 } Ok(A{x:1,x:2}) }", "N002"),
        ("{ struct A { x:u64 } Ok(A{x:true}) }", "T002"),
        ("{ struct A { x:u64 } Ok(A{y:1}) }", "T002"),
        ("{ struct Hit { line:u64 } Ok(1) }", "N002"),
        ("{ struct A { next:Option<A> } Ok(1) }", "N003"),
        ("{ struct A { v:B } enum B { Back(A), End } Ok(1) }", "N003"),
        (
            "{ enum E { A, B(u64) } let x=E::A; match x { E::A=>Ok(1) } }",
            "T003",
        ),
        ("{ enum E { A, B(u64) } Ok(E::A(1)) }", "T002"),
        ("{ enum E { A, B(u64) } Ok(E::B(true)) }", "T002"),
        ("{ struct R<T> { a:T, b:T } Ok(R{a:1,b:true}) }", "T002"),
        (
            r#"{ struct R<T> { a:T } let r=R{a:"x"}; Ok((r.a,r.a)) }"#,
            "T004",
        ),
        (
            r#"{ struct R<T> { a:T } Ok(R{a:kaji.grep("x").await}) }"#,
            "T003",
        ),
    ] {
        assert_eq!(compile(source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn helpers_reject_captures_recursion_effects_and_invalid_returns_even_when_unused() {
    for (source, code) in [
        ("{ fn f()->u64 {v} let v=1; Ok(v) }", "N001"),
        (
            "{ fn f()->u64 {if false { f() } else { 1 }} Ok(1) }",
            "N003",
        ),
        ("{ fn f()->u64 {g()} fn g()->u64 {f()} Ok(1) }", "N003"),
        ("{ fn f()->u64 {true} Ok(1) }", "T002"),
        (
            "{ fn f(v:bool)->u64 { if v {return true;} 1 } Ok(1) }",
            "T002",
        ),
        (
            "{ fn f()->u64 {break} for n in [1] { f(); } Ok(1) }",
            "S001",
        ),
        ("{ fn f<T>(v:T)->(T,T) {(v,v)} Ok(f(1)) }", "T004"),
        ("{ fn f<T>(v:T)->u64 {v} Ok(f(1)) }", "T002"),
        ("{ fn f(x:u64,x:u64)->u64 {x} Ok(1) }", "N002"),
        (r#"{ fn f()->Hit {kaji.grep("x").await?} Ok(1) }"#, "S001"),
        (
            "{ fn f()->u64 {let c=kaji.collector(1)?; 1} Ok(1) }",
            "S001",
        ),
        (
            "{ fn f<T>(v:T)->T {v} let v=f(1); fn g()->u64 {1} Ok(v) }",
            "S001",
        ),
    ] {
        assert_eq!(compile(source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn helper_expansion_is_bounded_before_emitting_an_exponential_body() {
    let source = |n| format!("{{ fn id(v:u64)->u64 {{v}} {} Ok(1) }}", "id(1);".repeat(n));
    assert!(compile(&source(64)).unwrap().verify());
    assert_eq!(compile(&source(65)).unwrap_err().code, "T008");
    let mut body = "fn f0()->u64 {1}".to_owned();
    for i in 1..=7 {
        let prev = i - 1;
        body.push_str(&format!("fn f{i}()->u64 {{f{prev}(); f{prev}()}}"));
    }
    assert_eq!(
        compile(&format!("{{ {body} Ok(f7()) }}")).unwrap_err().code,
        "T008"
    );
}

#[test]
fn declared_fields_constrain_empty_options_and_remain_independently_owned() {
    for source in [
        "{ struct R { x:Option<bool> } Ok(R{x:None}) }",
        "{ enum E { A(Option<bool>) } Ok(E::A(None)) }",
        "{ struct Both<T> { a:Option<T>, b:T } Ok(Both{a:None,b:true}) }",
        "{ struct R { a:String, b:String } fn swap(r:R)->(String,String) {(r.b,r.a)} Ok(swap(R{a:\"a\",b:\"b\"})) }",
    ] {
        assert!(compile(source).unwrap().verify(), "{source}");
    }
    for source in [
        "{ struct R { x:Option<bool> } let r=R{x:None}; Ok(if true { r.x } else { Some(1) }) }",
        "{ enum E { A(Option<bool>) } match E::A(None) { E::A(x) => Ok(if true {x} else {Some(1)}) } }",
    ] {
        assert_eq!(compile(source).unwrap_err().code, "T002", "{source}");
    }
}

#[test]
fn independent_comparisons_do_not_nest_like_type_arguments() {
    for op in ["<", "<=", ">", ">="] {
        let bindings: String = (0..32).map(|i| format!("let a{i} = 1 {op} 2;")).collect();
        let block = format!("{{ {bindings} Ok(a31) }}");
        assert!(compile(&block).unwrap().verify(), "{op}");
        let array = format!(
            "{{ let x=1; let y=2; Ok([{}]) }}",
            format!("x {op} y,").repeat(32)
        );
        assert!(compile(&array).unwrap().verify(), "{op}");
    }
    for source in [
        format!(
            "{{ enum E {{ A }} match E::A {{ E::A => Ok([{}]) }} }}",
            "1<2,".repeat(32)
        ),
        format!("{{ let union = 1; Ok([{}]) }}", "union<2,".repeat(32)),
    ] {
        assert!(compile(&source).unwrap().verify(), "{source}");
    }
}

#[test]
fn nested_type_syntax_and_expanded_layouts_are_bounded() {
    let nested = format!(
        "{{ fn f(a:{}bool{})->bool {{true}} Ok(1) }}",
        "Result<u64,".repeat(36),
        ">".repeat(36)
    );
    assert_eq!(compile(&nested).unwrap_err().code, "L001");
    let lower = format!("{}bool{}", "x<y,".repeat(36), ">".repeat(36));
    for source in [
        format!("{{ fn f(a:[{lower};1]) {{}} Ok(1) }}"),
        format!("{{ enum E {{ Value({lower}) }} Ok(1) }}"),
        format!("{{ let x = f::<{lower}>(); Ok(1) }}"),
        format!("{{ fn f(a:{}) {{}} Ok(1) }}", "x<y,".repeat(36)),
        format!(
            "{{ fn f(a:{}bool{}) {{}} Ok(1) }}",
            "x<fn()->y,".repeat(36),
            ">".repeat(36)
        ),
    ] {
        assert_eq!(compile(&source).unwrap_err().code, "L001", "{source}");
    }
    let mut defs = "struct R0 { x:u64 }".to_owned();
    for i in 1..=8 {
        let prev = i - 1;
        defs.push_str(&format!("struct R{i} {{a:R{prev},b:R{prev}}}"));
    }
    assert_eq!(
        compile(&format!("{{{defs} Ok(1)}}")).unwrap_err().code,
        "T008"
    );
}

#[test]
fn shared_arguments_require_every_owner_even_for_ignored_parameters() {
    for body in [
        "let moved = r; inspect(&r);",
        "let moved = r.hit; inspect(&r);",
        "if false { let moved = r.hit; } inspect(&r);",
        "for n in [1,2] { inspect(&r); let moved = r.hit; continue; }",
        "let moved = r; line(&r.hit);",
    ] {
        let source = format!(
            r#"{{
            struct R {{ hit: Hit, count: u64 }}
            fn inspect(x: &R) -> bool {{ true }}
            fn line(h: &Hit) -> u64 {{ h.line }}
            let r = R {{ hit: kaji.grep("x").await?, count: 1 }};
            {body}
            Ok(true)
        }}"#
        );
        let diag = compile(&source).unwrap_err();
        assert_eq!(diag.code, "T004", "{source}");
        assert!(matches!(&source[diag.range], "&r" | "&r.hit"));
    }
}

#[test]
fn a_pending_shared_argument_blocks_overlapping_moves_and_suspension() {
    for body in [
        "whole(&r, r.hit)",
        "part(&r.hit, r)",
        "same(&r.hit, r.hit)",
        "same(&r.hit, if true { r.hit } else { r.hit })",
        r#"same(&r.hit, kaji.grep("b").await?)"#,
        r#"same(&r.hit, { line(&r.hit); kaji.grep("b").await? })"#,
        r#"same(&r.hit, if false { kaji.grep("b").await? } else { r.hit })"#,
    ] {
        let source = format!(
            r#"{{
            struct R {{ hit: Hit, count: u64 }}
            fn whole(a: &R, b: Hit) -> bool {{ true }}
            fn part(a: &Hit, b: R) -> bool {{ true }}
            fn same(a: &Hit, b: Hit) -> bool {{ true }}
            fn line(h: &Hit) -> u64 {{ h.line }}
            let r = R {{ hit: kaji.grep("a").await?, count: 1 }};
            Ok({body})
        }}"#
        );
        assert_eq!(compile(&source).unwrap_err().code, "T005", "{source}");
    }
}

#[test]
fn shared_inputs_cannot_escape_mutate_duplicate_owners_or_submit_tools() {
    for source in [
        "{ fn f(a:&u64)->u64 {a} Ok(1) }",
        "{ fn f(a:&u64)->&u64 {a} Ok(1) }",
        "{ fn f(a:&Hit)->Result<Hit,ToolError> {Ok(a)} Ok(1) }",
        "{ fn f(a:&Hit)->Option<Hit> {Some(*a)} Ok(1) }",
        "{ fn f<T>(a:&T)->T {*a} Ok(1) }",
        "{ fn f(a:&[u64])->bool {let copy = *a; true} Ok(1) }",
        "{ fn f(a:&[Hit])->bool {for item in a {} true} Ok(1) }",
        "{ fn f(a:&Hit)->bool {let copy = [a,a]; true} Ok(1) }",
        "{ fn f(a:&Hit)->Hit {consume(a)} fn consume(a:Hit)->Hit {a} Ok(1) }",
        "{ struct R {hit:Hit} fn f(a:&R)->Hit {a.hit} Ok(1) }",
        "{ struct R {x:&Hit} Ok(1) }",
        "{ fn f(a:&mut u64)->u64 {*a} Ok(1) }",
        "{ fn f(mut a:&u64)->u64 {*a} Ok(1) }",
        "{ fn f(a:&&u64)->u64 {**a} Ok(1) }",
        "{ fn f(a:&u64)->u64 {f(a)} Ok(1) }",
        "{ fn f(a:&u64)->u64 {g(a)} fn g(a:&u64)->u64 {f(a)} Ok(1) }",
        r#"{ fn f(a:&Hit)->Hit {kaji.grep("x").await?} Ok(1) }"#,
        "{ fn f(a:&Hit)->bool {kaji.collector(2)?; true} Ok(1) }",
        "{ fn f(a:&u64)->u64 {*a} Ok(f(&1)) }",
        "{ fn f(a:&u64)->u64 {*a} let x=1; Ok(f(x)) }",
        "{ fn f(a:&u64)->u64 {*a} let x=1; Ok(f(&mut x)) }",
        "{ fn f(a:&bool)->bool {*a} let x=1; Ok(f(&x)) }",
        "{ fn f(a:&u64)->u64 {*a} {let x=1;} Ok(f(&x)) }",
        "{ fn f<T>(a:&T)->bool {true} let mut c=kaji.collector(1)?; c.push(1)?; Ok(f(&c)) }",
        r#"{ fn f<T>(a:&[T])->bool {a.is_empty()} let rows=kaji.join2(kaji.grep("x"),kaji.grep("y")).await?; Ok(f(&rows)) }"#,
        r#"{ let a=1; let b=&a; kaji.grep("x").await?; Ok(*b) }"#,
        r#"{ fn f(a:&Hit)->u64 {a.line} let h=kaji.grep("x").await?; let n=f(&h); Ok(kaji.read(h,n).await?) }"#,
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}

#[test]
fn repeated_shared_reads_do_not_grant_an_extra_move() {
    for (source, owner) in [
        (
            r#"{ fn f(h:&Hit)->u64 {h.line} let h=kaji.grep("x").await?; f(&h); f(&h); Ok((h,h)) }"#,
            "h",
        ),
        (
            "{ fn f<T>(a:&[T])->bool {a.is_empty()} let a=[1,2]; f(&a); f(&a); Ok((a,a)) }",
            "a",
        ),
    ] {
        let diag = compile(source).unwrap_err();
        assert_eq!(diag.code, "T004");
        assert_eq!(&source[diag.range], owner);
    }
}

#[test]
fn callbacks_are_synchronous_repeatable_and_cannot_escape() {
    for (body, code) in [
        ("map(|n| captured)", "T007"),
        ("map(|n| if false {captured} else {\"new\"})", "T007"),
        ("map(|n| (n, captured))", "T007"),
        ("map(|n| {out.push(n)?; n})", "T006"),
        ("map(|n| {return Err(\"outside\");})", "T006"),
        ("map(|n| {break;})", "T006"),
        ("filter(|n| {continue;})", "T006"),
        ("map(|n| kaji.grep(\"x\").await?)", "T006"),
        (
            "map(|n| if false {kaji.grep(\"x\").await?} else {n})",
            "T006",
        ),
        ("map(move |n| n)", "T006"),
        ("map(async |n| n)", "T006"),
        ("map(|n,m| n)", "T006"),
        ("map(|n| &n)", "T005"),
        ("map(|n| Some(Ok(n)))", "T003"),
        ("map(|n| None)", "T001"),
        ("filter(|n| n == 1)", "T005"),
        ("filter(|n| *n)", "T002"),
        ("filter(|mut n| true)", "T006"),
    ] {
        // Check even a callback whose input is statically empty.
        let source = format!(
            r#"{{ let captured="x"; let mut out=kaji.collector(1)?; out.push(1)?;
            for x in [1].into_iter().skip(1).{body} {{}} Ok(out) }}"#
        );
        let diag = compile(&source).unwrap_err();
        assert_eq!(diag.code, code, "{source}: {diag:?}");
        assert!(!source[diag.range].is_empty());
    }
    for source in [
        "{ let f=|n| n; Ok(f) }",
        "{ Ok(Some(|n| n)) }",
        "{ Ok([1].into_iter().map(|n| n)) }",
        r#"{ for n in ["x"].into_iter().map(|x| (x,x)) {} Ok(1) }"#,
        r#"{ for n in ["x"].into_iter().filter(|x| *x == "x") {} Ok(1) }"#,
        r#"{ for n in [kaji.grep("x").await].into_iter().map(|_| 1) {} Ok(1) }"#,
        r#"{ for n in kaji.join2(kaji.grep("x"),kaji.grep("y")).await?.into_iter().filter(|_|true) {} Ok(1) }"#,
        r#"{ fn line(h:&Hit)->u64 {h.line} let h=kaji.grep("x").await?;
            let moved=h; for n in [1].into_iter().map(|_| line(&h)) {} Ok(1) }"#,
        r#"{ struct R {hit:Hit} let r=R{hit:kaji.grep("x").await?};
            for n in [1].into_iter().map(|_| r.hit) {} Ok(1) }"#,
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}

#[test]
fn callback_fuel_and_downstream_effects_use_the_incoming_bound() {
    let source = r#"{
        let mut out=kaji.collector(2)?;
        for q in ["x","y","z"].into_iter().map(|q| q).filter(|_| false).take(2) {
            out.push(kaji.grep(q).await?)?;
        }
        Ok(out)
    }"#;
    let image = compile(source).unwrap();
    assert_eq!(image.cost.children, 2);
    assert_eq!(image.cost.pushes, 2);
    assert_eq!(
        compile(&source.replace("take(2)", "take(3)"))
            .unwrap_err()
            .code,
        "T008"
    );
    let shorter = source.replace(
        "map(|q| q).filter(|_| false).take(2)",
        "take(2).map(|q| q).filter(|_| false)",
    );
    assert!(image.cost.fuel > compile(&shorter).unwrap().cost.fuel);

    let input = format!("[{}]", "1,".repeat(32));
    let costly = format!(
        "{{for a in {input} {{for b in {input} {{for c in {input}.into_iter().map(|x|x) {{}}}}}} Ok(1)}}"
    );
    assert_eq!(compile(&costly).unwrap_err().code, "T008");
}

#[test]
fn callback_expansion_checks_the_owned_byte_limit_before_any_tool() {
    let input = format!("[{}]", "1,".repeat(32));
    let program = |size| {
        format!(
            r#"{{for a in {input} {{for b in {input}.into_iter().map(|_| "{}") {{}}}} Ok(1)}}"#,
            "x".repeat(size)
        )
    };
    let full = compile(&program(1024)).unwrap();
    assert_eq!(full.cost.constant_bytes, ir::MAX_OWNED);
    assert!(full.verify());
    assert_eq!(compile(&program(1025)).unwrap_err().code, "T008");
}

#[test]
fn projections_keep_one_owner_for_each_nested_field() {
    let setup = r#"struct I { a:String, b:String } struct O { inner:I }
        let o=O{inner:I{a:"a",b:"b"}};"#;
    for sibling in ["o.inner.b", "(o.inner).b"] {
        compile(&format!("{{ {setup} Ok((o.inner.a,{sibling})) }}")).unwrap();
    }
    for moved in ["o.inner.a", "o.inner", "(o)"] {
        assert_eq!(
            compile(&format!("{{ {setup} Ok((o.inner.a,{moved})) }}"))
                .unwrap_err()
                .code,
            "T004"
        );
    }
}

#[test]
fn borrowing_a_nested_record_requires_and_protects_every_inner_owner() {
    let prefix = r#"struct I { a:String,b:String } struct O { inner:I }
        fn check(o:&O, s:String)->bool {true}
        let o=O{inner:I{a:"a",b:"b"}};"#;
    for (expr, code) in [
        ("Ok(check(&o,o.inner.b))", "T005"),
        ("let a=o.inner.a; Ok(check(&o,a))", "T004"),
    ] {
        assert_eq!(
            compile(&format!("{{ {prefix} {expr} }}")).unwrap_err().code,
            code
        );
    }
}

#[test]
fn nested_loans_can_span_multiple_register_groups() {
    let image = compile(
        "{
        struct I { a:bool,b:bool,c:bool,d:bool,e:bool,f:bool }
        struct O { p:I,q:I,r:I }
        fn row()->I { I{a:true,b:true,c:true,d:true,e:true,f:true} }
        fn inspect(o:&O)->bool { o.r.f }
        let o=O{p:row(),q:row(),r:row()}; Ok(inspect(&o))
    }",
    )
    .unwrap();
    assert!(image.verify());
}

#[test]
fn a_shared_parameter_constrains_the_same_local_across_calls() {
    let valid = "{ fn any<T>(v:&Option<T>)->bool{true}
        fn forward(v:&Option<bool>)->bool{any(v)} let x=None; Ok(forward(&x)) }";
    assert!(compile(valid).unwrap().verify());
    for src in [
        "{ fn b(v:&Option<bool>)->bool{true} fn n(v:&Option<u64>)->bool{true}
           let x=None; Ok((b(&x),n(&x))) }",
        "{ fn f(v:&Option<bool>,w:&Option<u64>)->bool{true} let x=None; Ok(f(&x,&x)) }",
    ] {
        assert_eq!(compile(src).unwrap_err().code, "T002");
    }
}

#[test]
fn block_bodies_keep_original_spans_and_the_same_resource_checks() {
    let body = "let f = kaji.file(\"a\").await?;\nOk(kaji.read_at(f,1,64).await?)";
    let bare = compile(body).unwrap();
    let braced = compile(&format!("{{{body}}}")).unwrap();
    assert_eq!(bare.source, body);
    assert_eq!(bare.cost, braced.cost);
    assert_eq!(bare.code, braced.code);
    assert_eq!(bare.cost.page_bytes, 8192);
    assert!(bare.verify());
    let source = "// 🦀\nlet a = kaji.file(\"a\").await?; Ok((a,a))";
    let d = compile(source).unwrap_err();
    assert_eq!(d.code, "T004");
    assert_eq!(&source[d.range], "a");
    for invalid in [
        body.replace("64", "65"),
        "Ok(true);".into(),
        "unsafe { run() }; Ok(true)".into(),
        "{Ok(1)} Ok(2)".into(),
    ] {
        assert!(compile(&invalid).is_err(), "{invalid}");
    }
}

#[test]
fn terminal_errors_can_propagate_with_a_second_join_pending() {
    for handle in ["r?;", "match r { Ok(_) => {}, Err(e) => return Err(e) }"] {
        let source = format!(
            r#"{{
            let a=kaji.join2(kaji.grep("a"),kaji.grep("b")).await?;
            let b=kaji.join2(kaji.grep("c"),kaji.grep("d")).await?;
            for r in a {{ {handle} }}
            for r in b {{ r?; }}
            Ok(true)
        }}"#
        );
        assert!(compile(&source).unwrap().verify());
    }
}

#[test]
fn indexed_reads_require_owned_items_or_copyable_scalars_and_settled_lanes() {
    for (expr, method) in [
        ("xs.get(0)", "get"),
        ("xs.get(0)?", "get"),
        ("xs.get(0).copied()?", "copied"),
        ("xs.into_iter().nth(0)?", "nth"),
    ] {
        let source = format!("{{ let xs=[1,2]; Ok({expr}) }}");
        let advice = compile(&source).unwrap_err();
        assert_eq!(advice.code, "T011");
        assert_eq!(&source[advice.range], method);
        assert!(advice.hint.contains("Match the Option"));
    }
    for (source, code) in [
        ("{ let x=[1]; Ok(x.nth(0)) }", "S001"),
        (
            "{ fn f(xs:&[u64])->Option<u64> {xs.into_iter().nth(0)} Ok(true) }",
            "T005",
        ),
        ("{ let x=[1]; Ok(x.get(true).copied()) }", "T002"),
        ("{ let x=[1]; Ok(x.into_iter().nth(65536)) }", "T008"),
        ("{ let x=[1]; Ok(x.into_iter().nth(0u64)) }", "S001"),
        (
            "{ let x=[1]; let y=x.into_iter().nth(0); Ok(x.len()) }",
            "T004",
        ),
        (
            r#"{ let x=kaji.grep_all("a").await?; Ok(x.get(0).copied()) }"#,
            "T011",
        ),
        (
            r#"{ let x=kaji.join2(kaji.grep("a"),kaji.grep("b")).await?;
            Ok(x.into_iter().nth(0)) }"#,
            "T003",
        ),
        (
            r#"{ let x=kaji.join2(kaji.grep("a"),kaji.grep("b")).await?;
            Ok([Some(x)].into_iter().nth(9)) }"#,
            "T003",
        ),
        (
            r#"{ let numbers=[1,65]; let h=kaji.grep("x").await?;
            if let Some(n)=numbers.get(0).copied() { Ok(Some(kaji.read(h,n).await?)) }
            else { Ok(None) } }"#,
            "T002",
        ),
    ] {
        assert_eq!(compile(source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn borrowed_lookup_blocks_escape_mutation_and_suspension() {
    for (source, code) in [
        (
            "{ let a=[1]; let b=a; Ok(match a.get(0){Some(x)=>*x,None=>1}) }",
            "T004",
        ),
        ("{ let a=[1]; let x=a.get(0); Ok(x) }", "T011"),
        (
            "{ let a=[1]; let Some(x)=a.get(0) else { return Err(\"missing\") }; Ok(*x) }",
            "T011",
        ),
        (
            "{ let a=[1]; Ok(match a.get(0){Some(x)=>Some(x),None=>None}) }",
            "T005",
        ),
        (
            "{ let a=[1]; if let Some(x)=a.get(0){let b=a;} Ok(true) }",
            "T005",
        ),
        (
            "{ let a=[1]; if let Some(x)=a.get({let b=a; 1}){} Ok(true) }",
            "T005",
        ),
        (
            "{ let a=[1]; if let Some(x)=a.get(0){}else{let h=kaji.grep(\"x\").await?;} Ok(true) }",
            "T005",
        ),
        (
            "{ let a=[1]; if let Some(x)=a.get(0){let h=kaji.grep(\"x\").await?;} Ok(true) }",
            "T005",
        ),
        (
            "{ let mut a=kaji.collector(2)?; a.push(1)?; if let Some(x)=a.get(0){a.push(*x)?;} Ok(a) }",
            "T005",
        ),
        (
            "{ let mut a=kaji.collector(2)?; a.push(1)?; if let Some(x)=a.get({a.push(1)?; 1}){} Ok(a) }",
            "T005",
        ),
        (
            "{ let a=[1]; if let Some(x)=a.get(0){if let Some(y)=a.get(0){} let b=a;} Ok(true) }",
            "T005",
        ),
        (
            "{ let a=[1]; Ok(match a.get(0){Some(mut x)=>*x,None=>1}) }",
            "S001",
        ),
        (
            "{ let a=[1]; Ok(match a.get(0){Some(x)=>*x,_=>1}) }",
            "S001",
        ),
        ("{ let a=[1]; Ok(match a.get(0){Some(x)=>*x}) }", "T003"),
        (
            "{ let a=[\"x\"]; if let Some(x)=a.get(0){let s=*x;} Ok(true) }",
            "T005",
        ),
        (
            "{ let a=kaji.grep_all(\"x\").await?; if let Some(h)=a.get(0){let z=h;} Ok(true) }",
            "T005",
        ),
        (
            "{ let a=kaji.join2(kaji.grep(\"x\"),kaji.grep(\"y\")).await?; if let Some(h)=a.get(0){} Ok(true) }",
            "T003",
        ),
        (
            "{ let mut a=kaji.collector(2)?; a.push(1)?; let n=match a.get(0){Some(x)=>*x,None=>1}; let h=kaji.grep(\"x\").await?; Ok(kaji.read(h,n).await?) }",
            "T002",
        ),
    ] {
        assert_eq!(compile(source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn loop_carried_collectors_keep_nested_element_bounds() {
    for consume in ["let _=c.into_iter().nth(0);", "for row in c {}"] {
        let source = format!(
            r#"{{
            let mut c=kaji.collector(3)?;
            c.push([2])?;
            for take in [false,true] {{
                if take {{ {consume} break; }}
                c.push([1])?;
            }}
            Ok(true)
        }}"#
        );
        compile(&source).unwrap();
        for larger in ["[65]", "[1,2]"] {
            let wider = source.replace("[1]", larger);
            let diagnostic = compile(&wider).unwrap_err();
            assert_eq!(diagnostic.code, "T012");
            assert_eq!(&wider[diagnostic.range], larger);
        }
    }
}

#[test]
fn sequence_lengths_preserve_ownership_and_positive_read_bounds() {
    for (source, code) in [
        (r#"{ let xs=[1,2]; let moved=xs; Ok(xs.len()) }"#, "T004"),
        (
            r#"{ let mut out=kaji.collector(1)?; out.push(1)?; for x in out {} Ok(out.is_empty()) }"#,
            "T004",
        ),
        ("{ let x=true; Ok(x.len()) }", "T002"),
        ("{ let x=[1,2]; Ok(x.len(1)) }", "A001"),
        (
            r#"{ let x=kaji.join2(kaji.grep("x"),kaji.grep("y")).await?; Ok(x.len()) }"#,
            "T003",
        ),
        (
            r#"{ let xs=[1,2]; let h=kaji.grep("x").await?; Ok(kaji.read(h,xs.len()).await?) }"#,
            "T002",
        ),
        (
            r#"{ fn size(s:&String)->u64 { s.len() } let x="";
            let f=kaji.file("a").await?; Ok(kaji.read_at(f,size(&x),1).await?) }"#,
            "T002",
        ),
        (
            r#"{ let s=""; let n=if true {1} else {s.len()};
            let f=kaji.file("a").await?; Ok(kaji.read_at(f,1,n).await?) }"#,
            "T002",
        ),
    ] {
        assert_eq!(compile(source).unwrap_err().code, code, "{source}");
    }
}

#[test]
fn folds_require_repeatable_owned_values_and_invariant_bounds() {
    for (fold, code) in [
        ("fold(true, |_,n| n)", "T002"),
        ("fold(1, |x,x| x)", "N002"),
        ("fold(1, |x| x)", "T006"),
        ("fold(1, move |a,_| a)", "T006"),
        ("fold(1, |a,_| { return Err(\"stop\"); a })", "T006"),
        (
            "fold(1, |a,_| { let f=kaji.file(\"x\").await?; a })",
            "T006",
        ),
        ("fold(1, |_,n| [1].into_iter().fold(n, |a,_| a))", "T006"),
        ("fold(\"\", |_,_| outside)", "T007"),
        ("fold(\"\", |a,_| {let x=a; a})", "T004"),
        ("fold(1, |_,n| Ok(n))", "T003"),
        ("fold([1], |_,_| [1,2])", "T002"),
    ] {
        let src = format!("{{ let outside=\"secret\"; Ok([1,2].into_iter().{fold}) }}");
        assert_eq!(compile(&src).unwrap_err().code, code, "{src}");
    }
    for src in [
        r#"{ let lanes=kaji.join2(kaji.grep("a"),kaji.grep("b")).await?;
            Ok(lanes.into_iter().fold(false,|a,_|a)) }"#,
        r#"{ Ok([1].into_iter().fold(Some(Ok(1)),|a,_|a)) }"#,
    ] {
        assert_eq!(compile(src).unwrap_err().code, "T003");
    }
    let bad = r#"{ let h=kaji.grep("x").await?;
        let n=[1,65].into_iter().fold(1,|_,x|x); Ok(kaji.read(h,n).await?) }"#;
    assert!(compile(bad).is_err());
}
