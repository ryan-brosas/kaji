//! Drive each CLI command in a fresh process on a copy of the A1 Git tree.
#![cfg(all(feature = "inspect", target_os = "linux"))]

#[cfg(feature = "daemon")]
#[path = "inspect/daemon.rs"]
mod daemon;
#[path = "inspect/deliveries.rs"]
mod deliveries;
#[path = "inspect/embedded.rs"]
mod embedded;
#[path = "inspect/parity.rs"]
mod parity;
#[path = "inspect/protocol.rs"]
mod protocol;

use serde_json::Value;
use std::{fs, path::Path, process::Command};

const QUESTION: &str = "Where does this CLI reject extra arguments, and which test covers it?";
const MARKER: &str = include_str!("../../../tests/fixtures/inspect/repo/notes/unrelated.txt");
const FILES: [(&str, &str); 4] = [
    (
        "src/main.rs",
        include_str!("../../../tests/fixtures/inspect/repo/src/main.rs"),
    ),
    (
        "tests/cli.rs",
        include_str!("../../../tests/fixtures/inspect/repo/tests/cli.rs"),
    ),
    (
        "notes/cli.rs.md",
        include_str!("../../../tests/fixtures/inspect/repo/notes/cli.rs.md"),
    ),
    ("notes/unrelated.txt", MARKER),
];

fn checkout(root: &Path) {
    for (path, contents) in FILES {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }
    for args in [["init", "-q"], ["add", "."]] {
        assert!(
            Command::new("git")
                .current_dir(root)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
}

fn unchanged(root: &Path) {
    for (path, contents) in FILES {
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), contents);
    }
    let extra = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "--others"])
        .output()
        .unwrap();
    assert!(extra.status.success());
    assert!(extra.stdout.is_empty(), "{extra:?}");
}

fn run(root: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root)
        .env_clear()
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.contains(MARKER.trim()));
    assert!(!String::from_utf8_lossy(&out.stderr).contains(MARKER.trim()));
    text
}

fn rows(output: &str) -> Vec<Value> {
    output
        .lines()
        .map(|line| {
            let row: Value = serde_json::from_str(line).unwrap();
            assert_eq!(row["v"], 1);
            assert!(row["session"].is_string());
            assert!(row["payload"].is_object());
            row
        })
        .collect()
}

fn receipt(root: &Path, state: &str, session: &str, command: &str) -> Value {
    let args = [
        "session",
        "receipt",
        session,
        "--command",
        command,
        "--state-dir",
        state,
        "--json",
    ];
    let mut records = rows(&run(root, &args));
    assert_eq!(records.len(), 1);
    let row = records.pop().unwrap();
    assert_eq!(row["kind"], "receipt");
    assert_eq!(row["session"], session);
    assert_eq!(row["payload"]["command"], command);
    row
}

fn history(events: &[Value]) -> Vec<&Value> {
    events
        .iter()
        .filter(|row| row["cursor"].is_string() && row["kind"] != "status")
        .collect()
}

fn sources(events: &[Value]) -> Vec<Value> {
    let mut spans: Vec<_> = events
        .iter()
        .filter(|r| r["kind"] == "source")
        .map(|r| r["payload"].clone())
        .collect();
    spans.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    assert_eq!(spans.len(), 2);
    let answers: Vec<_> = events.iter().filter(|r| r["kind"] == "answer").collect();
    assert_eq!(answers.len(), 1);
    let cites = answers[0]["payload"]["cites"].as_array().unwrap();
    assert_eq!(cites.len(), 2);
    for (span, ((name, source), first, last)) in spans
        .iter_mut()
        .zip([(FILES[0], 84, 87), (FILES[1], 28, 30)])
    {
        assert_eq!(span["path"], name);
        assert_eq!(span["first"], first);
        assert_eq!(span["last"], last);
        let offsets: Vec<_> = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(idx, _)| idx + 1))
            .collect();
        assert_eq!(span["start"], offsets[first - 1]);
        assert_eq!(span["end"], offsets[last]);
        assert!(!span["revision"].as_str().unwrap().is_empty());
        assert!(cites.contains(&span["evidence"]));
        // Evidence IDs are local to one history. All other provenance matches.
        span.as_object_mut().unwrap().remove("evidence");
    }
    spans
}

#[test]
fn scripted_sessions_replay_the_same_two_sources_without_resending() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    let mut direct = None;
    for mode in ["direct", "guest"] {
        let state = dir.path().join(mode);
        let state = state.to_str().unwrap();
        let flags = [
            "--profile",
            "scripted",
            "--mode",
            mode,
            "--state-dir",
            state,
            "--json",
        ];
        let ask = rows(&run(&root, &[&["ask", QUESTION][..], &flags].concat()));
        assert_eq!(ask[0]["kind"], "opened");
        let id = ask[0]["session"].as_str().unwrap();
        parity::check(&root, Path::new(state), id, mode, false);
        let command = ask[0]["payload"]["command"]
            .as_str()
            .expect("opened command");
        let accepted = ask.iter().find(|r| r["kind"] == "accepted").unwrap();
        assert_eq!(accepted["payload"]["command"], command);
        assert!(!id.is_empty());
        assert!(ask.iter().all(|r| r["session"] == id));
        let spans = sources(&ask);
        if let Some(previous) = &direct {
            assert_eq!(&spans, previous)
        } else {
            direct = Some(spans)
        }
        let show = ["session", "show", id, "--state-dir", state, "--json"];
        let before = rows(&run(&root, &show));
        assert_eq!(history(&before), history(&ask));
        check_pages(&root, state, id, &before);
        let head = before.last().unwrap();
        assert_eq!(head["kind"], "status");
        assert_eq!(head["payload"]["status"], "finished");
        assert_eq!(head["cursor"], history(&ask).last().unwrap()["cursor"]);
        let terminal = run(&root, &show[..5]);
        for fragment in ["src/main.rs:84-87", "tests/cli.rs:28-30", "finished", id] {
            assert!(terminal.contains(fragment), "{terminal}");
        }
        let answer = ask.iter().find(|r| r["kind"] == "answer").unwrap();
        assert!(terminal.contains(answer["payload"]["text"].as_str().unwrap()));
        // A disconnected client only retained the opening line.
        let missing = "999";
        for (cmd, admitted) in [(command, true), (missing, false)] {
            let row = receipt(dir.path(), state, id, cmd);
            assert_eq!(row["payload"]["admitted"], admitted);
            if admitted {
                for key in ["turn", "revision", "cursor"] {
                    assert_eq!(row[key], accepted[key], "{key}");
                }
            } else {
                assert_eq!(row.get("turn"), Some(&Value::Null));
                assert!(row.get("revision").is_none());
                assert!(row.get("cursor").is_none());
            }
        }
        let resume = [&["resume", id][..], &flags].concat();
        for guard in [&[][..], &["--command", command]] {
            let replay = rows(&run(&root, &[&resume[..], guard].concat()));
            assert_eq!(history(&replay), history(&before));
            assert!(replay.iter().all(|r| r["kind"] != "preview"));
        }
        let rejected = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args(&resume)
            .args(["--command", missing])
            .output()
            .unwrap();
        assert_eq!(rejected.status.code(), Some(1), "{rejected:?}");
        assert_eq!(rows(&run(&root, &show)), before);
        unchanged(&root);
    }
}

fn check_pages(root: &Path, state: &str, id: &str, snapshot: &[Value]) {
    let args = ["session", "history", id, "--state-dir", state, "--json"];
    let page = rows(&run(root, &args));
    let detailed = history(&page);
    assert_eq!(detailed, history(snapshot));
    let end = page.last().unwrap();
    assert_eq!(end["kind"], "page");
    assert_eq!(end["payload"]["more"], false);
    assert_eq!(end["payload"]["next"], snapshot.last().unwrap()["cursor"]);

    let compact = rows(&run(root, &[&args[..], &["--compact"]].concat()));
    assert_eq!(compact.last(), Some(end));
    assert!(compact.len() < page.len());
    let mut next = 0;
    for row in history(&compact) {
        if row["kind"] == "fold" {
            let count = row["payload"]["events"].as_u64().unwrap() as usize;
            let group = &detailed[next..next + count];
            assert_eq!(row["payload"]["first"], group[0]["cursor"]);
            assert_eq!(row["cursor"], group.last().unwrap()["cursor"]);
            assert!(group.iter().all(|event| event["turn"] == row["turn"]
                && matches!(
                    event["kind"].as_str(),
                    Some("reserved" | "prepared" | "guest_settled" | "guest_complete")
                )));
            next += count;
        } else {
            assert_eq!(row, detailed[next]);
            next += 1;
        }
    }
    assert_eq!(next, detailed.len());
    assert_eq!(sources(&compact), sources(snapshot));

    let after = detailed[0]["cursor"].as_str().unwrap();
    let tail = rows(&run(root, &[&args[..], &["--after", after]].concat()));
    assert_eq!(tail, page[1..]);
    for flags in [
        &["--after", "bad"][..],
        &["--profile", "scripted"],
        &["--compact", "--compact"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(root)
            .env_clear()
            .args(args)
            .args(flags)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn diagnostic_backup_verifies_offline_without_becoming_a_live_session() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let root = home.join("repo");
    checkout(&root);
    let state = home.join("state");
    let state = state.to_str().unwrap();
    let copy = home.join("backup");
    let db = copy.join("diagnostic.sqlite3");
    let to = copy.to_str().unwrap();
    let flags = ["--profile", "scripted", "--state-dir", state, "--json"];
    let ask = rows(&run(&root, &[&["ask", QUESTION][..], &flags].concat()));
    let id = ask[0]["session"].as_str().unwrap();
    let first_cursor = history(&ask)[0]["cursor"].as_str().unwrap().to_owned();
    let parent = ask.iter().find(|row| row["kind"] == "answer").unwrap()["cursor"]
        .as_str()
        .unwrap();
    let mut revision = ask.last().unwrap()["revision"].to_string();
    for _ in 0..3 {
        let child = rows(&run(
            &root,
            &[
                &[
                    "session",
                    "branch",
                    id,
                    "--from",
                    parent,
                    "--expected",
                    &revision,
                    QUESTION,
                ][..],
                &flags,
            ]
            .concat(),
        ));
        revision = child.last().unwrap()["revision"].to_string();
    }
    let verify = ["session", "verify", id, "--state-dir", state, "--json"];
    let original = rows(&run(home, &verify));
    let history = ["session", "history", id, "--state-dir", state];
    let mut cursors: Vec<Option<String>> = vec![None];
    loop {
        let mut args = history.to_vec();
        args.push("--json");
        if let Some(after) = cursors.last().unwrap() {
            args.extend(["--after", after.as_str()]);
        }
        let page = rows(&run(home, &args));
        let end = page.last().unwrap();
        assert_eq!(end["kind"], "page");
        assert_eq!(end["payload"]["next"], page[page.len() - 2]["cursor"]);
        let more = end["payload"]["more"].as_bool().unwrap();
        if cursors.len() == 1 {
            assert!(more, "fixture must span multiple pages");
        }
        if !more {
            assert_eq!(end["payload"]["next"], original[0]["cursor"]);
        }
        cursors.push(Some(end["payload"]["next"].as_str().unwrap().to_owned()));
        if !more {
            break;
        }
        assert!(cursors.len() < 16, "history did not reach its last page");
    }
    let final_cursor = cursors.last().unwrap().as_deref().unwrap();
    let empty = rows(&run(
        home,
        &[&history[..], &["--json", "--after", final_cursor]].concat(),
    ));
    assert_eq!(empty.len(), 1);
    assert_eq!(empty[0]["kind"], "page");
    assert_eq!(empty[0]["payload"]["more"], false);
    assert_eq!(empty[0]["payload"]["next"], original[0]["cursor"]);
    cursors.insert(1, Some(first_cursor));
    let formats: &[&[&str]] = &[
        &[],
        &["--compact"],
        &["--json"],
        &["--json", "--compact"],
        &["--json", "--response-digests"],
        &["--json", "--compact", "--response-digests"],
    ];
    let mut expected = Vec::new();
    for after in &cursors {
        for &format in formats {
            let mut args = history.to_vec();
            args.extend_from_slice(format);
            if let Some(after) = after {
                args.extend(["--after", after.as_str()]);
            }
            expected.push((after.clone(), format, run(home, &args)));
        }
    }
    let base = ["session", "backup", id, "--state-dir", state];
    let backup = [&base[..], &["--to", to, "--json"]].concat();
    let report = run(home, &backup);
    let private = [
        QUESTION,
        FILES[0].0,
        FILES[1].0,
        "Invalid arguments",
        "rejects_extra_arguments",
    ];
    assert!(private.iter().all(|text| !report.contains(text)));
    let records = rows(&report);
    assert_eq!(records.len(), 1);
    let record = &records[0];
    assert_eq!(record["kind"], "backup");
    for key in ["session", "cursor", "revision"] {
        assert_eq!(record[key], original[0][key]);
    }
    for key in ["commands", "events", "checkpoints"] {
        assert_eq!(record["payload"][key], original[0]["payload"][key]);
    }
    let digest = record["payload"]["digest"].as_str().unwrap();
    assert!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(record["payload"]["started_unix_sec"].is_u64());

    let denied = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .current_dir(home)
            .args(args)
            .output()
            .unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{args:?} {out:?}"
        );
    };
    let bytes = fs::read(&db).unwrap();
    let compare = [
        "session",
        "compare-backup",
        id,
        "--state-dir",
        state,
        "--backup",
        to,
        "--json",
    ];
    let comparison = rows(&run(home, &compare));
    assert_eq!(comparison.len(), 1);
    assert_eq!(
        comparison[0],
        serde_json::json!({
            "v": 1, "kind": "backup_comparison", "session": id, "turn": null,
            "revision": original[0]["revision"], "cursor": original[0]["cursor"],
            "payload": {
                "backup_revision": record["revision"], "backup_cursor": record["cursor"],
                "digest": digest, "started_unix_sec": record["payload"]["started_unix_sec"],
                "later_revisions": 0, "backup_attempt": null, "live_attempt": null,
            }
        })
    );
    let other_state = home.join("other");
    let other_state = other_state.to_str().unwrap();
    let other_flags = [
        "--profile",
        "scripted",
        "--state-dir",
        other_state,
        "--json",
    ];
    let other = rows(&run(
        &root,
        &[&["ask", QUESTION][..], &other_flags].concat(),
    ));
    let other_id = other[0]["session"].as_str().unwrap();
    assert_ne!(other_id, id);
    let mut invalid = compare;
    invalid[2] = other_id;
    invalid[4] = other_state;
    denied(&invalid);
    invalid[2] = id;
    denied(&invalid);
    invalid = compare;
    invalid[2] = "not-an-id";
    denied(&invalid);
    denied(&compare[..7]);
    denied(&[&compare[..5], &["--json"]].concat());
    denied(&[&compare[..], &["--backup", to]].concat());
    denied(&backup);
    assert!(fs::read(&db).unwrap() == bytes);
    denied(&[&base[..], &["--json"]].concat());
    denied(&[
        "session",
        "backup-history",
        id,
        "--state-dir",
        state,
        "--json",
    ]);
    let resume = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .current_dir(&root)
        .args([
            "resume",
            id,
            "--state-dir",
            to,
            "--profile",
            "scripted",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        !resume.status.success() && resume.stdout.is_empty(),
        "{resume:?}"
    );
    assert_eq!(rows(&run(home, &verify)), original);

    fs::remove_dir_all(root).unwrap();
    fs::rename(state, home.join("moved")).unwrap();
    let verify_backup = |id| ["session", "verify-backup", id, "--state-dir", to, "--json"];
    let check = verify_backup(id);
    assert_eq!(run(home, &check), report);
    denied(&["session", "verify", id, "--state-dir", to, "--json"]);
    denied(&verify_backup(if id == "1" { "2" } else { "1" }));
    denied(&[&check[..], &["--to", state]].concat());
    let backup_history = ["session", "backup-history", id, "--state-dir", to];
    for (after, format, output) in &expected {
        let mut args = backup_history.to_vec();
        args.extend_from_slice(format);
        if let Some(after) = after {
            args.extend(["--after", after.as_str()]);
        }
        assert_eq!(run(home, &args), *output, "{args:?}");
    }
    for invalid in [if id == "1" { "2" } else { "1" }, "not-an-id"] {
        denied(&[
            "session",
            "backup-history",
            invalid,
            "--state-dir",
            to,
            "--json",
        ]);
    }
    for flags in [
        &["--json", "--after", "bad"][..],
        &["--response-digests"],
        &["--json", "--profile", "scripted"],
        &["--json", "--compact", "--compact"],
    ] {
        denied(&[&backup_history[..], flags].concat());
    }
    assert!(!Path::new(state).exists());
    assert_eq!(fs::read(&db).unwrap(), bytes);
    assert_eq!(fs::read_dir(&copy).unwrap().count(), 1);
    fs::write(&db, "corrupted backup").unwrap();
    denied(&check);
    denied(&[&backup_history[..], &["--json"]].concat());
    assert_eq!(fs::read(&db).unwrap(), b"corrupted backup");
    assert_eq!(fs::read_dir(&copy).unwrap().count(), 1);
}

#[test]
fn session_trace_is_deterministic_redacted_and_cursor_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    let state = dir.path().join("state");
    let state = state.to_str().unwrap();
    let flags = ["--profile", "scripted", "--state-dir", state, "--json"];
    let ask = rows(&run(&root, &[&["ask", QUESTION][..], &flags].concat()));
    let id = ask[0]["session"].as_str().unwrap();
    let events = history(&ask);
    let answer = events.last().unwrap()["payload"]["text"].as_str().unwrap();
    let base = ["session", "trace", id, "--state-dir", state];
    let trace = |flags: &[&str]| {
        let args = [&base[..], flags, &["--json"]].concat();
        let output = run(&root, &args);
        if flags.is_empty() {
            assert_eq!(output, run(&root, &args));
        }
        let paths = ["src/main.rs", "tests/cli.rs", "rejects_extra_arguments"];
        for private in [id, state, QUESTION, answer].into_iter().chain(paths) {
            assert!(!output.contains(private), "{output}");
        }
        for event in &events {
            assert!(!output.contains(event["cursor"].as_str().unwrap()));
        }
        let view: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(view["v"], 1);
        assert_eq!(view["kind"], "trace");
        let hash = view["blake3"].as_str().unwrap();
        assert!(hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
        for (i, event) in view["events"].as_array().unwrap().iter().enumerate() {
            assert_eq!(event["seq"], i + 1);
            assert!(event["kind"].is_string());
        }
        view
    };
    let full = trace(&[]);
    let all = full["events"].as_array().unwrap();
    assert_eq!(all.len(), events.len());
    assert_eq!(all[0]["kind"], "accepted");
    let answered = all.last().unwrap();
    assert_eq!(answered["kind"], "answer");
    let sources: Vec<_> = all
        .iter()
        .filter(|row| row["kind"] == "source")
        .map(|row| row["links"][0].clone())
        .collect();
    assert_eq!(sources.len(), 2);
    let mut links = answered["links"].as_array().unwrap().clone();
    links.sort_by_key(Value::as_u64);
    assert_eq!(links, sources);
    for link in sources {
        assert_eq!(
            all[link.as_u64().unwrap() as usize - 1]["kind"],
            "tool_settled"
        );
    }
    let last = trace(&[
        "--after",
        events[events.len() - 2]["cursor"].as_str().unwrap(),
    ]);
    let links = last["events"][0]["links"].as_array().unwrap();
    assert!(!links.is_empty() && links.iter().all(Value::is_null));

    let after = events[0]["cursor"].as_str().unwrap();
    let through = events[1]["cursor"].as_str().unwrap();
    let window = trace(&["--after", after, "--through", through]);
    assert_eq!(window["events"].as_array().unwrap().len(), 1);
    assert_eq!(window["events"][0]["kind"], all[1]["kind"]);
    assert_ne!(window["blake3"], full["blake3"]);

    let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(&root)
        .env_clear()
        .args(base)
        .args(["--after", through, "--through", after, "--json"])
        .output()
        .unwrap();
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
}

fn outstanding(root: &Path, id: &str, state: &str) -> Value {
    let out = run(
        root,
        &["session", "outstanding", id, "--state-dir", state, "--json"],
    );
    let records = rows(&out);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["kind"], "outstanding_attempt");
    assert_eq!(records[0]["session"], id);
    records.into_iter().next().unwrap()
}

fn usage(root: &Path, id: &str, state: &str) -> Value {
    let args = ["session", "usage", id, "--state-dir", state, "--json"];
    let output = run(root, &args);
    let report = rows(&output);
    assert_eq!(report.len(), 1);
    assert_eq!(report[0]["kind"], "usage_summary");
    for private in [
        QUESTION,
        "src/main.rs",
        "tests/cli.rs",
        "invalid_call",
        "target_function",
    ] {
        assert!(!output.contains(private), "{output}");
    }
    report[0]["payload"].clone()
}

#[test]
fn usage_counts_each_branch_once_in_both_modes_without_reopening_the_workspace() {
    for (mode, per_turn) in [("direct", 3), ("guest", 2)] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        checkout(&root);
        let dir = tmp.path().join("state");
        let state = dir.to_str().unwrap();
        let args = [
            "--state-dir",
            state,
            "--profile",
            "scripted",
            "--mode",
            mode,
            "--json",
        ];
        let original = rows(&run(&root, &[&["ask", QUESTION][..], &args].concat()));
        let id = original[0]["session"].as_str().unwrap();
        let parent = original.iter().find(|e| e["kind"] == "answer").unwrap()["cursor"]
            .as_str()
            .unwrap();
        let mut revision = original.last().unwrap()["revision"].to_string();
        for _ in 0..3 {
            let child = rows(&run(
                &root,
                &[
                    &[
                        "session",
                        "branch",
                        id,
                        "--from",
                        parent,
                        "--expected",
                        &revision,
                        QUESTION,
                    ][..],
                    &args,
                ]
                .concat(),
            ));
            revision = child.last().unwrap()["revision"].to_string();
        }
        fs::remove_dir_all(&root).unwrap();
        let view = ["session", "show", id, "--state-dir", state, "--json"];
        let before = run(tmp.path(), &view);
        let verify = ["session", "verify", id, "--state-dir", state, "--json"];
        let output = run(tmp.path(), &verify);
        assert_eq!(output, run(tmp.path(), &verify));
        let result = rows(&output);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0]["kind"], "verified");
        assert_eq!(result[0]["revision"].to_string(), revision);
        assert_eq!(result[0]["cursor"], rows(&before).last().unwrap()["cursor"]);
        assert_eq!(result[0]["payload"]["commands"], 4);
        assert!(result[0]["payload"]["events"].as_u64().unwrap() > 4);
        for private in [
            QUESTION,
            "src/main.rs",
            "tests/cli.rs",
            "target_function",
            "answer",
        ] {
            assert!(!output.contains(private));
        }
        let summary = usage(tmp.path(), id, state);
        let n = 4 * per_turn;
        assert_eq!(
            summary,
            serde_json::json!({
                "cache":{"classified_reports":0,"disputed_reports":0,"cached_tokens":"0","uncached_tokens":"0","unclassified_tokens":(n*80).to_string()},
                "reservations":n,"reports":n,"missing_reports":0,"first_missing":null,
                "input_tokens":(n*80).to_string(),"output_tokens":(n*12).to_string(),
                "outstanding":null,"reconciliation_required":false,
            })
        );
        assert_eq!(usage(tmp.path(), id, state), summary);
        let plain = run(tmp.path(), &["session", "usage", id, "--state-dir", state]);
        assert!(
            plain.contains(&format!("Reported tokens  {} in, {} out", n * 80, n * 12)),
            "{plain}"
        );
        assert_eq!(before, run(tmp.path(), &view));
    }
}

#[tokio::test]
async fn failed_or_interrupted_usage_survives_reopening_and_cli_inspection() {
    use kaji_runtime::session::{
        Change, Command, CommandId, Feed, Response, Session, SessionHandle,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    for (interrupted, decision, status) in [
        (false, "failed", "held"),
        (true, "reconciliation_required", "uncertain"),
    ] {
        let state = dir.path().join(status);
        let open = || {
            Session::recorded(
                root.clone(),
                vec!["src/main.rs".into()],
                vec![Response {
                    text: String::new(),
                    calls: vec![("a".into(), "grep".into(), "{".into())],
                    usage: Some((37, 5)),
                    interrupted,
                }],
                Some(state.clone()),
            )
        };
        let owner = open().await.unwrap();
        let id = owner.id().to_string();
        let handle = owner.handle();
        let mut events = handle.subscribe(None);
        handle
            .submit(
                CommandId(1),
                Command::Ask {
                    text: QUESTION.into(),
                },
            )
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let event = events.next().await.unwrap().unwrap();
                if matches!(
                    event.change,
                    Change::Failed { .. } | Change::ReconciliationRequired
                ) {
                    break;
                }
            }
        })
        .await
        .unwrap();
        let snapshot = handle.snapshot().await.unwrap();
        owner.shutdown().await.unwrap();
        let recovered = open().await.unwrap();
        let verified = Session::verify(state.clone(), recovered.id())
            .await
            .unwrap();
        assert_eq!(verified.cursor, snapshot.cursor);
        assert_eq!(verified.revision, snapshot.revision);
        assert_eq!(recovered.handle().snapshot().await.unwrap(), snapshot);
        recovered.shutdown().await.unwrap();

        let output = run(
            &root,
            &[
                "session",
                "show",
                &id,
                "--state-dir",
                state.to_str().unwrap(),
                "--json",
            ],
        );
        let records = rows(&output);
        let kinds: Vec<_> = records
            .iter()
            .map(|r| r["kind"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            [
                "accepted", "reserved", "prepared", "usage", decision, "status"
            ]
        );
        assert_eq!(
            records[3]["payload"],
            serde_json::json!({"input":37,"output":5})
        );
        assert_eq!(records[3]["revision"], records[4]["revision"]);
        let report = outstanding(&root, &id, state.to_str().unwrap());
        let pending = &report["payload"]["outstanding"];
        if interrupted {
            assert_eq!(
                pending["usage"],
                serde_json::json!({
                    "input_tokens":"37","output_tokens":"5",
                    "cache":{"classified_reports":0,"disputed_reports":0,
                        "cached_tokens":"0","uncached_tokens":"0","unclassified_tokens":"37"}
                })
            );
            assert_eq!(pending["reconciliation_required"], true);
        } else {
            assert_eq!(report["payload"], serde_json::json!({"outstanding":null}));
            assert!(report["turn"].is_null());
        }
        let summary = usage(&root, &id, state.to_str().unwrap());
        assert_eq!(summary["reports"], 1);
        assert_eq!(summary["missing_reports"], 0);
        assert_eq!(summary["input_tokens"], "37");
        assert_eq!(summary["output_tokens"], "5");
        assert_eq!(summary["reconciliation_required"], interrupted);
        assert_eq!(
            summary["outstanding"],
            if interrupted {
                Value::from("1")
            } else {
                Value::Null
            }
        );
        assert_eq!(records[5]["payload"]["status"], status);
        if !interrupted {
            assert_eq!(records[4]["payload"]["code"], "invalid_call");
        }
    }
    unchanged(&root);
}

#[test]
fn uncertain_attempt_survives_a_fresh_process_without_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let state = temp.path().join(mode);
        let state = state.to_str().unwrap();
        let attempt = |cmd, arg: &str, extra: &[&str]| {
            let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
                .current_dir(&root)
                .env_clear()
                .args([
                    cmd,
                    arg,
                    "--profile",
                    "scripted",
                    "--mode",
                    mode,
                    "--state-dir",
                    state,
                    "--json",
                ])
                .args(extra)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(3), "{output:?}");
            let records = rows(&String::from_utf8(output.stdout).unwrap());
            assert_eq!(records.last().unwrap()["payload"]["status"], "uncertain");
            assert_eq!(
                records.iter().filter(|r| r["kind"] == "reserved").count(),
                1
            );
            assert!(!records.iter().any(|r| matches!(
                r["kind"].as_str(),
                Some("answer" | "tool_settled" | "guest_waiting" | "usage")
            )));
            records
        };
        let ask = attempt("ask", "Simulate a lost response.", &[]);
        let id = ask[0]["session"].as_str().unwrap();
        let before = run(
            &root,
            &["session", "show", id, "--state-dir", state, "--json"],
        );
        let report = outstanding(&root, id, state);
        let reserved = ask.iter().find(|r| r["kind"] == "reserved").unwrap();
        let input = ask.iter().find(|r| r["kind"] == "prepared").unwrap();
        let head = ask.last().unwrap();
        assert_eq!(
            report,
            serde_json::json!({
                "v":1,"kind":"outstanding_attempt","session":id,"turn":reserved["turn"],
                "revision":head["revision"],"cursor":head["cursor"],
                "payload":{"outstanding":{"attempt":"1","reserved_at":reserved["revision"],
                    "reserved_cursor":reserved["cursor"],"prepared_bytes":input["payload"]["bytes"],
                    "usage":null,"reconciliation_required":true}}
            })
        );
        let plain = run(&root, &["session", "outstanding", id, "--state-dir", state]);
        assert!(plain.contains("Uncertain") && plain.contains("Do not resend"));
        let summary = usage(&root, id, state);
        assert_eq!(
            summary,
            serde_json::json!({
                "cache":{"classified_reports":0,"disputed_reports":0,"cached_tokens":"0","uncached_tokens":"0","unclassified_tokens":"0"},
                "reservations":1,"reports":0,"missing_reports":1,"first_missing":"1",
                "input_tokens":"0","output_tokens":"0","outstanding":"1","reconciliation_required":true,
            })
        );
        let command = ask[0]["payload"]["command"].as_str().unwrap();
        let resume = attempt("resume", id, &["--command", command]);
        assert_eq!(resume, rows(&before));
        assert_eq!(outstanding(&root, id, state), report);
        assert_eq!(
            run(
                &root,
                &["session", "show", id, "--state-dir", state, "--json"]
            ),
            before
        );
    }
    unchanged(&root);
}

fn run_scripted(root: &Path, state: &str, mode: &str, args: &[&str], code: i32) -> Vec<Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root)
        .env_clear()
        .args(args)
        .args([
            "--profile",
            "scripted",
            "--mode",
            mode,
            "--state-dir",
            state,
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
    rows(&String::from_utf8(out.stdout).unwrap())
}

#[test]
fn replacing_an_uncertain_attempt_requires_the_same_revision_and_a_fresh_budget_slot() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let state = temp.path().join(mode);
        let state = state.to_str().unwrap();
        let question = "Simulate a lost response.";
        let invoke = |args: &[&str], code| run_scripted(&root, state, mode, args, code);
        let first = invoke(&["ask", question], 3);
        let id = first[0]["session"].as_str().unwrap();
        let before = outstanding(&root, id, state);
        let rev = before["revision"].to_string();
        let review = invoke(
            &["session", "review-replacement", id, "--case", question],
            0,
        );
        assert_eq!(review.len(), 1);
        assert_eq!(review[0]["kind"], "replacement_review");
        assert_eq!(review[0]["revision"], before["revision"]);
        assert_eq!(review[0]["cursor"], before["cursor"]);
        assert_eq!(
            review[0]["payload"],
            serde_json::json!({
                "route":"recorded", "attempt":"1", "mode":mode, "remaining_attempts":7,
                "request_bound_microusd":"0", "remaining_microusd":"0",
                "fits_budget":true, "possible_duplicate_charge":false
            })
        );
        invoke(
            &["session", "review-replacement", id, "--case", QUESTION],
            1,
        );
        let replace = |n: &str, rev: &str, code| {
            invoke(
                &[
                    "resume",
                    id,
                    "--case",
                    question,
                    "--replace-uncertain",
                    n,
                    "--expected",
                    rev,
                ],
                code,
            )
        };
        invoke(&["resume", id, "--replace-uncertain", "1"], 2);
        invoke(&["resume", id, "--expected", &rev], 2);
        replace("2", &rev, 1);
        replace("1", "0", 1);
        assert_eq!(outstanding(&root, id, state), before);

        // The same scripted recording loses the replacement reply too.
        let second = replace("1", &rev, 3);
        let event = |kind| second.iter().find(|r| r["kind"] == kind).unwrap();
        assert_eq!(event("replacement_approved")["payload"]["attempt"], "1");
        assert_eq!(event("reserved")["payload"]["attempt"], "2");
        assert_eq!(event("status")["payload"]["status"], "uncertain");
        assert!(!second.iter().any(|r| matches!(
            r["kind"].as_str(),
            Some("tool_settled" | "guest_waiting" | "answer")
        )));
        let after = outstanding(&root, id, state);
        assert_eq!(after["payload"]["outstanding"]["attempt"], "2");
        replace("1", &rev, 1);
        replace("1", &after["revision"].to_string(), 1);
        invoke(&["resume", id], 3);
        assert_eq!(outstanding(&root, id, state), after);
        let totals = usage(&root, id, state);
        assert_eq!(totals["reservations"], 2);
        assert_eq!(totals["missing_reports"], 2);
        assert_eq!(totals["reconciliation_required"], true);
        run(
            &root,
            &["session", "verify", id, "--state-dir", state, "--json"],
        );
    }
    unchanged(&root);
}

#[test]
fn late_usage_follows_the_original_reservation_across_processes_in_both_modes() {
    use serde_json::json;
    let temp = tempfile::tempdir().unwrap();
    let root = &temp.path().join("repo");
    checkout(root);
    for mode in ["direct", "guest"] {
        let state = temp.path().join(mode);
        let state = state.to_str().unwrap();
        let question = "Simulate a lost response.";
        let first = run_scripted(root, state, mode, &["ask", question], 3);
        let id = first[0]["session"].as_str().unwrap();
        let before = &outstanding(root, id, state);
        run_scripted(
            root,
            state,
            mode,
            &[
                "resume",
                id,
                "--case",
                question,
                "--replace-uncertain",
                "1",
                "--expected",
                &before["revision"].to_string(),
            ],
            3,
        );
        let after = &outstanding(root, id, state);
        let report = |view: &Value| {
            let attempt = &view["payload"]["outstanding"];
            json!({
                "turn":view["turn"].as_str().unwrap().parse::<u64>().unwrap(),
                "attempt":attempt["attempt"].as_str().unwrap().parse::<u64>().unwrap(),
                "reserved_cursor":attempt["reserved_cursor"], "report_digest":"a".repeat(64),
                "input":19, "output":11, "cache":{"hits":7}
            })
        };
        let submit = |request: &str, case: &str, input: &str, code| {
            let path = root.parent().unwrap().join("reviewed.json");
            fs::write(&path, input).unwrap();
            let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
                .current_dir(root)
                .env_clear()
                .args([
                    "session",
                    "record-usage",
                    id,
                    "--request",
                    request,
                    "--profile",
                    "scripted",
                    "--case",
                    case,
                    "--mode",
                    mode,
                    "--state-dir",
                    state,
                    "--json",
                ])
                .stdin(fs::File::open(path).unwrap())
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(code), "{out:?}");
            assert!(!String::from_utf8_lossy(&out.stderr).contains(MARKER.trim()));
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(!text.contains(&"a".repeat(64)));
            if code != 0 {
                assert!(text.is_empty());
            }
            rows(&text)
        };
        let mut first = report(before);
        let body = first.to_string();
        let mut second = report(after);
        submit("101", QUESTION, &body, 1);
        submit("101", question, &format!("{body:4097}"), 1);
        submit(
            "101",
            question,
            &body.replacen('{', r#"{"input":20,"#, 1),
            1,
        );
        first["cache"]["unknown"] = json!(MARKER);
        submit("101", question, &first.to_string(), 1);
        assert_eq!(outstanding(root, id, state), *after);

        let accepted = submit("101", question, &body, 0);
        assert_eq!(accepted, [receipt(root, state, id, "101")]);
        assert_eq!(outstanding(root, id, state)["payload"], after["payload"]);
        let totals = usage(root, id, state);
        assert_eq!(totals["reviewed_reports"], 1);
        assert_eq!(totals["first_missing"], "2");
        assert_eq!(totals["outstanding"], "2");
        assert_eq!(totals["input_tokens"], "19");
        assert_eq!(totals["output_tokens"], "11");
        // No duplicate attempt, reused report or changed request ID payload.
        submit("102", question, &body, 1);
        submit("102", question, &second.to_string(), 1);
        second["report_digest"] = json!("b".repeat(64));
        second["input"] = json!(0);
        second["output"] = json!(0);
        submit("101", question, &second.to_string(), 1);
        assert_eq!(usage(root, id, state), totals);
        submit("102", question, &second.to_string(), 0);
        let final_view = outstanding(root, id, state);
        assert_eq!(
            final_view["payload"]["outstanding"]["usage"]["reviewed"],
            true
        );
        let totals = usage(root, id, state);
        assert_eq!(totals["reports"], 2);
        assert_eq!(totals["missing_reports"], 0);
        assert_eq!(totals["first_missing"], Value::Null);
        assert_eq!(totals["cache"]["disputed_reports"], 1);
        assert_eq!(totals["reconciliation_required"], true);
        assert_eq!(accepted, submit("101", question, &body, 0));
        assert_eq!(outstanding(root, id, state), final_view);

        for cut in [false, true] {
            let mut args = vec!["session", "trace", id, "--state-dir", state, "--json"];
            if cut {
                args.extend(["--after", after["cursor"].as_str().unwrap()]);
            }
            let text = run(root, &args);
            assert!(!text.contains(&"a".repeat(64)));
            let trace: Value = serde_json::from_str(&text).unwrap();
            let events = trace["events"].as_array().unwrap();
            let links: Vec<_> = events
                .iter()
                .filter(|e| e["kind"] == "late_usage")
                .map(|e| e["links"][0].clone())
                .collect();
            let reserved: Vec<_> = events
                .iter()
                .filter(|e| e["kind"] == "reserved")
                .map(|e| e["seq"].clone())
                .collect();
            assert_eq!(links.len(), 2);
            assert_eq!(links, if cut { vec![Value::Null; 2] } else { reserved });
        }
        run(
            root,
            &["session", "verify", id, "--state-dir", state, "--json"],
        );
    }
    unchanged(root);
}

#[test]
fn approved_shape_without_a_key_holds_and_never_falls_back() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    for (name, other) in [("deepseek", "zro"), ("zro", "deepseek")] {
        let state = temp.path().join(name);
        let profile = |provider: &str| {
            let revision = if provider == "zro" {
                "deepseek-v4.1-flash-1214"
            } else {
                "deepseek-fixture-20260228"
            };
            serde_json::json!({"revision":revision,"account":"test","max_cost_microusd":32000,"request_bound_microusd":4000,"guest":false,"approved_non_thinking_tools":true}).to_string()
        };
        let setting = |provider: &str| format!("KAJI_{}_PROFILE", provider.to_uppercase());
        let result = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .env(setting(name), profile(name))
            .args(["ask", QUESTION, "--json", "--profile", name, "--state-dir"])
            .arg(&state)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(text.contains("missing_credential"), "{text}");
        let events = rows(&text);
        assert_eq!(events.last().unwrap()["payload"]["status"], "held");
        assert!(!events.iter().any(|e| e["kind"] == "answer"));
        let id = events[0]["session"].as_str().unwrap();
        if name == "zro" {
            // Even an allowed proxy changes the binding. Reopening must
            // fail before a new attempt can be reserved.
            let rerouted = Command::new(env!("CARGO_BIN_EXE_kaji"))
                .current_dir(&root)
                .env_clear()
                .env(setting(name), profile(name))
                .env("KAJI_ZRO_HTTPS_PROXY", "http://127.0.0.1:3128")
                .args(["resume", id, "--profile", name, "--state-dir"])
                .arg(&state)
                .output()
                .unwrap();
            assert_eq!(rerouted.status.code(), Some(1));
            assert!(rerouted.stdout.is_empty());
            assert!(String::from_utf8_lossy(&rerouted.stderr).contains("access denied"));
        }
        let mismatch = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .env(setting(other), profile(other))
            .args(["resume", id, "--profile", other, "--state-dir"])
            .arg(&state)
            .output()
            .unwrap();
        assert_eq!(mismatch.status.code(), Some(1), "{mismatch:?}");
        assert!(mismatch.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&mismatch.stderr).contains("access denied"),
            "{mismatch:?}"
        );
        let show = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(temp.path())
            .env_clear()
            .env("KAJI_DEEPSEEK_API_KEY", "SYNTHETIC_PRIVATE_SENTINEL")
            .env("KAJI_ZRO_API_KEY", "SYNTHETIC_PRIVATE_SENTINEL")
            .args(["session", "show", id, "--json", "--state-dir"])
            .arg(state)
            .output()
            .unwrap();
        assert!(show.status.success());
        assert!(!String::from_utf8_lossy(&show.stderr).contains("SYNTHETIC_PRIVATE_SENTINEL"));
        let view = String::from_utf8(show.stdout).unwrap();
        assert!(!view.contains("SYNTHETIC_PRIVATE_SENTINEL"));
        assert_eq!(history(&events), history(&rows(&view)));
    }
    unchanged(&root);
}

#[test]
fn zro_rejects_missing_malformed_and_wrong_mode_profiles_before_open() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    let state = temp.path().join("state");
    let profile = serde_json::json!({"revision":"deepseek-v4.1-flash-1214","account":"test","max_cost_microusd":32000,"request_bound_microusd":4000,"guest":true,"approved_non_thinking_tools":true});
    for (config, reason) in [
        (None, "missing KAJI_ZRO_PROFILE"),
        (
            Some("SYNTHETIC_PRIVATE_SENTINEL".into()),
            "invalid KAJI_ZRO_PROFILE",
        ),
        (Some(profile.to_string()), "mode differs"),
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kaji"));
        cmd.current_dir(&root)
            .env_clear()
            .env("KAJI_DEEPSEEK_PROFILE", profile.to_string())
            .args(["ask", QUESTION, "--profile", "zro", "--state-dir"])
            .arg(&state);
        if let Some(config) = config {
            cmd.env("KAJI_ZRO_PROFILE", config);
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains(reason), "{err}");
        assert!(!err.contains("SYNTHETIC_PRIVATE_SENTINEL"));
        assert!(!state.exists());
    }
    unchanged(&root);
}

#[test]
fn altered_excerpts_cannot_trigger_the_recorded_answer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    fs::write(
        root.join("tests/cli.rs"),
        FILES[1].1.replace("Some(2)", "Some(9)"),
    )
    .unwrap();
    for mode in ["direct", "guest"] {
        let result = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args([
                "ask",
                QUESTION,
                "--json",
                "--mode",
                mode,
                "--profile",
                "scripted",
                "--state-dir",
            ])
            .arg(temp.path().join(mode))
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(text.contains("fixture_mismatch"), "{text}");
        assert!(
            !rows(&text)
                .iter()
                .any(|r| matches!(r["kind"].as_str(), Some("answer" | "preview")))
        );
    }
}

#[test]
fn the_cli_never_turns_a_filename_into_a_subtree_grant() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    fs::create_dir_all(root.join("src/main.rs")).unwrap();
    let state = temp.path().join("state");
    let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(&root)
        .env_clear()
        .args(["ask", QUESTION, "--profile", "scripted", "--state-dir"])
        .arg(&state)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(!state.exists());
}

#[test]
fn paired_recordings_preserve_evidence_and_charges() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    for (case, lines) in [
        (
            "Does rejects_extra_arguments check stderr or only the exit code?",
            &[(28, 30)][..],
        ),
        (
            "Which test checks invalid input?",
            &[(28, 30), (40, 44)][..],
        ),
    ] {
        for mode in ["direct", "guest"] {
            let state = temp.path().join(format!("{mode}-{}", lines.len()));
            let text = run(
                &root,
                &[
                    "ask",
                    case,
                    "--mode",
                    mode,
                    "--profile",
                    "scripted",
                    "--state-dir",
                    state.to_str().unwrap(),
                    "--json",
                ],
            );
            let events = rows(&text);
            let count = |kind: &str| events.iter().filter(|r| r["kind"] == kind).count();
            assert_eq!(count("answer"), 1);
            assert_eq!(count("reserved"), if mode == "guest" { 2 } else { 3 });
            assert_eq!(
                count(if mode == "guest" {
                    "guest_settled"
                } else {
                    "tool_settled"
                }),
                lines.len() * 2
            );
            let answer = events.iter().find(|r| r["kind"] == "answer").unwrap();
            let cites = answer["payload"]["cites"].as_array().unwrap();
            assert_eq!(cites.len(), lines.len());
            assert_eq!(count("source"), lines.len());
            for &(first, last) in lines {
                assert!(events.iter().any(|e| {
                    let p = &e["payload"];
                    e["kind"] == "source"
                        && p["path"] == "tests/cli.rs"
                        && p["first"] == first
                        && p["last"] == last
                        && cites.contains(&p["evidence"])
                }));
            }
        }
    }
    unchanged(&root);
}

#[test]
fn signal_after_grep_preserves_one_turn_across_processes() {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
        sync::mpsc,
        time::Duration,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let state = temp.path().join(mode);
        let state = state.to_str().unwrap();
        let opts = [
            "--mode",
            mode,
            "--profile",
            "scripted",
            "--state-dir",
            state,
            "--json",
        ];
        let mut child = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args(["ask", QUESTION, "--pause-after-tool"])
            .args(opts)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut id = None;
            for line in BufReader::new(stdout).lines() {
                let row: Value = serde_json::from_str(&line.unwrap()).unwrap();
                match row["kind"].as_str() {
                    Some("opened") => id = Some(row["session"].as_str().unwrap().to_owned()),
                    Some("guest_settled" | "tool_settled") => tx.send(id.take().unwrap()).unwrap(),
                    _ => {}
                }
            }
        });
        let Ok(id) = rx.recv_timeout(Duration::from_secs(15)) else {
            let _ = child.kill();
            let _ = child.wait();
            panic!("no first settlement");
        };
        let competing = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args(["resume", &id])
            .args(opts)
            .output()
            .unwrap();
        let sent = Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap();
        if !sent.success() {
            let _ = child.kill();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while child.try_wait().unwrap().is_none() {
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(child.wait().unwrap().code(), Some(130));
        reader.join().unwrap();
        assert!(!competing.status.success());
        assert!(String::from_utf8_lossy(&competing.stderr).contains("busy"));
        let show = ["session", "show", &id, "--state-dir", state, "--json"];
        let held = rows(&run(&root, &show));
        assert_eq!(held.last().unwrap()["payload"]["status"], "held");
        let changed = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args(["resume", &id, "--file", "tests/cli.rs"])
            .args(opts)
            .output()
            .unwrap();
        assert!(!changed.status.success());
        assert_eq!(held, rows(&run(&root, &show)));
        let mut resume = vec![
            "resume",
            &id,
            "--file",
            "src/main.rs",
            "--file",
            "tests/cli.rs",
        ];
        resume.extend(opts);
        let resumed = rows(&run(&root, &resume));
        sources(&resumed);
        let finished = rows(&run(&root, &show));
        assert_eq!(
            finished.iter().filter(|r| r["kind"] == "reserved").count(),
            if mode == "guest" { 2 } else { 3 }
        );
        assert_eq!(finished, rows(&run(&root, &resume)));
        parity::check(&root, Path::new(state), &id, mode, true);
        unchanged(&root);
    }
}

#[test]
fn explicit_files_replace_default_grants_before_opening_a_session() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    checkout(&root);
    let state = temp.path().join("state");
    for files in [
        &["--file", "src"][..],
        &["--file", "src/main.rs", "--file", "src/main.rs"],
        &["--file", "../outside"],
        &["--file", "/tmp"],
        &["--file"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args(["ask", QUESTION, "--profile", "scripted", "--state-dir"])
            .arg(&state)
            .args(files)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(!state.exists());
    }
    // If the CLI still appended either default grant, this directory
    // would prevent opening a session even for the single-file question.
    fs::remove_file(root.join("src/main.rs")).unwrap();
    fs::create_dir(root.join("src/main.rs")).unwrap();
    for mode in ["direct", "guest"] {
        let events = rows(&run(
            &root,
            &[
                "ask",
                "Does rejects_extra_arguments check stderr or only the exit code?",
                "--file",
                "tests/cli.rs",
                "--mode",
                mode,
                "--profile",
                "scripted",
                "--state-dir",
                temp.path().join(mode).to_str().unwrap(),
                "--json",
            ],
        ));
        assert!(events.iter().any(|r| r["kind"] == "answer"));
        assert!(
            events
                .iter()
                .filter(|r| r["kind"] == "source")
                .all(|r| r["payload"]["path"] == "tests/cli.rs")
        );
    }
}

#[test]
fn zro_guest_accepts_non_rust_and_larger_grant_sets_before_credential_access() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    fs::create_dir(&root).unwrap();
    for names in [
        vec!["file.txt".to_owned()],
        (0..9).map(|i| format!("{i}.rs")).collect(),
    ] {
        let state = dir.path().join(format!("state-{}", names.len()));
        let profile = serde_json::json!({"revision":"deepseek-v4.1-flash-1214","account":"test",
            "max_cost_microusd":32000,"request_bound_microusd":4000,"guest":true,
            "approved_non_thinking_tools":true});
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kaji"));
        cmd.env_clear()
            .env("KAJI_ZRO_PROFILE", profile.to_string())
            .current_dir(&root)
            .args([
                "ask",
                QUESTION,
                "--json",
                "--mode",
                "guest",
                "--profile",
                "zro",
                "--state-dir",
            ])
            .arg(&state);
        for name in names {
            fs::write(root.join(&name), "content").unwrap();
            cmd.args(["--file", &name]);
        }
        let out = cmd.output().unwrap();
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("missing_credential"),
            "{out:?}"
        );
        assert!(state.is_dir());
    }
}

#[test]
fn recall_follows_only_the_original_query_and_source_revision() {
    let needle = "Invalid arguments";
    for mode in ["direct", "guest"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        checkout(&root);
        let state = dir.path().join("state");
        let state = state.to_str().unwrap();
        let profile = [
            "--state-dir",
            state,
            "--profile",
            "scripted",
            "--mode",
            mode,
        ];
        let args = [&["ask", QUESTION, "--json"][..], &profile].concat();
        let ask = rows(&run(&root, &args));
        let id = ask[0]["session"].as_str().unwrap();
        let show = ["session", "show", id, "--state-dir", state, "--json"];
        let before = run(&root, &show);
        let base = [&["session", "recall", id][..], &profile].concat();
        let query = ["--json", "--query", needle];
        let recall = |extra: &[&str]| {
            let args = [&base[..], &query, extra].concat();
            let mut report: Value = serde_json::from_str(&run(&root, &args)).unwrap();
            assert_eq!(report["v"], 1);
            assert_eq!(report["kind"], "recall");
            let payload = report["payload"].take();
            assert_eq!(payload["hits"].as_array().unwrap().len(), 1);
            payload
        };
        let span = sources(&ask).remove(0);
        let (path, source) = FILES[0];
        let start = span["start"].as_u64().unwrap() as usize;
        let end = span["end"].as_u64().unwrap() as usize;
        let search = recall(&[]);
        assert!(search.get("next_offset").is_none());
        let hit = &search["hits"][0];
        assert_eq!(hit["path"], path);
        assert_eq!(hit["revision"], span["revision"]);
        let first = hit["start"].as_u64().unwrap() as usize;
        let last = hit["end"].as_u64().unwrap() as usize;
        assert!(start <= first && last <= end && source[first..last].contains(needle));
        assert!(hit["text"].as_str().unwrap().contains(needle));
        let link = hit["link"].as_str().unwrap();
        assert!(link.len() == 64 && link.bytes().all(|b| b.is_ascii_hexdigit()));
        let follow = ["--follow", link];
        let whole = recall(&follow);
        assert!(whole.get("next_offset").is_none());
        assert_eq!(whole["hits"][0]["text"], &source[start..end]);

        let answer = ask.iter().find(|e| e["kind"] == "answer").unwrap();
        let at = ["--at", answer["cursor"].as_str().unwrap()];
        let original = recall(&at);
        let old = original["hits"][0]["link"].as_str().unwrap();
        assert_ne!(old, link);
        let exact = recall(&[&at[..], &["--follow", old, "--offset", "0"]].concat());
        assert_eq!(exact.get("next_offset"), Some(&Value::Null));
        assert_eq!(exact["hits"][0]["truncated"], false);
        assert_eq!(exact["hits"][0]["text"], &source[start..end]);

        // The continuation is relative to this read, but the spans index the file.
        let split = source[start..end].find('\n').unwrap() + 1;
        let slice = ["--follow", link, "--offset", "0"];
        let prefix = recall(&[&slice[..], &["--max-bytes", &split.to_string()]].concat());
        assert_eq!(prefix["next_offset"], split);
        let next = prefix["next_offset"].to_string();
        let suffix = recall(&["--follow", link, "--offset", &next]);
        assert_eq!(suffix.get("next_offset"), Some(&Value::Null));
        assert_eq!(
            suffix["hits"][0]["first"],
            hit["first"].as_u64().unwrap() + 1
        );
        let mut joined = String::new();
        for (page, from, to) in [
            (&prefix, start, start + split),
            (&suffix, start + split, end),
        ] {
            let part = &page["hits"][0];
            assert_eq!(part["evidence"], hit["evidence"]);
            assert_eq!(part["start"], from);
            assert_eq!(part["end"], to);
            joined.push_str(part["text"].as_str().unwrap());
        }
        assert_eq!(joined, &source[start..end]);

        let denied = |flags: &[&str]| {
            let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
                .current_dir(&root)
                .env_clear()
                .args(&base)
                .args(flags)
                .output()
                .unwrap();
            assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        };
        denied(&["--json", "--query", "arguments", "--follow", link]);
        denied(&[&query[..], &at, &slice].concat());
        denied(&[&query[..], &["--follow", old]].concat());
        denied(&[&query[..], &["--at", "foreign"]].concat());
        denied(&[&query[..], &at, &at].concat());
        denied(&[&["--json", "--query", "arguments"][..], &slice].concat());
        denied(&["--query", needle]);
        denied(&[&query[..], &follow, &["--max-bytes", "1"]].concat());
        denied(&[&query[..], &["--offset", "0"]].concat());
        for offset in ["bad", &(end - start).to_string(), &end.to_string()] {
            denied(&[&query[..], &follow, &["--offset", offset]].concat());
        }
        for extra in [
            ["--offset", "1"],
            ["--max-bytes", "0"],
            ["--max-bytes", "8193"],
        ] {
            denied(&[&query[..], &slice, &extra].concat());
        }
        fs::write(root.join(path), format!("{source}// changed\n")).unwrap();
        denied(&query);
        denied(&[&query[..], &follow].concat());
        denied(&[&query[..], &slice].concat());
        denied(&[&query[..], &at].concat());
        assert_eq!(run(&root, &show), before);
    }
}

#[test]
fn recall_terms_matches_one_read_and_binds_links_to_the_search_mode() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let state = dir.path().join(mode);
        let state = state.to_str().unwrap();
        let profile = [
            "--state-dir",
            state,
            "--profile",
            "scripted",
            "--mode",
            mode,
        ];
        let question = "Which test checks invalid input?";
        let ask = rows(&run(
            &root,
            &[&["ask", question, "--json"][..], &profile].concat(),
        ));
        let id = ask[0]["session"].as_str().unwrap();
        let base = [&["session", "recall", id, "--case", question][..], &profile].concat();
        let recall = |query: &str, flags: &[&str]| {
            let args = [&base[..], &["--json", "--query", query], flags].concat();
            let mut row: Value = serde_json::from_str(&run(&root, &args)).unwrap();
            assert_eq!(row["v"], 1);
            assert_eq!(row["kind"], "recall");
            let payload = row["payload"].take();
            assert_eq!(payload["scanned"], 2);
            payload
        };

        assert!(
            recall("invalid program", &[])["hits"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        for query in ["invalid extra", "invalid input", "program inval"] {
            assert!(
                recall(query, &["--terms"])["hits"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
        }
        let extra = recall("extra", &["--terms"]);
        assert_eq!(extra["hits"].as_array().unwrap().len(), 1);
        assert_eq!(extra["hits"][0]["first"], 28);

        let exact = "rejects_invalid_program";
        let literal = recall(exact, &[]);
        let terms = recall(exact, &["--terms"]);
        let reordered = recall("program INVALID", &["--terms"]);
        let span = &ask
            .iter()
            .find(|event| event["kind"] == "source" && event["payload"]["first"] == 40)
            .unwrap()["payload"];
        let (path, source) = FILES[1];
        let offsets: Vec<_> = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(index, _)| index + 1))
            .collect();
        assert_eq!(span["path"], path);
        assert_eq!(span["first"], 40);
        assert_eq!(span["last"], 44);
        assert_eq!(span["start"], offsets[39]);
        assert_eq!(span["end"], offsets[44]);
        assert!(!span["evidence"].as_str().unwrap().is_empty());
        assert!(!span["revision"].as_str().unwrap().is_empty());
        let answer = ask.iter().find(|event| event["kind"] == "answer").unwrap();
        assert!(
            answer["payload"]["cites"]
                .as_array()
                .unwrap()
                .contains(&span["evidence"])
        );
        let start = offsets[39];
        let end = offsets[44];
        for result in [&literal, &terms, &reordered] {
            let hits = result["hits"].as_array().unwrap();
            assert_eq!(hits.len(), 1);
            let hit = &hits[0];
            for key in ["path", "revision", "first", "start", "end", "evidence"] {
                assert_eq!(hit[key], span[key], "{mode}: {key}");
            }
            assert_eq!(hit["text"], &source[start..end]);
        }

        let literal_link = literal["hits"][0]["link"].as_str().unwrap();
        let terms_link = terms["hits"][0]["link"].as_str().unwrap();
        assert_ne!(literal_link, terms_link);
        for (flags, link) in [(&[][..], literal_link), (&["--terms"][..], terms_link)] {
            let follow = [flags, &["--follow", link]].concat();
            let found = recall(exact, &follow);
            assert_eq!(found["hits"][0]["evidence"], span["evidence"]);
            assert_eq!(found["hits"][0]["text"], &source[start..end]);
        }
        for (flags, link) in [(&[][..], terms_link), (&["--terms"][..], literal_link)] {
            let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
                .current_dir(&root)
                .env_clear()
                .args(&base)
                .args(["--json", "--query", exact, "--follow", link])
                .args(flags)
                .output()
                .unwrap();
            assert!(
                !out.status.success() && out.stdout.is_empty(),
                "{mode}: {out:?}"
            );
        }
    }
    unchanged(&root);
}

#[test]
fn request_preview_renders_both_provider_formats_without_changing_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let state = dir.path().join(mode);
        let state = state.to_str().unwrap();
        let profile = [
            "--profile",
            "scripted",
            "--mode",
            mode,
            "--state-dir",
            state,
        ];
        let ask = rows(&run(
            &root,
            &[&["ask", QUESTION][..], &profile, &["--json"]].concat(),
        ));
        let id = ask[0]["session"].as_str().unwrap();
        let show = ["session", "show", id, "--state-dir", state, "--json"];
        let history = ["session", "history", id, "--state-dir", state, "--json"];
        let before = run(&root, &show);
        let events = run(&root, &history);
        let base = [&["session", "context", id][..], &profile].concat();
        for format in ["responses", "messages"] {
            let flags = ["--for", format, "--max-bytes", "65536", "--json"];
            let preview = rows(&run(&root, &[&base[..], &flags].concat()));
            assert_eq!(preview.len(), 1);
            let row = &preview[0];
            assert_eq!(row["kind"], "request_preview");
            assert_eq!(row["session"], id);
            let payload = &row["payload"];
            assert_eq!(payload.as_object().unwrap().len(), 3);
            assert_eq!(payload["format"], format);
            let input = &payload["input"];
            assert_eq!(payload["bytes"], serde_json::to_vec(input).unwrap().len());
            assert_eq!(input.as_object().unwrap().len(), 3);
            assert_eq!(
                input["tools"].as_array().unwrap().len(),
                if mode == "direct" { 3 } else { 1 }
            );

            let (call, result, call_id, result_id, output) = if format == "responses" {
                assert!(
                    input["instructions"]
                        .as_str()
                        .unwrap()
                        .contains("cited evidence")
                );
                let items = input["input"].as_array().unwrap();
                assert_eq!(items[0]["role"], "user");
                assert!(items[0]["content"].to_string().contains(QUESTION));
                assert_eq!(items.len(), if mode == "direct" { 9 } else { 3 });
                let call = &items[1];
                assert_eq!(call["type"], "function_call");
                let result = items
                    .iter()
                    .find(|item| item["type"] == "function_call_output")
                    .unwrap();
                (call, result, "call_id", "call_id", "output")
            } else {
                assert!(input["system"].as_str().unwrap().contains("cited evidence"));
                let messages = input["messages"].as_array().unwrap();
                assert_eq!(messages[0]["role"], "user");
                assert!(messages[0]["content"].to_string().contains(QUESTION));
                assert_eq!(messages.len(), if mode == "direct" { 5 } else { 3 });
                assert_eq!(messages[1]["role"], "assistant");
                assert_eq!(messages[2]["role"], "user");
                let call = &messages[1]["content"][0];
                let result = &messages[2]["content"][0];
                assert_eq!(call["type"], "tool_use");
                assert_eq!(result["type"], "tool_result");
                (call, result, "id", "tool_use_id", "content")
            };
            let id = call[call_id].as_str().unwrap();
            assert!(!id.is_empty());
            assert_eq!(
                call["name"],
                if mode == "direct" {
                    "grep"
                } else {
                    "fabric_exec"
                }
            );
            assert_eq!(result[result_id], id);
            assert!(result[output].is_string());
        }

        let denied = |flags: &[&str]| {
            let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
                .current_dir(&root)
                .env_clear()
                .args(&base)
                .args(flags)
                .output()
                .unwrap();
            assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
            let error = String::from_utf8_lossy(&out.stderr);
            assert!(
                !error.contains(QUESTION)
                    && !error.contains(MARKER.trim())
                    && !error.contains("fn rejects_extra_arguments"),
                "{error}"
            );
        };
        for flags in [
            &["--for"][..],
            &["--for", "invalid", "--json"],
            &["--for", "responses", "--for", "messages", "--json"],
            &["--for", "responses"],
            &["--for", "messages", "--json", "--expand"],
            &["--for", "responses", "--json", "--exchange", "1"],
            &["--for", "messages", "--json", "--max-bytes", "1"],
            &["--for", "responses", "--json", "--max-bytes", "0"],
            &["--for", "responses", "--json", "--max-bytes", "bad"],
        ] {
            denied(flags);
        }
        fs::write(root.join(FILES[0].0), "different").unwrap();
        for format in ["responses", "messages"] {
            denied(&["--for", format, "--max-bytes", "65536", "--json"]);
        }
        fs::write(root.join(FILES[0].0), FILES[0].1).unwrap();
        assert_eq!(run(&root, &show), before);
        assert_eq!(run(&root, &history), events);
        unchanged(&root);
    }
}

#[test]
fn private_context_expands_only_the_original_fold_without_advancing_the_turn() {
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let state = dir.path().join(mode);
        let state = state.to_str().unwrap();
        let profile = [
            "--profile",
            "scripted",
            "--mode",
            mode,
            "--state-dir",
            state,
            "--json",
        ];
        let ask = rows(&run(&root, &[&["ask", QUESTION][..], &profile].concat()));
        let id = ask[0]["session"].as_str().unwrap();
        let show = ["session", "show", id, "--state-dir", state, "--json"];
        let before = run(&root, &show);
        let context = [&["session", "context", id][..], &profile].concat();
        let full = rows(&run(&root, &context)).remove(0);
        assert_eq!(full["kind"], "context");
        let answer = ask.iter().find(|e| e["kind"] == "answer").unwrap();
        let selected = [&context[..], &["--at", answer["cursor"].as_str().unwrap()]].concat();
        assert_eq!(rows(&run(&root, &selected)), std::slice::from_ref(&full));
        for cursor in [history(&ask)[0]["cursor"].as_str().unwrap(), "foreign"] {
            let rejected = Command::new(env!("CARGO_BIN_EXE_kaji"))
                .env_clear()
                .current_dir(&root)
                .args(&context)
                .args(["--at", cursor])
                .output()
                .unwrap();
            assert!(!rejected.status.success());
            assert!(rejected.stdout.is_empty());
        }
        let payload = &full["payload"];
        assert!(payload["fold"].is_null());
        assert!(payload["input"].to_string().contains(QUESTION));
        let limit = (payload["bytes"].as_u64().unwrap() - 1).to_string();
        let small = [&context[..], &["--max-bytes", limit.as_str()]].concat();
        if mode == "direct" {
            let folded = run(&root, &small);
            let record = rows(&folded).remove(0);
            assert_eq!(record["payload"]["fold"]["exchanges"], 1);
            let expand = |source: &str, args: &[&str]| {
                let file = dir.path().join("context.json");
                fs::write(&file, source).unwrap();
                Command::new(env!("CARGO_BIN_EXE_kaji"))
                    .env_clear()
                    .current_dir(&root)
                    .args(args)
                    .arg("--expand")
                    .stdin(Stdio::from(fs::File::open(file).unwrap()))
                    .output()
                    .unwrap()
            };
            let expanded = expand(&folded, &selected);
            assert!(expanded.status.success(), "{expanded:?}");
            assert_eq!(
                serde_json::from_slice::<Value>(&expanded.stdout).unwrap(),
                full
            );
            // The omitted exchange contains both searches. The retained
            // read calls begin at the next assistant message.
            let messages = &payload["input"]["messages"].as_array().unwrap()[2..5];
            let bytes = serde_json::to_vec(messages).unwrap().len();
            let exchange = |source: &str, index: &str, limit: usize| {
                let options = ["--exchange", index, "--max-bytes", &limit.to_string()];
                expand(source, &[&selected[..], &options].concat())
            };
            let first = [&context[..], &["--exchange", "1"]].concat();
            let missing_expand = Command::new(env!("CARGO_BIN_EXE_kaji"))
                .env_clear()
                .current_dir(&root)
                .args(&first)
                .output()
                .unwrap();
            assert_eq!(missing_expand.status.code(), Some(2));
            assert!(missing_expand.stdout.is_empty());
            for out in [expand(&folded, &first), exchange(&folded, "1", bytes)] {
                assert!(out.status.success(), "{out:?}");
                let group: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(group["kind"], "context_exchange");
                assert_eq!(group["session"], id);
                assert_eq!(
                    group["payload"],
                    serde_json::json!({"exchange":1,"bytes":bytes,"messages":messages})
                );
            }
            let link: Value =
                serde_json::from_str(record["payload"]["fold"]["link"].as_str().unwrap()).unwrap();
            let digest = link["digest"].as_str().unwrap();
            let forged = folded.replace(digest, &"0".repeat(digest.len()));
            let bad = folded.replace("digest", "bogus");
            let narrowed = [&context[..], &["--file", "src/main.rs"]].concat();
            let oversized = format!("{folded}{}", " ".repeat(1024 * 1024));
            for out in [
                expand(&bad, &context),
                expand(&folded, &small),
                expand("{}", &context),
                expand(&folded, &narrowed),
                expand(&folded, &[&first[..], &["--file", "src/main.rs"]].concat()),
                expand(&folded, &[&first[..], &["--exchange", "1"]].concat()),
                expand(&oversized, &context),
                expand(
                    &folded,
                    &[&selected[..], &["--max-bytes", &bytes.to_string()]].concat(),
                ),
                exchange(&folded, "1", bytes - 1),
                exchange(&folded, "0", 262144),
                exchange(&folded, "2", 262144),
                exchange(&forged, "1", bytes),
            ] {
                assert!(!out.status.success());
                assert!(out.stdout.is_empty());
            }
            fs::write(root.join("src/main.rs"), "different").unwrap();
            for stale in [expand(&folded, &selected), exchange(&folded, "1", bytes)] {
                assert!(!stale.status.success());
                assert!(stale.stdout.is_empty());
            }
            fs::write(root.join("src/main.rs"), FILES[0].1).unwrap();
        }
        assert_eq!(run(&root, &show), before);
        unchanged(&root);
    }
}

#[test]
fn branching_rechecks_the_head_and_rereads_evidence_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    for mode in ["direct", "guest"] {
        let state = dir.path().join(mode);
        let state = state.to_str().unwrap();
        let args = [
            "--state-dir",
            state,
            "--profile",
            "scripted",
            "--mode",
            mode,
            "--json",
        ];
        let original = rows(&run(&root, &[&["ask", QUESTION][..], &args].concat()));
        let id = original[0]["session"].as_str().unwrap();
        let parent = original.iter().find(|e| e["kind"] == "answer").unwrap();
        let from = parent["cursor"].as_str().unwrap();
        let expected = original.last().unwrap()["revision"].to_string();
        let branch = [
            &[
                "session",
                "branch",
                id,
                "--from",
                from,
                "--expected",
                &expected,
                QUESTION,
            ][..],
            &args,
        ]
        .concat();
        // A rejected branch exposes its ID but never advances the head.
        let mut invalid = branch.clone();
        let admission = original.iter().find(|e| e["kind"] == "accepted").unwrap();
        invalid[4] = admission["cursor"].as_str().unwrap();
        let denied = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args(invalid)
            .output()
            .unwrap();
        assert_eq!(denied.status.code(), Some(1));
        let opening: Value = serde_json::from_slice(&denied.stdout).unwrap();
        let unused = opening["payload"]["command"].as_str().unwrap();
        let child = rows(&run(&root, &branch));
        assert_ne!(child[0]["payload"]["command"], unused);
        assert_eq!(
            receipt(&root, state, id, unused)["payload"]["admitted"],
            false
        );
        let guard = original[0]["payload"]["command"].as_str().unwrap();
        let stale = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args(["resume", id, "--command", guard])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(stale.status.code(), Some(1));
        assert!(stale.stdout.is_empty());
        let link = child.iter().find(|e| e["kind"] == "branched").unwrap();
        assert_eq!(link["payload"]["from"], from);
        let answer = child.iter().find(|e| e["kind"] == "answer").unwrap();
        assert_ne!(answer["turn"], parent["turn"]);
        assert_ne!(answer["payload"]["cites"], parent["payload"]["cites"]);
        assert_eq!(sources(&child).len(), 2);
        let show = ["session", "show", id, "--state-dir", state, "--json"];
        let head = run(&root, &show);
        let rejected = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args(&branch)
            .output()
            .unwrap();
        assert!(!rejected.status.success());
        assert!(rejected.stdout.is_empty());
        let context = [&["session", "context", id][..], &args].concat();
        let question = |args: &[&str]| {
            rows(&run(&root, args))[0]["payload"]["input"]["messages"][1]["content"].clone()
        };
        assert_eq!(question(&context), format!("{QUESTION}\n{QUESTION}"));
        assert_eq!(
            question(&[&context[..], &["--at", from]].concat()),
            QUESTION
        );
        assert_eq!(run(&root, &show), head);
        unchanged(&root);
    }
}

#[path = "../src/inspect/scripted.rs"]
mod scripted;

async fn hold_with_queue(
    root: &Path,
    state: &Path,
    guest: bool,
    follow: &str,
) -> (
    kaji_runtime::session::SessionId,
    kaji_runtime::session::TurnId,
) {
    use kaji_runtime::session::{
        Change, Command as Input, CommandId, Feed, OpenOptions, Session, SessionHandle, Target,
    };
    let owner = Session::open(OpenOptions {
        root: root.to_owned(),
        allowed: vec!["src/main.rs".into(), "tests/cli.rs".into()],
        allow_directories: false,
        state_dir: state.to_owned(),
        target: Target::New,
        profile: scripted::recording(QUESTION, guest).unwrap(),
        pause_after_tool: true,
    })
    .await
    .unwrap();
    let id = owner.id();
    let client = owner.handle();
    let mut feed = client.subscribe(None);
    let original = u128::MAX.to_string();
    // No question reached this session. Even a guarded resume may only show it.
    let idle = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root)
        .env_clear()
        .args([
            "resume",
            &id.to_string(),
            "--command",
            &original,
            "--state-dir",
        ])
        .arg(state)
        .args([
            "--profile",
            "scripted",
            "--mode",
            if guest { "guest" } else { "direct" },
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(idle.status.code(), Some(3));
    assert_eq!(
        serde_json::from_slice::<Value>(&idle.stdout).unwrap()["payload"]["status"],
        "idle"
    );
    assert_eq!(client.receipt(CommandId(u128::MAX)).await.unwrap(), None);
    let turn = client
        .submit(
            CommandId(u128::MAX),
            Input::Ask {
                text: QUESTION.into(),
            },
        )
        .await
        .unwrap()
        .turn
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !matches!(
            feed.next().await.unwrap().unwrap().change,
            Change::ToolSettled { .. } | Change::GuestSettled { .. }
        ) {}
    })
    .await
    .unwrap();
    client
        .submit(
            CommandId(2),
            Input::Steer {
                turn,
                text: MARKER.into(),
            },
        )
        .await
        .unwrap();
    client
        .submit(
            CommandId(3),
            Input::FollowUpAt {
                turn,
                expected: owner.queued().revision,
                text: follow.into(),
            },
        )
        .await
        .unwrap();
    let active = owner.queued();
    assert_eq!(
        active,
        Session::pending_inputs(state.to_owned(), id).await.unwrap()
    );
    client
        .submit(CommandId(4), Input::Stop { turn })
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !matches!(feed.next().await.unwrap().unwrap().change, Change::Stopped) {}
    })
    .await
    .unwrap();
    owner.shutdown().await.unwrap();
    (id, turn)
}

#[tokio::test]
async fn resume_drives_the_promoted_follow_up_to_its_own_answer() {
    use kaji_runtime::session::{CommandId, Session, Status};
    for mode in ["direct", "guest"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        checkout(&root);
        let state = dir.path().join("state");
        let (id, first) = hold_with_queue(&root, &state, mode == "guest", QUESTION).await;
        let output = run(
            &root,
            &[
                "resume",
                &id.to_string(),
                "--profile",
                "scripted",
                "--mode",
                mode,
                "--state-dir",
                state.to_str().unwrap(),
                "--json",
            ],
        );
        let records = rows(&output);
        let sequence: Vec<_> = records
            .iter()
            .filter(|r| {
                matches!(
                    r["kind"].as_str(),
                    Some("steered" | "answer" | "promoted" | "status")
                )
            })
            .collect();
        let [steered, answer, promoted, second, status] = sequence.as_slice() else {
            panic!("{mode} lost a turn: {sequence:?}")
        };
        assert_eq!(steered["kind"], "steered");
        assert_eq!(steered["payload"]["command"], "2");
        assert_eq!(answer["kind"], "answer");
        assert_eq!(answer["turn"], first.to_string());
        assert_eq!(promoted["kind"], "promoted");
        assert_eq!(promoted["payload"]["command"], "3");
        assert_eq!(promoted["revision"], answer["revision"]);
        assert_ne!(promoted["cursor"], answer["cursor"]);
        assert_ne!(promoted["turn"], answer["turn"]);
        assert_eq!(second["kind"], "answer");
        assert_eq!(second["turn"], promoted["turn"]);
        assert_eq!(status["payload"]["status"], "finished");
        assert_eq!(status["turn"], second["turn"]);
        let (head, receipt) = Session::reconnect(state, id).await.unwrap();
        assert_eq!(head.cursor.as_str(), status["cursor"]);
        assert!(matches!(head.status,Status::Finished(t) if t.to_string()==second["turn"]));
        let receipt = receipt.unwrap();
        assert_eq!(receipt.command, CommandId(3));
        assert_eq!(receipt.turn, None);
        unchanged(&root);
    }
}

#[tokio::test]
async fn held_queues_can_be_inspected_and_withdrawn_across_processes_without_resuming() {
    use kaji_runtime::session::{Change, Session, Status};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    checkout(&root);
    let state = dir.path().join("state");
    let (id, turn) = hold_with_queue(&root, &state, false, MARKER).await;
    let original = u128::MAX.to_string();
    let held = Session::inspect(state.clone(), id).await.unwrap();
    let session = id.to_string();
    let path = state.to_str().unwrap();
    let queue = ["session", "queue", &session, "--state-dir", path, "--json"];
    let mut current = rows(&run(&root, &queue)).remove(0);
    assert_eq!(
        current["payload"],
        serde_json::json!({"steering":["2"],"follow_ups":["3"]})
    );
    // Host requests can use arbitrary IDs.
    let next = current["revision"].as_u64().unwrap() + 3;
    let resume_id = next.to_string();
    let stop_id = (next + 1).to_string();
    for (command, request) in [("2", resume_id.as_str()), ("3", stop_id.as_str())] {
        let revision = current["revision"].to_string();
        let withdraw = [
            "session",
            "withdraw",
            &session,
            "--state-dir",
            path,
            "--profile",
            "scripted",
            "--command",
            command,
            "--request",
            request,
            "--expected",
            &revision,
            "--json",
        ];
        let updated = run(&root, &withdraw);
        assert_eq!(updated, run(&root, &withdraw));
        assert_eq!(updated, run(&root, &queue));
        current = rows(&updated).remove(0);
    }
    assert_eq!(
        current["payload"],
        serde_json::json!({"steering":[],"follow_ups":[]})
    );
    let head = Session::inspect(state.clone(), id).await.unwrap();
    assert_eq!(head.status, Status::Held(turn));
    assert_eq!(&head.recent[..held.recent.len()], held.recent);
    assert_eq!(head.recent.len(), held.recent.len() + 4);
    assert_eq!(
        head.recent
            .iter()
            .filter(|e| matches!(e.change, Change::Withdrawn(_)))
            .count(),
        2
    );
    let resume = [
        "resume",
        &session,
        "--state-dir",
        path,
        "--profile",
        "scripted",
        "--json",
        "--command",
    ];
    // A steering or stop receipt can name this turn but cannot stand in for its ask.
    for other in ["2", "3", "4", &resume_id] {
        let rejected = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(&root)
            .env_clear()
            .args(resume)
            .arg(other)
            .output()
            .unwrap();
        assert_eq!(rejected.status.code(), Some(1));
        assert!(rejected.stdout.is_empty());
    }
    assert_eq!(Session::inspect(state.clone(), id).await.unwrap(), head);
    let resumed = rows(&run(&root, &[&resume[..], &[&original]].concat()));
    let command = resumed[0]["payload"]["command"].as_str().unwrap();
    let admitted = resumed.iter().find(|e| e["kind"] == "resumed").unwrap();
    assert_eq!(admitted["payload"]["command"], command);
    let row = receipt(&root, path, &session, command);
    assert_eq!(row["cursor"], admitted["cursor"]);
    assert_eq!(row["revision"], admitted["revision"]);
    assert_eq!(
        Session::reconnect(state, id)
            .await
            .unwrap()
            .1
            .unwrap()
            .command
            .to_string(),
        command
    );
    assert_eq!(resumed.iter().filter(|r| r["kind"] == "answer").count(), 1);
    assert!(
        !resumed
            .iter()
            .any(|r| r["kind"] == "promoted" || r["kind"] == "steered")
    );
    unchanged(&root);
}

#[test]
fn doctor_explains_the_initial_catalog_without_opening_a_session() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    checkout(root);
    for (name, mode, exposure, entry) in [
        ("pi.grep", "direct", "declared", Some("grep")),
        ("find", "direct", "declared", Some("find")),
        ("pi.read", "guest", "guest", Some("fabric_exec")),
        ("pi.grep", "guest", "guest", Some("fabric_exec")),
        ("fabric_exec", "guest", "declared", Some("fabric_exec")),
        ("fabric_exec", "direct", "disabled", None),
    ] {
        let output = run(
            root,
            &["doctor", "--explain", name, "--mode", mode, "--json"],
        );
        let row: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(row["kind"], "tool_explanation");
        assert_eq!(row["profile"], "scripted");
        assert_eq!(row["tool"], name.trim_start_matches("pi."));
        assert_eq!(row["mode"], mode);
        assert_eq!(row["exposure"], exposure);
        assert_eq!(row["model_tool"], serde_json::json!(entry));
        assert_eq!(row["grant_count"], 2);
        assert_eq!(row["grant_source"], "defaults");
        assert!(row.get("session").is_none());
    }
    let plain = run(root, &["doctor", "--explain", "pi.grep"]);
    assert!(plain.contains("direct") && plain.contains("Model tool grep"));
    for (args, code) in [
        (&["--explain", "pi.grep", "--file", "src"][..], 1),
        (&["--explain", "pi.grep", "--file", "../outside"], 2),
        (&["--explain", "private-name"], 2),
        (&["--explain", "grep", "--explain", "grep"], 2),
        (&["--explain", "read", "--state-dir", "private-name"], 2),
        (&["--explain", "read", "--pause-after-tool"], 2),
        (&["--explain", "read", "--mode", "unknown"], 2),
        (&[], 2),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .current_dir(root)
            .arg("doctor")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}");
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("private-name"));
    }
    unchanged(root);
}

#[test]
fn doctor_checks_the_provider_binding_without_a_key_or_private_output() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    checkout(root);
    for (name, revision, mode) in [
        ("deepseek", "deepseek-fixture-20260228", "direct"),
        ("zro", "deepseek-v4.1-flash-1214", "guest"),
    ] {
        let config = serde_json::json!({
            "revision":revision, "account":"PRIVATE_ACCOUNT", "max_cost_microusd":32000,
            "request_bound_microusd":4000, "guest": mode=="guest",
            "approved_non_thinking_tools":true
        });
        let origin = format!("KAJI_{}_PROFILE", name.to_uppercase());
        let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
        command
            .current_dir(root)
            .env_clear()
            .env(&origin, config.to_string())
            .args([
                "doctor",
                "--explain",
                "grep",
                "--profile",
                name,
                "--mode",
                mode,
                "--file",
                "notes/unrelated.txt",
                "--json",
            ]);
        let out = command.output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        for secret in ["PRIVATE_ACCOUNT", revision, "unrelated.txt", MARKER.trim()] {
            assert!(!text.contains(secret));
        }
        let row: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(row["origin"], origin);
        assert_eq!(row["profile"], name);
        assert_eq!(row["grant_count"], 1);
        assert_eq!(row["grant_source"], "--file");
        assert_eq!(
            row["model_tool"],
            if mode == "guest" {
                "fabric_exec"
            } else {
                "grep"
            }
        );
        for field in ["guest", "approved_non_thinking_tools"] {
            let mut invalid = config.clone();
            invalid[field] = serde_json::json!(!config[field].as_bool().unwrap());
            let err = command.env(&origin, invalid.to_string()).output().unwrap();
            assert_eq!(err.status.code(), Some(1));
            assert!(err.stdout.is_empty());
            assert!(!String::from_utf8_lossy(&err.stderr).contains("PRIVATE_ACCOUNT"));
        }
    }
    unchanged(root);
}
