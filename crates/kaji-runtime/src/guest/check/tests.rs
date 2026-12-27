use super::*;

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
            r#"{ let n = if false {9} else {1}; Ok(kaji.read(kaji.grep("x").await?,n).await?) }"#
        )
        .is_err()
    );
    assert!(compile(r#"{ if false { unsafe {1;} } Ok(1) }"#).is_err());
    let repeated = format!("{{ let x = 1; {} Ok(x) }}", "let x = (x,x);".repeat(24));
    assert_eq!(compile(&repeated).unwrap_err().code, "T008");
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
