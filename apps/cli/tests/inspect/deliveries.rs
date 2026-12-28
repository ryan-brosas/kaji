use super::{QUESTION, checkout, history, run, run_scripted, unchanged};
use serde_json::{Value, json};
use std::{
    io::{Seek, Write},
    process::{Command, Output},
};

#[cfg(feature = "hub")]
#[path = "hub.rs"]
mod hub;
#[cfg(feature = "terminal")]
#[path = "terminal.rs"]
mod terminal;

struct Recording {
    dir: tempfile::TempDir,
    id: String,
    cursors: [String; 3],
}

impl Recording {
    fn new(mode: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        checkout(&root);
        let state = dir.path().join("state");
        let rows = run_scripted(&root, state.to_str().unwrap(), mode, &["ask", QUESTION], 0);
        let id = rows[0]["session"].as_str().unwrap().to_owned();
        let events = history(&rows);
        let cursors = [0, 1, 2].map(|i| events[i]["cursor"].as_str().unwrap().to_owned());
        Self { dir, id, cursors }
    }

    fn deliveries(&self, flags: &[&str], input: &str) -> Output {
        self.read("deliveries", flags, input)
    }

    fn read(&self, command: &str, flags: &[&str], input: &str) -> Output {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(input.as_bytes()).unwrap();
        file.rewind().unwrap();
        Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(self.dir.path())
            .env_clear()
            .args(["session", command, &self.id, "--state-dir", "state"])
            .args(flags)
            .stdin(file)
            .output()
            .unwrap()
    }
}

#[test]
fn repeats_reference_only_the_first_observation_in_both_modes() {
    for mode in ["direct", "guest"] {
        let session = Recording::new(mode);
        let [a, b, c] = &session.cursors;
        let input = json!([b, b, a, c, c, a]);
        let out = session.deliveries(&["--json"], &input.to_string());
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{mode} {out:?}"
        );
        let actual: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            actual,
            json!({"v":1,"kind":"deliveries","deliveries":6,
                    "distinct":3,"repeated":[1,3,4]}),
            "{mode}"
        );
    }
}

#[test]
fn accepts_empty_and_exact_limits_without_truncation() {
    let session = Recording::new("guest");
    let a = &session.cursors[0];
    let cases = [
        ("[]".to_owned(), 0, 0, vec![]),
        (json!(vec![a; 256]).to_string(), 256, 1, vec![1]),
        (format!("{:<32768}", json!([a]).to_string()), 1, 1, vec![]),
    ];
    for (input, count, distinct, repeated) in cases {
        let out = session.deliveries(&["--json"], &input);
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{count} observations {out:?}"
        );
        let actual: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            actual,
            json!({"v":1,"kind":"deliveries","deliveries":count,
                "distinct":distinct,"repeated":repeated}),
            "{count} observations"
        );
    }
}

#[test]
fn rejects_the_entire_list_on_invalid_input() {
    let session = Recording::new("direct");
    let [a, b, _] = &session.cursors;
    let foreign = Recording::new("guest");
    let other = &foreign.cursors[0];
    assert_ne!(a, other);
    for (case, input) in [
        ("empty input", String::new()),
        ("not an array", "{}".to_owned()),
        ("non-string late", json!([a, b, 42]).to_string()),
        ("malformed late", format!("[{},", json!(a))),
        ("trailing JSON", format!("{} null", json!([a]))),
        ("invalid cursor late", json!([a, b, "invalid"]).to_string()),
        ("foreign cursor late", json!([a, b, other]).to_string()),
        ("257 cursors", json!(vec![a; 257]).to_string()),
        ("32769 bytes", format!("{:<32769}", json!([a]).to_string())),
    ] {
        let out = session.deliveries(&["--json"], &input);
        assert_eq!(out.status.code(), Some(1), "{case} {out:?}");
        assert!(out.stdout.is_empty(), "{case} {out:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains(a),
            "{case} {out:?}"
        );
    }
}

#[test]
fn requires_json_and_refuses_history_options() {
    let session = Recording::new("direct");
    for flags in [
        &["--json", "--after", &session.cursors[0]][..],
        &["--json", "--compact"],
        &[],
    ] {
        let out = session.deliveries(flags, "[]");
        assert_eq!(out.status.code(), Some(2), "{flags:?} {out:?}");
        assert!(out.stdout.is_empty(), "{flags:?} {out:?}");
    }
}

#[test]
fn checking_valid_and_invalid_observations_preserves_the_session() {
    let session = Recording::new("direct");
    let root = session.dir.path();
    let id = session.id.as_str();
    let show = ["session", "show", id, "--state-dir", "state", "--json"];
    let before = run(root, &show);
    for (input, code) in [(json!(session.cursors), 0), (json!([null]), 1)] {
        let out = session.deliveries(&["--json"], &input.to_string());
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert_eq!(run(root, &show), before);
    }
    unchanged(&root.join("repo"));
}
