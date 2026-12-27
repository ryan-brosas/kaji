use super::*;
use serde_json::json;

#[test]
fn payload_identity_pins_values_and_source_but_ignores_map_order_and_encoding() {
    let plain = r#"{"source":"{ Ok(1) }"}"#;
    let empty = r#"{"payloads":{},"source":"{ Ok(1) }"}"#;
    assert_eq!(fingerprint(plain).unwrap(), fingerprint(empty).unwrap());
    let legacy = check::compile("{ Ok(1) }").unwrap();
    assert_eq!(validate(empty).unwrap(), legacy);
    assert!(
        serde_json::to_value(legacy)
            .unwrap()
            .get("payloads")
            .is_none()
    );

    let raw = r#"{"source":"{ Ok(1) }","payloads":{"a":"x","b":"y"}}"#;
    let reordered = r#"{"payloads":{"b":"y","\u0061":"\u0078"}, "source":"{ Ok(1) }"}"#;
    let id = fingerprint(raw).unwrap();
    assert_eq!(id, fingerprint(reordered).unwrap());
    assert_eq!(validate(raw).unwrap(), validate(reordered).unwrap());
    for changed in [
        raw.replace('x', "z"),
        raw.replace("Ok", " Ok"),
        raw.replace("\"b\"", "\"B\""),
    ] {
        assert_ne!(id, fingerprint(&changed).unwrap());
    }
}

#[test]
fn payload_shape_and_utf8_limits_apply_to_all_request_entry_points() {
    let many: Payloads = (0..17).map(|i| (i.to_string(), String::new())).collect();
    for bad in [
        r#"{"source":"{ Ok(1) }","payloads":{"a":"x","\u0061":"y"}}"#.into(),
        r#"{"source":"{ Ok(1) }","payloads":{},"payloads":{}}"#.into(),
        r#"{"source":"{ Ok(1) }","payloads":null}"#.into(),
        r#"{"source":"{ Ok(1) }","payloads":{"x":1}}"#.into(),
        r#"{"source":"{ Ok(1) }","payloads":{"":""}}"#.into(),
        r#"{"source":"{ Ok(1) }","payloads":{"bad/name":"x"}}"#.into(),
        json!({"source":"{ Ok(1) }","payloads":{"k".repeat(65):"x"}}).to_string(),
        json!({"source":"{ Ok(1) }","payloads":many}).to_string(),
        json!({"source":"{ Ok(1) }","payloads":{"a":"é".repeat(4096),"b":"x"}}).to_string(),
    ] {
        assert!(!execute::valid(&bad));
        assert!(fingerprint(&bad).is_err());
        assert!(validate(&bad).is_err());
    }
}

#[test]
fn payload_is_owned_data_and_never_parsed_as_guest_source() {
    let source = r#"{ fn input() -> String { kaji.payload("v") } Ok(input()) }"#;
    let value = "\"; kaji.grep(\"other\").await?;\n//\0";
    let raw = json!({"source":source, "payloads":{"v":value}}).to_string();
    let image = validate(&raw).unwrap();
    assert_eq!(image.source, source);
    assert_eq!(image.cost.constant_bytes, value.len());
    let mut vm = vm::Vm::new(&image, "scope", 0).unwrap();
    assert_eq!(
        vm.run(&image).unwrap(),
        vm::Step::Complete(Ok(json!(value)))
    );
    assert_eq!(vm.charged(), 0);
}

#[test]
fn file_payloads_must_be_exact_and_known_during_preflight() {
    let source =
        r#"{ let f=kaji.file("first").await?; Ok(kaji.file(kaji.payload("file")).await?) }"#;
    for path in [
        "",
        "..",
        "../file",
        "**/*.rs",
        "a//b",
        "/tmp",
        "a/./b",
        "a\\b",
        &"a".repeat(129),
    ] {
        let raw = json!({"source":source,"payloads":{"file":path}}).to_string();
        assert_eq!(validate(&raw).unwrap_err().unwrap().code, "T009");
    }
    let missing = json!({"source":source}).to_string();
    assert_eq!(validate(&missing).unwrap_err().unwrap().code, "T010");
    for expr in ["file", "other.payload(\"file\")", "kaji.payload(file)"] {
        let source = format!(r#"{{ let file="file"; Ok(kaji.file({expr}).await?) }}"#);
        let raw = json!({"source":source,"payloads":{"file":"sample"}}).to_string();
        assert!(validate(&raw).is_err());
    }
}

#[test]
fn payload_errors_reject_the_whole_program_before_any_child_is_admitted() {
    for (expr, code) in [
        (r#"kaji.payload("missing")"#, "T010"),
        (r#"kaji.payload(kaji.payload("q"))"#, "T010"),
        (r#"kaji.grep(kaji.payload("q")).await?"#, "T002"),
        (r#"kaji.file(kaji.payload("q")).await?"#, "T009"),
    ] {
        let source = format!(r#"{{ let f=kaji.file("a").await?; Ok({expr}) }}"#);
        let raw = json!({"source":source,"payloads":{"q":"bad\nquery"}}).to_string();
        assert_eq!(validate(&raw).unwrap_err().unwrap().code, code);
    }

    let source = format!(
        r#"{{ for a in [{}] {{ for b in [1,2,3,4,5] {{ let s=kaji.payload("v"); }} }} Ok(1) }}"#,
        "1,".repeat(32)
    );
    let raw = json!({"source":source,"payloads":{"v":"x".repeat(8192)}}).to_string();
    assert!(execute::valid(&raw));
    assert_eq!(validate(&raw).unwrap_err().unwrap().code, "T008");
}

#[test]
fn fabric_payload_encodings_have_one_image_and_one_identity() {
    // resolveFabricExecPayloads at da33bf1, tested with Node 24.
    let source = r#"Ok(kaji.payload("query"))"#;
    let map = json!({"query":"fn ready(\n\"π\"", "unused":"{}"});
    let canonical = json!({"source": source, "payloads": map}).to_string();
    let expected = validate(&canonical).unwrap();
    for field in ["payloads", "strings"] {
        let mut value = map.clone();
        for _ in 0..3 {
            let raw = json!({"source":source,(field):value}).to_string();
            assert_eq!(validate(&raw).unwrap(), expected);
            assert_eq!(fingerprint(&raw).unwrap(), fingerprint(&canonical).unwrap());
            value = json!(value.to_string());
        }
        assert!(!execute::valid(
            &json!({"source":source,(field):value}).to_string()
        ));
    }
}

#[test]
fn decoded_payloads_still_reject_duplicate_keys_conflicts_and_oversize_values() {
    let source = "Ok(1)";
    for invalid in [
        r#"{"x":"one","\u0078":"two"}"#.to_owned(),
        r#"{"x":"value"} trailing"#.to_owned(),
        json!({"x":42}).to_string(),
        json!({"x":"π".repeat(4097)}).to_string(),
        json!({"":"empty key"}).to_string(),
    ] {
        for encoded in [invalid.clone(), json!(invalid).to_string()] {
            let raw = json!({"source":source,"strings":encoded}).to_string();
            assert!(!execute::valid(&raw));
            assert!(fingerprint(&raw).is_err());
        }
    }
    let conflict = json!({"source":source, "payloads":{"x":"a"}, "strings":{"x":"b"}});
    assert!(!execute::valid(&conflict.to_string()));
}
