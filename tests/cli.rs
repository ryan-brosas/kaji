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
