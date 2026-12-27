use std::process::{Command, Output};

fn kaji(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kaji"))
        .args(args)
        .output()
        .expect("run kaji")
}

#[test]
fn shows_usage_by_default() {
    let output = kaji(&[]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Usage: kaji"));
}

#[test]
fn reports_runtime_version() {
    let output = kaji(&["--version"]);
    assert!(output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains(&format!("runtime {}", kaji_runtime::VERSION))
    );
}

#[test]
fn rejects_extra_arguments() {
    assert_eq!(kaji(&["--help", "extra"]).status.code(), Some(2));
}

#[test]
fn runs_example() {
    let out = kaji(&["run", "examples/members.json", "Cargo.toml"]);
    assert!(out.status.success());
    assert_eq!(out.stdout, b"members = [\"crates/kaji-runtime\"]\n");
}

#[test]
fn rejects_invalid_program() {
    let out = kaji(&["run", "Cargo.toml", "Cargo.toml"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
}

#[test]
fn rejects_unknown_operations_and_fields() {
    for json in [
        r#"{"steps":[{"op":"shell"}]}"#,
        r#"{"steps":[{"op":"count","extra":1}]}"#,
    ] {
        assert!(serde_json::from_str::<kaji_runtime::fabric::Program>(json).is_err());
    }
}
