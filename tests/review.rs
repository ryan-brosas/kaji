#![cfg(all(feature = "inspect", target_os = "linux"))]
use serde_json::Value;
use std::{fs, path::Path, process::Command};

const SOURCE: &str = r#"{ let hit=kaji.grep("target").await?; Ok(kaji.read(hit,1).await?) }"#;

fn run(root: &Path, op: &str, args: &[&str], should_pass: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root.join("repo"))
        .env_clear()
        .args(["review", op])
        .arg(root.join("state"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(result.status.success(), should_pass, "{op} {result:?}");
    if should_pass {
        serde_json::from_slice(&result.stdout).unwrap()
    } else {
        assert!(result.stdout.is_empty());
        Value::Null
    }
}

fn setup(root: &Path) -> Value {
    fs::create_dir(root.join("repo")).unwrap();
    fs::create_dir(root.join("catalog")).unwrap();
    fs::write(root.join("catalog/lint.kaji"), SOURCE).unwrap();
    fs::write(root.join("repo/a"), "target omitted").unwrap();
    fs::write(root.join("repo/b"), "target included").unwrap();
    run(
        root,
        "start",
        &["../catalog", "lint", "--file", "a", "--file", "b"],
        true,
    )
}

#[test]
fn steering_and_replayed_delivery_produce_one_attributed_report() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let ready = setup(root);
    let first = ready["digest"].as_str().unwrap();
    run(root, "steer", &[first, "--file", "other"], false);
    let narrowed = run(root, "steer", &[first, "--file", "b"], true);
    let token = narrowed["digest"].as_str().unwrap();
    run(root, "steer", &[token, "--file", "a", "--file", "b"], false);
    run(root, "run", &[first], false);
    fs::remove_file(root.join("repo/a")).unwrap();
    let done = run(root, "run", &[token], true);
    assert_eq!(done["view"]["revision"], 3);
    assert_eq!(done["view"]["assignment"]["reviewer"], "lint");
    assert_eq!(done["view"]["outcome"]["status"], "reported");
    assert!(done.to_string().contains("target included"));
    assert!(!done.to_string().contains("target omitted"));
    fs::remove_file(root.join("catalog/lint.kaji")).unwrap();
    assert_eq!(done, run(root, "run", &[token], true));
    assert_eq!(done, run(root, "show", &[], true));
    run(root, "cancel", &[done["digest"].as_str().unwrap()], false);
}

#[test]
fn reviewer_replacement_or_input_changes_invalidate_unfinished_assignments() {
    for change in ["input", "catalog", "symlink"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let ready = setup(root);
        let token = ready["digest"].as_str().unwrap();
        let path = root.join("catalog/lint.kaji");
        match change {
            "input" => fs::write(root.join("repo/b"), "changed").unwrap(),
            "catalog" => {
                fs::rename(&path, root.join("catalog/old")).unwrap();
                fs::write(&path, SOURCE).unwrap();
            }
            _ => {
                fs::rename(&path, root.join("catalog/old")).unwrap();
                std::os::unix::fs::symlink("old", path).unwrap();
            }
        }
        run(root, "run", &[token], false);
        assert_eq!(ready, run(root, "show", &[], true));
        let end = run(root, "cancel", &[token], true);
        assert_eq!(end["view"]["outcome"]["status"], "cancelled");
        run(root, "run", &[end["digest"].as_str().unwrap()], false);
    }
}
