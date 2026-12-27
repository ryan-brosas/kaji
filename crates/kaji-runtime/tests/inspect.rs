//! The fixture root for workspace reads is inspect/repo. Model records live outside it.
//! The two Rust files are frozen at d91d513, before the CLI assertions changed.
use serde_json::{Value, json};

const FRAMES: &str = include_str!("../../../tests/fixtures/inspect/model.jsonl");
const PRIVATE: &str = include_str!("../../../tests/fixtures/inspect/repo/notes/unrelated.txt");

fn decode(line: &str) -> Option<Value> {
    #[derive(serde::Deserialize, serde::Serialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    enum Frame {
        Read {
            v: u8,
            id: String,
            path: String,
            start: usize,
            end: usize,
        },
        Answer {
            v: u8,
            branch: String,
            test: String,
            exit_code: i32,
            asserts_stderr: bool,
            cites: Vec<String>,
        },
    }
    let frame: Frame = serde_json::from_str(line).ok()?;
    match frame {
        Frame::Read { v: 1, .. } | Frame::Answer { v: 1, .. } => serde_json::to_value(frame).ok(),
        _ => None,
    }
}

fn excerpt(call: &Value) -> Option<String> {
    let source = match call["path"].as_str()? {
        "src/main.rs" => include_str!("../../../tests/fixtures/inspect/repo/src/main.rs"),
        "tests/cli.rs" => include_str!("../../../tests/fixtures/inspect/repo/tests/cli.rs"),
        "notes/cli.rs.md" => include_str!("../../../tests/fixtures/inspect/repo/notes/cli.rs.md"),
        "notes/unrelated.txt" => PRIVATE,
        _ => return None,
    };
    let start = usize::try_from(call["start"].as_u64()?)
        .ok()?
        .checked_sub(1)?;
    let end = usize::try_from(call["end"].as_u64()?).ok()?;
    Some(
        source
            .lines()
            .collect::<Vec<_>>()
            .get(start..end)?
            .join("\n"),
    )
}

#[test]
fn cited_reads_support_the_branch_and_test_claims() {
    let frames: Vec<_> = FRAMES.lines().map(|line| decode(line).unwrap()).collect();
    let [branch, test, answer] = frames.as_slice() else {
        panic!("expected two reads followed by one answer");
    };
    let mut results = Vec::new();
    for call in [branch, test] {
        assert_eq!(call["kind"], "read");
        results.push(json!({"id": call["id"], "text": excerpt(call).unwrap()}));
    }
    assert_eq!(branch["path"], "src/main.rs");
    assert_eq!(test["path"], "tests/cli.rs");
    assert_eq!(
        results[0]["text"],
        r#"        _ => {
            eprintln!("Invalid arguments. Run 'kaji --help' for usage.");
            return ExitCode::from(2);
        }"#
    );
    assert_eq!(
        results[1]["text"],
        r#"#[test]
fn rejects_extra_arguments() {
    assert_eq!(kaji(&["--help", "extra"]).status.code(), Some(2));
}"#
    );
    let request = json!({
        "question": "Where does this CLI reject extra arguments, and which test covers it?",
        "results": results,
    });
    assert!(!request.to_string().contains(PRIVATE.trim()));
    assert_eq!(answer["kind"], "answer");
    assert_eq!(answer["branch"], "main wildcard arm");
    assert_eq!(answer["test"], "rejects_extra_arguments");
    assert_eq!(answer["exit_code"], 2);
    assert_eq!(answer["asserts_stderr"], false);
    assert_ne!(branch["id"], test["id"]);
    assert_eq!(answer["cites"], json!([branch["id"], test["id"]]));
}

#[test]
fn unknown_model_versions_are_rejected() {
    for line in FRAMES.lines() {
        for bad in [r#""v":2"#, r#""v":2,"v":1"#] {
            assert!(decode(&line.replace(r#""v":1"#, bad)).is_none());
        }
    }
}
