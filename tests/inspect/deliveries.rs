use super::{QUESTION, checkout, history, run, run_scripted, unchanged};
use serde_json::{Value, json};
use std::{
    io::{Seek, Write},
    path::Path,
    process::{Command, Output},
};

fn deliveries(root: &Path, args: &[&str], input: &str) -> Output {
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(input.as_bytes()).unwrap();
    file.rewind().unwrap();
    Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root)
        .env_clear()
        .args(args)
        .stdin(file)
        .output()
        .unwrap()
}

#[test]
fn reports_and_validates_deliveries_without_changing_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let state = dir.path().join(mode);
        let state = state.to_str().unwrap();
        let foreign_state = dir.path().join(format!("{mode}-foreign"));
        let session = run_scripted(&root, state, mode, &["ask", QUESTION], 0);
        let foreign = run_scripted(
            &root,
            foreign_state.to_str().unwrap(),
            mode,
            &["ask", QUESTION],
            0,
        );
        let id = session[0]["session"].as_str().unwrap();
        let events = history(&session);
        let a = events[0]["cursor"].as_str().unwrap();
        let b = events[1]["cursor"].as_str().unwrap();
        let c = events[2]["cursor"].as_str().unwrap();
        let other = history(&foreign)[0]["cursor"].as_str().unwrap();
        assert_ne!(a, other);
        let show = ["session", "show", id, "--state-dir", state, "--json"];
        let before = run(&root, &show);
        let base = ["session", "deliveries", id, "--state-dir", state];
        let args = [&base[..], &["--json"]].concat();
        let one = json!([a]).to_string();
        let limit = format!("{one}{}", " ".repeat(32_768 - one.len()));
        let too_many = json!(vec![a; 257]).to_string();
        assert!(too_many.len() <= 32_768);
        let cases = [
            ("[]".to_owned(), 0, 0, vec![]),
            (json!([b, b, a, c, c, a]).to_string(), 6, 3, vec![1, 3, 4]),
            (json!(vec![a; 256]).to_string(), 256, 1, vec![1]),
            (limit.clone(), 1, 1, vec![]),
        ];
        for (input, count, distinct, repeated) in cases {
            let out = deliveries(&root, &args, &input);
            assert!(
                out.status.success() && out.stderr.is_empty(),
                "{mode} {count} observations: {out:?}"
            );
            let actual: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(
                actual,
                json!({"v":1,"kind":"deliveries","deliveries":count,
                "distinct":distinct,"repeated":repeated}),
                "{mode} {count} observations"
            );
        }
        for (case, input) in [
            ("empty input", String::new()),
            ("not an array", "{}".to_owned()),
            ("non-string late", json!([a, b, 42]).to_string()),
            ("malformed late", format!("[{},", json!(a))),
            ("trailing JSON", format!("{} null", json!([a]))),
            (
                "invalid cursor late",
                json!([a, b, "not-a-cursor"]).to_string(),
            ),
            ("foreign cursor late", json!([a, b, other]).to_string()),
            ("257 cursors", too_many),
            ("32769 bytes", format!("{limit} ")),
        ] {
            let out = deliveries(&root, &args, &input);
            assert_eq!(out.status.code(), Some(1), "{mode} {case}: {out:?}");
            assert!(out.stdout.is_empty(), "{mode} {case}: {out:?}");
            assert!(
                !String::from_utf8_lossy(&out.stderr).contains(a),
                "{mode} {case}: {out:?}"
            );
        }
        for extra in [
            &["--json", "--after", a][..],
            &["--json", "--unexpected"][..],
            &[][..],
        ] {
            let out = deliveries(&root, &[&base[..], extra].concat(), "[]");
            assert_eq!(out.status.code(), Some(2), "{mode} {extra:?}: {out:?}");
            assert!(out.stdout.is_empty(), "{mode} {extra:?}: {out:?}");
        }
        assert_eq!(run(&root, &show), before, "{mode}");
        unchanged(&root);
    }
}
