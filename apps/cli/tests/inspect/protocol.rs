use super::{QUESTION, checkout, receipt, rows, run, run_scripted, unchanged};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Seek, Write},
    path::Path,
    process::{Command, Output},
};

fn stdio(root: &Path, id: &str, input: &str) -> Output {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(input.as_bytes()).unwrap();
    file.rewind().unwrap();
    Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root)
        .env_clear()
        .args(["session", "stdio", id, "--state-dir", "state"])
        .stdin(file)
        .output()
        .unwrap()
}

fn start(root: &Path, mode: &str) -> Vec<Value> {
    let repo = root.join("repo");
    checkout(&repo);
    run_scripted(
        &repo,
        root.join("state").to_str().unwrap(),
        mode,
        &["ask", QUESTION],
        0,
    )
}

fn replies(output: &Output) -> Vec<Value> {
    assert!(output.stdout.ends_with(b"\n") && !output.stdout.contains(&b'\r'));
    std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn stdio_reconnects_to_the_same_read_only_session_in_both_modes() {
    for mode in ["direct", "guest"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let opened = start(root, mode);
        let id = opened[0]["session"].as_str().unwrap();
        let command = opened[0]["payload"]["command"].as_str().unwrap();
        let state = root.join("state");
        let show = ["session", "show", id, "--state-dir", "state", "--json"];
        let verify = ["session", "verify", id, "--state-dir", "state", "--json"];
        let before = run(root, &show);
        let verification = run(root, &verify);
        let summary = rows(&verification).pop().unwrap();
        let accepted = receipt(root, "state", id, command);
        let missing = receipt(root, "state", id, "999");
        assert_eq!(accepted["payload"]["admitted"], true);
        assert_eq!(missing["payload"]["admitted"], false);
        let database = fs::read(state.join("state.sqlite3")).unwrap();

        let hello = json!({"id":"h","body":{"op":"hello","major":1,"minor":0,"features":["receipt","verify"]}});
        let lookup = json!({"id":"q","body":{"op":"receipt","command":command}});
        let absent = json!({"id":"m","body":{"op":"receipt","command":"999"}});
        let check = json!({"id":"v","body":{"op":"verify"}});
        let requests = format!("{hello}\n{lookup}\n{absent}\n{check}\n");
        for _ in 0..2 {
            let output = stdio(root, id, &requests);
            assert!(
                output.status.success() && output.stderr.is_empty(),
                "{mode} {output:?}"
            );
            let replies = replies(&output);
            assert_eq!(replies.len(), 4);
            let instance = replies[0]["ok"]["instance"].as_str().unwrap();
            assert_eq!(instance.len(), 16);
            assert_eq!(
                replies[0],
                json!({"id":"h","ok":{"major":1,"minor":0,"features":["receipt","verify"],"max_bytes":65536,"instance":instance}})
            );
            assert_eq!(
                replies[1],
                json!({"id":"q","ok":{"command":command,"admitted":true,"revision":accepted["revision"].to_string(),"turn":accepted["turn"]}})
            );
            assert_eq!(
                replies[2],
                json!({"id":"m","ok":{"command":"999","admitted":false,"revision":null,"turn":null}})
            );
            assert_eq!(
                replies[3],
                json!({"id":"v","ok":{
                    "revision": summary["revision"].to_string(),
                    "commands": summary["payload"]["commands"].to_string(),
                    "events": summary["payload"]["events"].to_string(),
                    "checkpoints": summary["payload"]["checkpoints"].to_string()
                }})
            );
        }
        assert_eq!(fs::read(state.join("state.sqlite3")).unwrap(), database);
        assert_eq!(run(root, &show), before);
        assert_eq!(run(root, &verify), verification);
        unchanged(&root.join("repo"));
    }
}

const HELLO: &str = r#"{"id":"h","body":{"op":"hello","major":1,"minor":0,"features":["verify"]}}"#;

#[test]
fn invalid_or_foreign_session_fails_before_hello() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let opened = start(root, "direct");
    let unknown = if opened[0]["session"] == "1" {
        "2"
    } else {
        "1"
    };
    for invalid in ["invalid", unknown] {
        let output = stdio(root, invalid, &format!("{HELLO}\n"));
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{output:?}"
        );
    }
}

#[test]
fn framing_error_closes_the_connection_after_the_last_complete_request() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let opened = start(root, "direct");
    let id = opened[0]["session"].as_str().unwrap();
    let check = r#"{"id":"v","body":{"op":"verify"}}"#;
    for tail in [
        check.to_owned(),
        format!("{}\n{check}\n", "x".repeat(65536)),
    ] {
        let output = stdio(root, id, &format!("{HELLO}\r\n{tail}"));
        assert!(!output.status.success(), "{output:?}");
        let records = replies(&output);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["id"], "h");
    }
}
