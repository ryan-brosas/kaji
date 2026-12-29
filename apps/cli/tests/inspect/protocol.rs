use super::{MARKER, QUESTION, checkout, history, receipt, rows, run, run_scripted, unchanged};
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

#[test]
fn changes_pages_match_trace_and_replay_after_reconnect() {
    for mode in ["direct", "guest"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let opened = start(root, mode);
        let id = opened[0]["session"].as_str().unwrap();
        let answer = opened.iter().find(|row| row["kind"] == "answer").unwrap();
        let from = answer["cursor"].as_str().unwrap();
        let revision = opened.last().unwrap()["revision"].to_string();
        let state = root.join("state");
        let child = run_scripted(
            &root.join("repo"),
            state.to_str().unwrap(),
            mode,
            &[
                "session",
                "branch",
                id,
                "--from",
                from,
                "--expected",
                &revision,
                QUESTION,
            ],
            0,
        );
        let mut events = history(&opened);
        events.extend(history(&child));
        assert!(events.len() > 32, "{mode} fixture must span pages");
        let show = ["session", "show", id, "--state-dir", "state", "--json"];
        let verify = ["session", "verify", id, "--state-dir", "state", "--json"];
        let before = run(root, &show);
        let verification = run(root, &verify);
        let database = fs::read(state.join("state.sqlite3")).unwrap();
        let hello =
            json!({"id":"h","body":{"op":"hello","major":1,"minor":0,"required":["changes"]}});
        let mut after = "start".to_owned();
        let mut start = 0;
        loop {
            let request = json!({"id":"c","body":{"op":"changes","after":after.as_str()}});
            let input = format!("{hello}\n{request}\n");
            let first = stdio(root, id, &input);
            let retry = stdio(root, id, &input);
            for output in [&first, &retry] {
                assert!(
                    output.status.success() && output.stderr.is_empty(),
                    "{output:?}"
                );
                let wire = std::str::from_utf8(&output.stdout).unwrap();
                for private in [
                    id,
                    opened[0]["payload"]["command"].as_str().unwrap(),
                    child[0]["payload"]["command"].as_str().unwrap(),
                    QUESTION,
                    answer["payload"]["text"].as_str().unwrap(),
                    MARKER.trim(),
                    state.to_str().unwrap(),
                    "src/main.rs",
                    "tests/cli.rs",
                ] {
                    assert!(!wire.contains(private), "{mode}: {wire}");
                }
                for event in &events {
                    assert!(
                        !wire.contains(event["cursor"].as_str().unwrap()),
                        "{mode}: {wire}"
                    );
                }
                let records = replies(output);
                assert_eq!(records.len(), 2);
                let instance = records[0]["ok"]["instance"]
                    .as_str()
                    .expect("changes negotiation");
                assert_eq!(
                    records[0],
                    json!({"id":"h","ok":{"major":1,"minor":0,"features":["changes"],"max_bytes":65536,"instance":instance}})
                );
            }
            let first = replies(&first);
            let retry = replies(&retry);
            assert_eq!(first[1], retry[1], "{mode} {after}");
            let ok = &first[1]["ok"];
            let next = ok["next"].as_str().unwrap();
            assert!(
                next.len() == 64 && next.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            );
            assert_eq!(
                first[1],
                json!({"id":"c","ok":{"trace":ok["trace"].clone(),"next":next}})
            );
            if ok["trace"].is_null() {
                assert_eq!(start, events.len());
                assert_eq!(next, after);
                break;
            }
            assert_ne!(next, after);
            assert!(start < events.len());
            let trace = ok["trace"].as_str().unwrap();
            let view: Value = serde_json::from_str(trace).unwrap();
            let trace_events = view["events"].as_array().unwrap();
            assert!(trace_events.iter().all(|event| {
                event
                    .as_object()
                    .unwrap()
                    .keys()
                    .all(|key| matches!(key.as_str(), "seq" | "commit" | "turn" | "kind" | "links"))
            }));
            let count = trace_events.len();
            assert_eq!(count, (events.len() - start).min(32));
            let end = start + count;
            let through = events[end - 1]["cursor"].as_str().unwrap();
            let mut args = vec![
                "session",
                "trace",
                id,
                "--state-dir",
                "state",
                "--through",
                through,
                "--json",
            ];
            if start > 0 {
                args.extend(["--after", events[start - 1]["cursor"].as_str().unwrap()]);
            }
            assert_eq!(trace, run(root, &args).trim_end_matches('\n'));
            after = next.to_owned();
            start = end;
        }
        let without_changes = stdio(
            root,
            id,
            &format!(
                "{HELLO}\n{}\n",
                json!({"id":"c","body":{"op":"changes","after":"start"}})
            ),
        );
        assert!(without_changes.status.success());
        assert_eq!(
            replies(&without_changes)[1],
            json!({"id":"c","error":"feature_required"})
        );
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
