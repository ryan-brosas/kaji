use std::process::Command;

#[test]
fn runs_example() {
    let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .args(["run", "../../examples/members.json", "../../Cargo.toml"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"members = [\"crates/*\"]\n");
}

#[test]
fn rejects_unknown_operations_and_fields() {
    for json in [
        r#"{"steps":[{"op":"shell"}]}"#,
        r#"{"steps":[{"op":"count","extra":1}]}"#,
    ] {
        assert!(serde_json::from_str::<fabric::Program>(json).is_err());
    }
}
