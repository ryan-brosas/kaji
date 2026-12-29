use super::super::rows;
use super::{QUESTION, Recording, checkout, run, run_scripted, unchanged};
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
fn guide_requires_a_terminal_and_rejects_json_before_opening_state() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    for (extra, code, message) in [
        (&[][..], 1, "guide needs an interactive terminal"),
        (&["--json"][..], 2, "Usage:"),
        (&["--guide"][..], 2, "Usage:"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .args(["ask", "--guide", QUESTION, "--state-dir"])
            .arg(&state)
            .args(["--profile", "scripted"])
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
        assert!(output.stdout.is_empty() && !state.exists());
    }
}

#[test]
fn guide_withdraws_the_newest_steer_and_resumes_the_other_in_both_modes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let baseline = dir.path().join(format!("{mode}-baseline"));
        let events = run_scripted(
            &root,
            baseline.to_str().unwrap(),
            mode,
            &["ask", QUESTION],
            0,
        );
        let answer = events.iter().find(|row| row["kind"] == "answer").unwrap()["payload"]["text"]
            .as_str()
            .unwrap();
        let output = Command::new("python3")
            .current_dir(&root)
            .env_clear()
            .env("TERM", "xterm-256color")
            .arg("-c")
            .arg(concat!(
                include_str!("../terminal.py"),
                "\n",
                include_str!("guide.py")
            ))
            .arg(env!("CARGO_BIN_EXE_kaji"))
            .arg(dir.path())
            .arg(mode)
            .arg(QUESTION)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode} guide PTY failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let ids: Value = serde_json::from_slice(&output.stdout).unwrap();
        let id = ids["session"].as_str().unwrap();
        let first = ids["first"].as_str().unwrap();
        let second = ids["second"].as_str().unwrap();
        let state = dir.path().join(format!("{mode}-guide"));
        let state = state.to_str().unwrap();
        let queue = ["session", "queue", id, "--state-dir", state, "--json"];
        assert_eq!(
            rows(&run(&root, &queue))[0]["payload"],
            json!({"steering":[first],"follow_ups":[]})
        );
        let show = ["session", "show", id, "--state-dir", state, "--json"];
        assert_eq!(
            rows(&run(&root, &show)).last().unwrap()["payload"]["status"],
            "held"
        );
        let held_history = rows(&run(
            &root,
            &["session", "history", id, "--state-dir", state, "--json"],
        ));
        let commands = |events: &[Value], kind: &str| {
            events
                .iter()
                .filter(|row| row["kind"] == kind)
                .map(|row| row["payload"]["command"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert!(commands(&held_history, "steered").is_empty());
        assert_eq!(commands(&held_history, "withdrawn"), [second]);
        let resumed = run_scripted(&root, state, mode, &["resume", id, "--case", QUESTION], 0);
        assert_eq!(commands(&resumed, "steered"), [first]);
        let answers: Vec<_> = resumed
            .iter()
            .filter(|row| row["kind"] == "answer")
            .map(|row| row["payload"]["text"].as_str().unwrap())
            .collect();
        assert_eq!(answers, [answer]);
        assert_eq!(
            rows(&run(&root, &queue))[0]["payload"],
            json!({"steering":[],"follow_ups":[]})
        );
        unchanged(&root);
    }
}

#[test]
fn compose_requires_a_terminal_and_one_human_question_before_opening_state() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    for (extra, code, message) in [
        (&[][..], 1, "compose needs an interactive terminal"),
        (&["--compose"], 2, "Usage:"),
        (&["--json"], 2, "Usage:"),
        (&[QUESTION], 2, "Usage:"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .args(["ask", "--profile", "zro", "--compose", "--state-dir"])
            .arg(&state)
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
        assert!(output.stdout.is_empty() && !state.exists());
    }
}

#[test]
fn compose_edits_cancels_and_submits_one_scripted_question() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let baseline = dir.path().join(format!("{mode}-baseline"));
        let events = run_scripted(
            &root,
            baseline.to_str().unwrap(),
            mode,
            &["ask", QUESTION],
            0,
        );
        let answer = events.iter().find(|row| row["kind"] == "answer").unwrap()["payload"]["text"]
            .as_str()
            .unwrap();
        let output = Command::new("python3")
            .current_dir(&root)
            .env_clear()
            .env("TERM", "xterm-256color")
            .arg("-c")
            .arg(concat!(
                include_str!("../terminal.py"),
                "\n",
                include_str!("compose.py")
            ))
            .arg(env!("CARGO_BIN_EXE_kaji"))
            .arg(dir.path())
            .arg(mode)
            .arg(QUESTION)
            .arg(answer)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode} compose PTY failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let submitted = dir.path().join(format!("{mode}-submitted"));
        let mut ids = std::str::from_utf8(&output.stdout).unwrap().lines();
        let id = ids.next().unwrap();
        crate::parity::check(&root, &submitted, id, mode, false);
        let interrupted = dir.path().join(format!("{mode}-interrupted"));
        let id = ids.next().unwrap();
        assert!(ids.next().is_none());
        let loaded = run_scripted(
            &root,
            interrupted.to_str().unwrap(),
            mode,
            &["resume", id],
            0,
        );
        assert!(
            loaded
                .iter()
                .any(|row| row["kind"] == "answer" && row["payload"]["text"] == answer)
        );
        crate::parity::check(&root, &interrupted, id, mode, true);
        unchanged(&root);
    }
}

#[test]
fn inspector_drives_a_controlling_terminal_and_restores_it_on_exit() {
    let session = Recording::new("direct");
    let [a, b, _] = &session.cursors;
    let root = session.dir.path();
    let id = session.id.as_str();
    let show = ["session", "show", id, "--state-dir", "state", "--json"];
    let before = run(root, &show);
    let cursors = root.join("cursors.json");
    fs::write(&cursors, json!([a, a, b, b]).to_string()).unwrap();

    let output = Command::new("python3")
        .current_dir(root)
        .env_clear()
        .env("TERM", "xterm-256color")
        .arg("-c")
        .arg(concat!(
            include_str!("../terminal.py"),
            "\n",
            include_str!("terminal.py")
        ))
        .arg(env!("CARGO_BIN_EXE_kaji"))
        .arg(&session.id)
        .arg(&cursors)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "PTY regression failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(run(root, &show), before);
}

#[test]
fn inspector_reopens_one_redacted_report_in_json_and_plain_text() {
    for mode in ["direct", "guest"] {
        let session = Recording::new(mode);
        let [a, b, c] = &session.cursors;
        let root = session.dir.path();
        let id = session.id.as_str();
        let show = ["session", "show", id, "--state-dir", "state", "--json"];
        let before = run(root, &show);
        let input = json!([c, a, b, a, b]).to_string();

        let out = session.read("inspector", &["--json"], &input);
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{mode} {out:?}"
        );
        let view: Value = serde_json::from_slice(&out.stdout).unwrap();
        let trace = view["report"]["trace"].as_str().unwrap();
        assert_eq!(trace.len(), 64);
        assert!(trace.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(
            view,
            json!({"v":1,"kind":"inspector","report":{
                "trace":trace, "repeated":[2,3], "total":2, "truncated":false
            }})
        );

        let text = session.read("inspector", &[], &input);
        assert!(
            text.status.success() && text.stderr.is_empty(),
            "{mode} {text:?}"
        );
        assert_eq!(
            text.stdout,
            format!("Repeated IDs (2)  [2, 3]\nTrace {trace}\n").as_bytes()
        );
        assert_eq!(run(root, &show), before);
        unchanged(&root.join("repo"));
    }
}

#[test]
fn inspector_rejects_invalid_observations_before_display() {
    let session = Recording::new("direct");
    let a = &session.cursors[0];
    for input in [
        json!([a, a, "invalid"]).to_string(),
        json!(vec![a; 257]).to_string(),
        format!("{:<32769}", json!([a, a]).to_string()),
    ] {
        let out = session.read("inspector", &[], &input);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains(a));
    }
}
