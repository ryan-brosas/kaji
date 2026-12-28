use std::process::{Command, Output};

fn kaji(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args(args)
        .output()
        .expect("run kaji")
}

#[test]
fn shows_usage_by_default() {
    let output = kaji(&[]);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let help = kaji(&["--help"]);
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    assert_eq!(help.stdout, output.stdout);
    let usage = String::from_utf8(help.stdout).unwrap();
    if !cfg!(any(
        feature = "inspect",
        feature = "fix",
        feature = "remote",
        feature = "profiles"
    )) {
        assert_eq!(usage, include_str!("../../../tests/fixtures/help.txt"));
    }
    assert!(usage.contains("Usage: kaji"));
    let linux = cfg!(target_os = "linux");
    let inspect = cfg!(feature = "inspect");
    let remote = cfg!(feature = "remote");
    let fix = cfg!(feature = "fix") && linux;
    for (name, enabled) in [
        ("run", true),
        ("profile", cfg!(feature = "profiles")),
        ("skills", linux && cfg!(feature = "profiles")),
        ("ask", inspect),
        ("doctor", inspect),
        ("session", inspect),
        ("resume", inspect),
        ("review", linux && (inspect || remote)),
        ("program", inspect || remote),
        ("mcp", linux && inspect),
        ("fix", fix),
        ("work", linux && inspect && cfg!(feature = "author")),
        ("job", fix),
        ("team", fix),
        ("remote", linux && remote),
    ] {
        assert_eq!(usage.contains(&format!("\n  {name} ")), enabled, "{name}");
    }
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
    assert_eq!(
        out.stdout,
        b"members = [\"apps/cli\", \"packages/kaji-runtime\"]\n"
    );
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

#[test]
fn replay_transcripts() {
    for (args, status, stdout, stderr) in [
        (&["--version"][..], 0, "kaji 0.1.0 (runtime 0.1.0)\n", ""),
        (
            &["--help", "extra"],
            2,
            "",
            "Invalid arguments. Run 'kaji --help' for usage.\n",
        ),
        (
            &["run", "Cargo.toml", "Cargo.toml"],
            1,
            "",
            "kaji: expected value at line 1 column 2\n",
        ),
        (
            &["run", "examples/members.json", "Cargo.toml"],
            0,
            "members = [\"apps/cli\", \"packages/kaji-runtime\"]\n",
            "",
        ),
    ] {
        let out = kaji(args);
        assert_eq!(out.status.code(), Some(status), "{args:?}");
        assert_eq!(out.stdout, stdout.as_bytes(), "{args:?}");
        assert_eq!(out.stderr, stderr.as_bytes(), "{args:?}");
    }
}

#[test]
fn bounds_program_and_input_before_execution() {
    let dir = std::env::temp_dir().join(format!("kaji-limits-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("large");
    let name = path.to_str().unwrap();
    for (args, limit) in [
        (["run", name, "Cargo.toml"], 65536),
        (["run", "examples/members.json", name], 1048576),
    ] {
        std::fs::write(&path, vec![b'x'; limit + 1]).unwrap();
        let out = kaji(&args);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert_eq!(
            out.stderr,
            format!("kaji: {name} exceeds {limit} bytes\n").as_bytes()
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}
