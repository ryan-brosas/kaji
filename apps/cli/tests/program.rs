#![cfg(all(any(feature = "inspect", feature = "remote"), target_os = "linux"))]

use serde_json::Value;
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::{Command, Output},
};

const SOURCE: &str = r#"{
    let hit = kaji.grep("target_function").await?;
    Ok(kaji.read(hit, 1).await?)
}"#;

fn invoke(root: &Path, args: &[&str], status: i32) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root)
        .env_clear()
        .arg("program")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{args:?} {output:?}");
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("UNGRANTED"));
    }
    output
}

fn report(root: &Path, args: &[&str], status: i32) -> Value {
    let output = invoke(root, args, status);
    assert!(output.stderr.is_empty(), "{output:?}");
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["v"], 1);
    assert_eq!(json["language"], "kaji-rust/1");
    json
}

#[test]
fn check_needs_only_the_source_and_reports_compiler_errors_before_access() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("review.kaji");
    fs::write(&path, SOURCE).unwrap();
    let check = report(root, &["check", "review.kaji"], 0);
    assert_eq!(check["bounds"]["calls"], 2);
    assert_eq!(check["bounds"]["page_bytes"], 8192);
    assert_eq!(check["profile"], "ReleaseA");
    assert_eq!(check["operations"], serde_json::json!(["grep", "read"]));
    assert!(!check.to_string().contains("target_function"));
    assert!(check.get("evidence").is_none());
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);

    fs::write(&path, r#"{ let a="UNGRANTED"; Ok((a,a)) }"#).unwrap();
    fs::create_dir(root.join("denied")).unwrap();
    for args in [
        vec!["check", "review.kaji"],
        vec!["run", "review.kaji", "--file", "denied"],
    ] {
        let output = invoke(root, &args, 1);
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        assert!(diagnostic.contains("T004 at bytes"), "{diagnostic}");
        assert!(diagnostic.contains("available owner"));
    }
    fs::write(&path, SOURCE).unwrap();
    let alias = root.join("alias.kaji");
    fs::hard_link(&path, &alias).unwrap();
    invoke(root, &["check", "alias.kaji"], 1);
    fs::remove_file(alias).unwrap();
    fs::write(&path, " ".repeat(8193)).unwrap();
    let output = invoke(root, &["check", "review.kaji"], 1);
    assert!(String::from_utf8_lossy(&output.stderr).contains("8192"));
}

#[test]
fn sdk_search_lists_only_local_reads_without_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("grant"), "UNGRANTED").unwrap();
    let source = root.join("help.kaji");
    let search = |fragment: &str| {
        fs::write(
            &source,
            format!(r#"{{ Ok(kaji.sdk_search("{fragment}")) }}"#),
        )
        .unwrap();
        let checked = report(root, &["check", "help.kaji"], 0);
        assert_eq!(checked["bounds"]["calls"], 0);
        assert_eq!(checked["operations"], serde_json::json!([]));
        let run = report(
            root,
            &[
                "run",
                "help.kaji",
                "--expect-image",
                checked["image"].as_str().unwrap(),
                "--file",
                "grant",
            ],
            0,
        );
        assert_eq!(run["calls"], 0);
        assert_eq!(run["bytes_read"], 0);
        assert_eq!(run["evidence"], serde_json::json!([]));
        run["result"]["Ok"].clone()
    };
    let names = search("");
    let names: Vec<_> = names
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            s.as_str()
                .unwrap()
                .strip_prefix("kaji.")
                .unwrap()
                .split_once('(')
                .unwrap()
                .0
        })
        .collect();
    assert_eq!(
        names,
        [
            "file",
            "find",
            "grep",
            "grep_all",
            "grep_all_in",
            "grep_in",
            "lookup",
            "lookup_in",
            "ls",
            "read",
            "read_at",
            "read_next"
        ]
    );
    assert_eq!(search("grep").as_array().unwrap().len(), 4);
    for absent in ["GREP", "kaji.read", "duplicates", "import", "grant"] {
        assert!(search(absent).is_null());
    }
    assert!(search(&"a".repeat(129)).is_null());
    fs::write(
        &source,
        format!(r#"{{ Ok(kaji.sdk_search("{}")) }}"#, "a".repeat(130)),
    )
    .unwrap();
    invoke(root, &["check", "help.kaji"], 1);
    for bad in [
        r#"{ let s = "read"; Ok(kaji.sdk_search(s)) }"#,
        r#"{ Ok(kaji.sdk_search("bad query")) }"#,
        r#"{ Ok(kaji.sdk_search("grep").await?) }"#,
        r#"{ Ok(kaji.sdk_search("grep", "read")) }"#,
        r#"{ Ok(other.sdk_search("grep")) }"#,
    ] {
        fs::write(&source, bad).unwrap();
        assert!(
            invoke(root, &["check", "help.kaji"], 1).stdout.is_empty(),
            "{bad}"
        );
    }
}

#[test]
fn diagnostic_offsets_distinguish_eof_from_token_and_delimiter_errors() {
    let dir = tempfile::tempdir().unwrap();
    let prefix = "// 🦀 e\u{301}\r\n\tlet x = ";
    let statement = format!("{prefix}\"value\"\r\n");
    let braced = format!("{{{statement}}}");
    let at_token = format!("{prefix};");
    for (source, code, range) in [
        (statement.as_str(), "P001", statement.len()..statement.len()),
        (prefix, "P001", prefix.len()..prefix.len()),
        (braced.as_str(), "P001", braced.len() - 1..braced.len()),
        (at_token.as_str(), "P001", prefix.len()..prefix.len() + 1),
        ("{", "P001", 0..0),
        ("", "T003", 0..0),
    ] {
        fs::write(dir.path().join("broken.kaji"), source).unwrap();
        let output = invoke(dir.path(), &["check", "broken.kaji"], 1);
        assert!(output.stdout.is_empty());
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(
            message.contains(&format!("{code} at bytes {range:?}.")),
            "{source:?} expected {range:?}, got {message}"
        );
    }
}

#[test]
fn every_run_uses_only_the_current_source_files_and_grants() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "target_function UNGRANTED").unwrap();
    fs::write(root.join("a"), "target_function old").unwrap();
    fs::write(root.join("b"), "other").unwrap();
    fs::write(root.join("review.kaji"), SOURCE).unwrap();
    let args = ["run", "review.kaji", "--file", "a", "--file", "b"];
    let old = report(root, &args, 0);
    assert_eq!(old["calls"], 2);
    assert_eq!(old["result"]["Ok"]["text"], "target_function old");
    assert_eq!(old["result"]["Ok"], old["evidence"][1]);
    assert_eq!(old["evidence"][0]["items"][0]["path"], "a");

    fs::write(root.join("a"), "target_function new").unwrap();
    let new = report(root, &args, 0);
    assert_eq!(new["result"]["Ok"]["text"], "target_function new");
    assert_ne!(
        new["evidence"][1]["items"][0]["revision"],
        old["evidence"][1]["items"][0]["revision"]
    );

    let miss = report(root, &["run", "review.kaji", "--file", "b"], 1);
    assert_eq!(miss["result"]["Err"], "missing_hit");
    assert_eq!(miss["calls"], 1);
    assert!(miss["evidence"][0]["items"].as_array().unwrap().is_empty());
    fs::write(root.join("review.kaji"), "{ Ok(42) }").unwrap();
    let changed = report(root, &args, 0);
    assert_eq!(changed["result"]["Ok"], 42);
    assert_eq!(changed["calls"], 0);
    assert_eq!(changed["bytes_read"], 0);
    assert_eq!(fs::read_dir(root).unwrap().count(), 4);
}

#[test]
fn isolated_run_matches_host_evidence_and_rejects_invalid_flags() {
    fn without_handles(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(without_handles),
            Value::Object(fields) => {
                fields.remove("handle");
                fields.values_mut().for_each(without_handles);
            }
            _ => {}
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("a"), "alpha first\n").unwrap();
    fs::write(root.join("b"), "beta second\n").unwrap();
    fs::write(root.join("hidden"), "alpha beta UNGRANTED\n").unwrap();
    let source = r#"{
        let a = kaji.grep("alpha").await?;
        let b = kaji.grep("beta").await?;
        let mut pages = kaji.collector(2)?;
        for lane in kaji.join2(kaji.read(a, 1), kaji.read(b, 1)).await? {
            pages.push(lane?)?;
        }
        Ok(pages)
    }"#;
    fs::write(root.join("review.kaji"), source).unwrap();
    let checked = report(root, &["check", "review.kaji"], 0);
    let image = checked["image"].as_str().unwrap();
    let mut wrong = image.to_owned();
    wrong.replace_range(..1, if image.starts_with('0') { "1" } else { "0" });
    assert!(
        invoke(root, &["check", "review.kaji", "--isolated"], 2)
            .stdout
            .is_empty()
    );
    for suffix in [
        vec!["--isolated", "--isolated", "--file", "a"],
        vec!["--file", "a", "--isolated"],
        vec!["--isolated", "--file", "a", "--expect-image", image],
        vec![
            "--isolated",
            "--expect-image",
            "not-an-image",
            "--file",
            "a",
        ],
    ] {
        let mut args = vec!["run", "review.kaji"];
        args.extend(suffix);
        assert!(invoke(root, &args, 2).stdout.is_empty());
    }
    let mut stale_args = vec!["run", "review.kaji", "--isolated"];
    stale_args.extend(["--expect-image", wrong.as_str(), "--file", "a"]);
    let stale = invoke(root, &stale_args, 1);
    assert!(stale.stdout.is_empty());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("image_mismatch"));

    let files = ["--file", "a", "--file", "b"];
    let mut plain_args = vec!["run", "review.kaji"];
    let mut isolated_args = vec!["run", "review.kaji", "--isolated"];
    let mut pinned_args = vec!["run", "review.kaji", "--isolated", "--expect-image", image];
    for args in [&mut plain_args, &mut isolated_args, &mut pinned_args] {
        args.extend(files);
    }
    let normal = report(root, &plain_args, 0);
    assert_eq!(normal["calls"], 4);
    assert!(normal["bytes_read"].as_u64().is_some_and(|n| n > 0));
    assert_eq!(normal["evidence"].as_array().unwrap().len(), 4);
    for (i, (path, text)) in [("a", "alpha first\n"), ("b", "beta second\n")]
        .into_iter()
        .enumerate()
    {
        assert_eq!(normal["evidence"][i]["items"][0]["path"], path);
        assert_eq!(normal["result"]["Ok"][i]["text"], text);
    }

    let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .current_dir(root)
        .env_clear()
        .arg("program")
        .args(&pinned_args)
        .output()
        .unwrap();
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("UNGRANTED"));
    }
    if output.status.code() == Some(1)
        && std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none()
        && String::from_utf8_lossy(&output.stderr).contains("guest_sandbox_unavailable")
    {
        assert!(output.stdout.is_empty());
        return;
    }
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let mut reports = [
        normal,
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        report(root, &isolated_args, 0),
    ];
    for actual in &mut reports {
        for i in 0..2 {
            assert_eq!(actual["result"]["Ok"][i], actual["evidence"][i + 2]);
        }
        without_handles(actual);
    }
    assert_eq!(reports[1], reports[0]);
    assert_eq!(reports[2], reports[0]);

    let mut missing = report(root, &["run", "review.kaji", "--file", "a"], 1);
    let mut isolated_missing = report(
        root,
        &["run", "review.kaji", "--isolated", "--file", "a"],
        1,
    );
    assert_eq!(missing["result"]["Err"], "missing_hit");
    assert_eq!(missing["calls"], 2);
    without_handles(&mut missing);
    without_handles(&mut isolated_missing);
    assert_eq!(isolated_missing, missing);

    fs::write(
        root.join("review.kaji"),
        r#"{ Ok(kaji.sdk_search("read")) }"#,
    )
    .unwrap();
    let help = report(root, &isolated_args, 0);
    assert_eq!(help, report(root, &plain_args, 0));
    assert_eq!(help["result"]["Ok"].as_array().unwrap().len(), 3);
    assert_eq!(help["calls"], 0);
    assert_eq!(help["bytes_read"], 0);
    assert_eq!(help["evidence"], serde_json::json!([]));
}

#[test]
fn exact_read_ignores_comments_and_never_widens_the_grant() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("lib.rs"), "// fn load() is in src/lib.rs\n").unwrap();
    fs::write(
        root.join("src/lib.rs"),
        "// fn load() changed\nfn load() {\n    work();\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("review.kaji"),
        r#"{
            let file = kaji.file("src/lib.rs").await?;
            Ok(kaji.read_at(file, 2, 2).await?)
        }"#,
    )
    .unwrap();
    let checked = report(root, &["check", "review.kaji"], 0);
    assert_eq!(checked["profile"], "ExactV1");
    assert_eq!(
        checked["operations"],
        serde_json::json!(["file", "read_at"])
    );
    assert!(!checked.to_string().contains("lib.rs"));
    let args = [
        "run",
        "review.kaji",
        "--file",
        "lib.rs",
        "--file",
        "src/lib.rs",
    ];
    let run = report(root, &args, 0);
    assert_eq!(run["calls"], 2);
    assert_eq!(run["evidence"][0]["items"][0]["path"], "src/lib.rs");
    assert_eq!(run["result"]["Ok"], run["evidence"][1]);
    assert_eq!(run["result"]["Ok"]["items"][0]["line"], 2);
    assert_eq!(run["result"]["Ok"]["text"], "fn load() {\n    work();\n");

    fs::write(root.join("src/lib.rs"), "// fn load()\nUNGRANTED").unwrap();
    let denied = report(root, &args[..4], 1);
    assert_eq!(denied["calls"], 1);
    assert_eq!(denied["bytes_read"], 0);
    assert_eq!(denied["result"]["Err"], "missing_file");
    assert!(
        denied["evidence"][0]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

const READ_NEXT: &str = r#"{
    let file = kaji.file("a").await?;
    let page = kaji.read(file, 1).await?;
    Ok(kaji.read_next(page, 1).await?)
}"#;

#[test]
fn read_next_resumes_at_the_exact_utf8_boundary_like_direct_read() {
    use kaji_runtime::actions::Inspector;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("review.kaji"), READ_NEXT).unwrap();
    let check = report(root, &["check", "review.kaji"], 0);
    assert_eq!(check["profile"], "ContinuationsV1");
    assert_eq!(check["operations"], json!(["file", "read", "read_next"]));
    assert_eq!(check["bounds"]["calls"], 3);
    assert_eq!(check["bounds"]["page_bytes"], 2 * 8192);

    let text = format!("{}界tail\n", "x".repeat(8191));
    fs::write(root.join("a"), &text).unwrap();
    let run = report(root, &["run", "review.kaji", "--file", "a"], 0);
    let mut direct = Inspector::open(root, vec!["a".into()]).unwrap();
    let file = direct.execute("find", r#"{"glob":"a"}"#).unwrap();
    let mut handle = Some(file.items[0].handle.clone());
    for (i, start, end) in [(1, 0, 8191), (2, 8191, text.len())] {
        let args = json!({"handle":handle,"count":1});
        let read = direct.execute("read", &args.to_string()).unwrap();
        let page = &run["evidence"][i];
        assert_eq!(page["text"], &text[start..end]);
        assert_eq!(page["text"], read.text.unwrap());
        assert_eq!(page["items"][0]["line"], 1);
        assert_eq!(page["items"][0]["start"], start);
        assert_eq!(page["items"][0]["end"], end);
        assert_eq!(page["complete"], read.complete);
        handle = read.next;
    }
    assert_eq!(run["result"]["Ok"], run["evidence"][2]);
    assert_eq!(run["calls"], direct.calls());
    assert!(run["bytes_read"].as_u64().unwrap() >= direct.bytes_read() as u64);
}

#[test]
fn page_info_projects_receipts_without_consuming_pages_or_extra_calls() {
    use kaji_runtime::actions::Inspector;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("review.kaji"),
        r#"{
        let file = kaji.file("a").await?;
        let page = kaji.read(file, 1).await?;
        let first = (page.complete, (page.line, (page.start, page.end)));
        let last = if page.complete { page } else { kaji.read_next(page, 1).await? };
        Ok((first, (last.complete, (last.line, (last.start, last.end)))))
    }"#,
    )
    .unwrap();
    let check = report(root, &["check", "review.kaji"], 0);
    assert_eq!(check["profile"], "PageInfoV1");
    assert_eq!(check["operations"], json!(["file", "read", "read_next"]));
    assert_eq!(check["bounds"]["calls"], 3);
    assert_eq!(check["bounds"]["page_bytes"], 2 * 8192);

    for (text, calls, expected) in [
        (
            "done\n".to_owned(),
            2,
            json!([[true, [1, [0, 5]]], [true, [1, [0, 5]]]]),
        ),
        (
            "head\nlast\n".to_owned(),
            3,
            json!([[false, [1, [0, 5]]], [true, [2, [5, 10]]]]),
        ),
        (
            format!("{}界tail\n", "x".repeat(8191)),
            3,
            json!([[false, [1, [0, 8191]]], [true, [1, [8191, 8199]]]]),
        ),
    ] {
        fs::write(root.join("a"), &text).unwrap();
        let run = report(root, &["run", "review.kaji", "--file", "a"], 0);
        assert_eq!(run["calls"], calls);
        assert_eq!(run["evidence"].as_array().unwrap().len(), calls);
        assert_eq!(run["result"]["Ok"], expected);

        let mut direct = Inspector::open(root, vec!["a".into()]).unwrap();
        let file = direct.execute("find", r#"{"glob":"a"}"#).unwrap();
        let mut handle = Some(file.items[0].handle.clone());
        for i in 0..calls - 1 {
            let args = json!({"handle":handle,"count":1});
            let read = direct.execute("read", &args.to_string()).unwrap();
            let span = &read.items[0];
            let projection = json!([read.complete, [span.line, [span.start, span.end]]]);
            let receipt = &run["evidence"][i + 1];
            assert_eq!(projection, expected[i]);
            assert_eq!(receipt["complete"], projection[0]);
            for (field, value) in [
                ("line", &projection[1][0]),
                ("start", &projection[1][1][0]),
                ("end", &projection[1][1][1]),
            ] {
                assert_eq!(&receipt["items"][0][field], value);
            }
            assert_eq!(receipt["text"], &text[span.start..span.end]);
            assert_eq!(receipt["text"], read.text.unwrap());
            handle = read.next;
        }
        assert!(handle.is_none());
        assert_eq!(run["calls"], direct.calls());
    }
}

#[test]
fn read_next_on_a_final_page_does_not_issue_another_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("review.kaji"), READ_NEXT).unwrap();
    fs::write(root.join("a"), "done").unwrap();
    let run = report(root, &["run", "review.kaji", "--file", "a"], 1);
    assert_eq!(run["result"]["Err"], "no_continuation");
    assert_eq!(run["calls"], 2);
    assert_eq!(run["evidence"].as_array().unwrap().len(), 2);
}

#[test]
fn a_missing_continuation_cancels_both_join_lanes_before_admission() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("a"), "done").unwrap();
    fs::write(
        root.join("review.kaji"),
        r#"{
        let a = kaji.file("a").await?;
        let b = kaji.file("a").await?;
        let page = kaji.read(a, 1).await?;
        let mut out = kaji.collector(2)?;
        for lane in kaji.join2(kaji.read(b, 1), kaji.read_next(page, 1)).await? {
            out.push(lane?)?;
        }
        Ok(out)
    }"#,
    )
    .unwrap();
    let run = report(root, &["run", "review.kaji", "--file", "a"], 1);
    assert_eq!(run["result"]["Err"], "no_continuation");
    assert_eq!(run["calls"], 3);
    assert_eq!(run["evidence"].as_array().unwrap().len(), 3);
}

#[test]
fn read_next_rejects_invalid_inputs_before_opening_the_grant() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("a")).unwrap();
    for (source, expected) in [
        (
            r#"{ let file = kaji.file("a").await?; Ok(kaji.read_next(file, 1).await?) }"#
                .to_owned(),
            "T002",
        ),
        (READ_NEXT.replace("page, 1", "page, 0"), "T008"),
        (READ_NEXT.replace("page, 1", "page, 65"), "T002"),
    ] {
        fs::write(root.join("review.kaji"), source).unwrap();
        let out = invoke(root, &["run", "review.kaji", "--file", "a"], 1);
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(&format!("{expected} at bytes")),
            "{out:?}"
        );
    }
}

#[test]
fn missing_malformed_and_directory_grants_never_widen_access() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "UNGRANTED").unwrap();
    fs::write(root.join("review.kaji"), "{ Ok(true) }").unwrap();
    symlink("src/main.rs", root.join("alias")).unwrap();
    for args in [
        vec!["run", "review.kaji"],
        vec!["run", "review.kaji", "--file"],
        vec!["run", "review.kaji", "--file", "../outside"],
        vec!["run", "review.kaji", "--file", "a", "--file", "a"],
        vec!["run", "review.kaji", "--profile", "scripted"],
        vec!["check", "review.kaji", "--file", "a"],
    ] {
        assert!(invoke(root, &args, 2).stdout.is_empty());
    }
    for file in ["src", "alias", ".env"] {
        let output = invoke(root, &["run", "review.kaji", "--file", file], 1);
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("file grants"));
    }
}

#[test]
fn sequence_lengths_count_only_confirmed_matches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = r#"{
        let mut hits = kaji.collector(2)?;
        for query in ["load", "save"] {
            if let Some(hit) = kaji.lookup(query).await? { hits.push(hit)?; }
        }
        Ok((hits.is_empty(), hits.len()))
    }"#;
    fs::write(root.join("count.kaji"), source).unwrap();
    let check = report(root, &["check", "count.kaji"], 0);
    assert_eq!(check["bounds"]["calls"], 2);
    assert_eq!(check["profile"], "LengthsV1");
    assert_eq!(check["operations"], serde_json::json!(["lookup"]));
    for (text, n) in [("no match", 0), ("load", 1), ("load\nsave", 2)] {
        fs::write(root.join("a"), text).unwrap();
        let result = report(root, &["run", "count.kaji", "--file", "a"], 0);
        assert_eq!(result["result"]["Ok"], serde_json::json!([n == 0, n]));
        assert_eq!(result["calls"], 2);
    }
}

#[test]
fn planned_collection_program_reports_and_runs_its_reviewed_image() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = include_str!("../../../docs/planning/examples/native-guest/collection-guest.rs");
    let fixture = include_str!("cli.rs");
    fs::write(root.join("collection.kaji"), source).unwrap();
    let checked = report(root, &["check", "collection.kaji"], 0);
    assert_eq!(checked["profile"], "ReleaseA");
    assert_eq!(checked["operations"], serde_json::json!(["lookup"]));
    assert_eq!(checked["bounds"]["calls"], 4);
    assert_eq!(checked["bounds"]["parallel"], 2);
    let image = checked["image"].as_str().unwrap();
    assert_eq!(image.len(), 64);
    let run = [
        "run",
        "collection.kaji",
        "--expect-image",
        image,
        "--file",
        "cli.rs",
    ];
    fs::write(root.join("cli.rs"), fixture).unwrap();
    let output = report(root, &run, 0);
    assert_eq!(output["calls"], 4);
    let evidence = output["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 4);
    assert_eq!(evidence[2]["complete"], true);
    assert_eq!(evidence[2]["items"], serde_json::json!([]));
    let hits = output["result"]["Ok"].as_array().unwrap();
    assert_eq!(hits.len(), 3);
    for ((hit, i), name) in hits.iter().zip([0, 1, 3]).zip([
        "shows_usage_by_default",
        "reports_runtime_version",
        "rejects_extra_arguments",
    ]) {
        assert_eq!(hit, &evidence[i]["items"][0]);
        let start = hit["start"].as_u64().unwrap() as usize;
        let end = hit["end"].as_u64().unwrap() as usize;
        assert_eq!(&fixture[start..end], name);
    }

    // A valid program with identical operations and bounds still needs review.
    fs::write(
        root.join("collection.kaji"),
        source.replace("missing_case", "another_case"),
    )
    .unwrap();
    fs::remove_file(root.join("cli.rs")).unwrap();
    let stale = invoke(root, &run, 1);
    assert!(stale.stdout.is_empty());
    assert!(String::from_utf8_lossy(&stale.stderr).contains("image_mismatch"));
    let mut malformed = run;
    malformed[3] = "not-an-image";
    assert!(invoke(root, &malformed, 2).stdout.is_empty());
}

#[test]
fn async_planning_program_matches_the_granted_test_while_prototype_apis_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let fixture = include_str!("cli.rs");
    fs::write(root.join("cli.rs"), fixture).unwrap();
    let program = root.join("case.kaji");
    fs::write(
        &program,
        include_str!("../../../docs/planning/examples/native-guest/async-guest.rs"),
    )
    .unwrap();
    let args = ["run", "case.kaji", "--file", "cli.rs"];
    let report = report(root, &args, 0);
    assert_eq!(report["calls"], 4);
    let pages = &report["result"]["Ok"];
    for (index, needle, count) in [(0, "fn rejects_extra_arguments", 3), (1, "Some(2)", 1)] {
        let expected: String = fixture
            .split_inclusive('\n')
            .skip_while(|s| !s.contains(needle))
            .take(count)
            .collect();
        assert!(!expected.is_empty());
        assert_eq!(pages[index]["text"], expected);
        assert_eq!(pages[index], report["evidence"][index * 2 + 1]);
    }
    for (src, code) in [
        (
            include_str!("../../../docs/planning/examples/native-guest/guest.rs"),
            "A001",
        ),
        (
            include_str!("../../../docs/planning/examples/native-guest/bytecode-guest.rs"),
            "S001",
        ),
    ] {
        fs::write(&program, src).unwrap();
        let rejected = invoke(root, &args, 1);
        assert!(rejected.stdout.is_empty());
        assert!(String::from_utf8_lossy(&rejected.stderr).contains(code));
    }
}

#[test]
fn bounded_match_lists_keep_direct_hit_order_and_read_each_granted_line() {
    use kaji_runtime::actions::Inspector;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("hidden"), "target UNGRANTED").unwrap();
    fs::write(root.join("a"), "// target comment\nfn target() {}\n").unwrap();
    fs::write(root.join("b"), "// distractor\nfn target_two() {}\n").unwrap();
    let program = r#"{
        let hits = kaji.grep_all("target").await?;
        let mut out = kaji.collector(8)?;
        for hit in hits {
            out.push(kaji.read(hit, 1).await?)?;
        }
        Ok(out)
    }"#;
    fs::write(root.join("matches.kaji"), program).unwrap();
    let check = report(root, &["check", "matches.kaji"], 0);
    assert_eq!(check["bounds"]["calls"], 9);
    assert_eq!(check["profile"], "MatchesV1");
    assert_eq!(check["operations"], serde_json::json!(["grep_all", "read"]));
    let run = report(
        root,
        &["run", "matches.kaji", "--file", "b", "--file", "a"],
        0,
    );
    let mut direct = Inspector::open(root, vec!["b".into(), "a".into()]).unwrap();
    let page = direct.execute("grep", r#"{"query":"target"}"#).unwrap();
    assert_eq!(page.items.len(), 3);
    let hits = run["evidence"][0]["items"].as_array().unwrap();
    assert_eq!(hits.len(), page.items.len());
    for (i, item) in page.items.iter().enumerate() {
        let value = serde_json::to_value(item).unwrap();
        for field in ["path", "revision", "line", "start", "end"] {
            assert_eq!(hits[i][field], value[field]);
        }
        let read = direct
            .execute(
                "read",
                &serde_json::json!({"handle":item.handle,"count":1}).to_string(),
            )
            .unwrap();
        assert_eq!(run["result"]["Ok"][i]["text"], read.text.unwrap());
    }
    assert_eq!(run["calls"], direct.calls());
}

#[test]
fn ordered_line_filters_read_only_matching_hits_in_source_order() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("a"),
        "target one\ntarget two\ngap\ntarget four\ntarget five\n",
    )
    .unwrap();
    fs::write(
        root.join("range.kaji"),
        r#"{
        let hits = kaji.grep_all("target").await?;
        let mut out = kaji.collector(8)?;
        for hit in hits.into_iter().filter(|h| h.line > 1).filter(|h| h.line <= 4) {
            out.push(kaji.read(hit, 1).await?)?;
        }
        Ok(out)
    }"#,
    )
    .unwrap();
    let check = report(root, &["check", "range.kaji"], 0);
    assert_eq!(check["profile"], "OrderedV1");
    assert_eq!(check["bounds"]["calls"], 9);
    let run = report(root, &["run", "range.kaji", "--file", "a"], 0);
    assert_eq!(run["calls"], 3);
    let pages = run["result"]["Ok"].as_array().unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0]["text"], "target two\n");
    assert_eq!(pages[1]["text"], "target four\n");
}

#[test]
fn ordered_lengths_allow_zero_on_either_side_of_the_comparison() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("length.kaji"),
        r#"{ let hits = kaji.grep_all("target").await?; Ok((0 < hits.len(), hits.len() <= 0)) }"#,
    )
    .unwrap();
    for (text, found) in [("absent", false), ("target", true)] {
        fs::write(root.join("a"), text).unwrap();
        let run = report(root, &["run", "length.kaji", "--file", "a"], 0);
        assert_eq!(run["result"]["Ok"], serde_json::json!([found, !found]));
        assert_eq!(run["calls"], 1);
    }
}

#[test]
fn invalid_ordering_and_ordinary_zero_fail_before_opening_the_grant() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("denied")).unwrap();
    for (expr, code) in [
        ("true >= false", "T002"),
        (r#""a" < "b""#, "T002"),
        ("hit > 1", "T002"),
        ("0", "T008"),
        ("kaji.read(hit, 0).await?", "T008"),
    ] {
        let source = format!(r#"{{ let hit = kaji.grep("target").await?; Ok({expr}) }}"#);
        fs::write(root.join("invalid.kaji"), source).unwrap();
        let out = invoke(root, &["run", "invalid.kaji", "--file", "denied"], 1);
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains(&format!("{code} at bytes")),
            "{expr}: {error}"
        );
    }
}

#[test]
fn indexed_matches_read_only_the_second_granted_hit_when_present() {
    use kaji_runtime::actions::Inspector;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("hidden"), "target UNGRANTED").unwrap();
    let source = r#"{
        let hits = kaji.grep_all("target").await?;
        if let Some(hit) = hits.into_iter().nth(1) {
            Ok(Some(kaji.read(hit, 1).await?))
        } else { Ok(None) }
    }"#;
    fs::write(root.join("second.kaji"), source).unwrap();
    let check = report(root, &["check", "second.kaji"], 0);
    assert_eq!(check["profile"], "IndexedV1");
    assert_eq!(check["bounds"]["calls"], 2);
    let args = ["run", "second.kaji", "--file", "a"];
    for text in ["no matches", "first target\n"] {
        fs::write(root.join("a"), text).unwrap();
        let run = report(root, &args, 0);
        assert_eq!(run["result"], json!({"Ok": null}));
        assert_eq!(run["calls"], 1);
    }

    fs::write(
        root.join("a"),
        "first target\ngap\nsecond target\nlast target\n",
    )
    .unwrap();
    let mut direct = Inspector::open(root, vec!["a".into()]).unwrap();
    let hits = direct.execute("grep", r#"{"query":"target"}"#).unwrap();
    let read = json!({"handle":hits.items[1].handle,"count":1});
    let page = direct.execute("read", &read.to_string()).unwrap();
    let run = report(root, &args, 0);
    let selected = &run["result"]["Ok"];
    assert_eq!(selected, &run["evidence"][1]);
    assert_eq!(selected["text"], page.text.unwrap());
    assert_eq!(selected["items"][0]["line"], page.items[0].line);
    assert_eq!(run["calls"], direct.calls());
}

#[test]
fn borrowed_lookup_keeps_the_hit_available_for_an_owned_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("peek.kaji"),
        r#"{
        let hits = kaji.grep_all("target").await?;
        let line = match hits.get(0) {
            Some(hit) => Some(hit.line),
            None => None,
        };
        if let Some(hit) = hits.into_iter().nth(0) {
            Ok((line, Some(kaji.read(hit, 1).await?)))
        } else { Ok((line, None)) }
    }"#,
    )
    .unwrap();
    let check = report(root, &["check", "peek.kaji"], 0);
    assert_eq!(check["profile"], "BorrowedV1");
    let args = ["run", "peek.kaji", "--file", "a"];
    fs::write(root.join("a"), "first\ntarget\n").unwrap();
    let run = report(root, &args, 0);
    assert_eq!(run["calls"], 2);
    assert_eq!(run["result"]["Ok"][0], 2);
    assert_eq!(run["result"]["Ok"][1], run["evidence"][1]);
    fs::write(root.join("a"), "absent\n").unwrap();
    let miss = report(root, &args, 0);
    assert_eq!(miss["calls"], 1);
    assert_eq!(miss["result"]["Ok"], serde_json::json!([null, null]));
}

#[test]
fn scoped_match_lists_distinguish_empty_ambiguous_and_incomplete_searches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("b"), "target\n").unwrap();
    let path = root.join("matches.kaji");
    fs::write(&path,r#"{ let f=kaji.file("a").await?; let hits=kaji.grep_all_in(f,"target").await?; Ok(hits.len()) }"#).unwrap();
    let args = ["run", "matches.kaji", "--file", "a", "--file", "b"];
    for n in [0, 1, 8, 9, 32, 33] {
        fs::write(root.join("a"), format!("header\n{}", "target\n".repeat(n))).unwrap();
        let run = report(root, &args, i32::from(n > 8));
        assert_eq!(run["calls"], 2);
        match n {
            0..=8 => assert_eq!(run["result"]["Ok"], n),
            9..=32 => assert_eq!(run["result"]["Err"], "match_limit"),
            _ => assert_eq!(run["result"]["Err"], "incomplete_search"),
        }
    }
    fs::write(root.join("a"), "target\ntarget\n").unwrap();
    for name in ["grep", "lookup"] {
        fs::write(&path, format!(r#"{{ Ok(kaji.{name}("target").await?) }}"#)).unwrap();
        assert_eq!(report(root, &args, 1)["result"]["Err"], "ambiguous_hit");
    }
}

#[test]
fn guest_listing_projects_only_immediate_granted_names_under_the_selected_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src/sub")).unwrap();
    fs::create_dir(root.join("src2")).unwrap();
    for path in [
        "alpha",
        "src/one",
        "src/sub/x",
        "src/sub/y",
        "src2/out",
        "src/UNGRANTED",
    ] {
        fs::write(root.join(path), "UNGRANTED").unwrap();
    }
    fs::write(
        root.join("list.kaji"),
        r#"{
        let all=kaji.ls(".").await?;
        let src=kaji.ls("src").await?;
        let miss=kaji.ls("missing").await?;
        Ok((all,(src,miss)))
    }"#,
    )
    .unwrap();
    let check = report(root, &["check", "list.kaji"], 0);
    assert_eq!(check["profile"], "ListingV1");
    assert_eq!(check["operations"], serde_json::json!(["ls"]));
    let run = report(
        root,
        &[
            "run",
            "list.kaji",
            "--file",
            "src/sub/y",
            "--file",
            "src/one",
            "--file",
            "src2/out",
            "--file",
            "src/sub/x",
            "--file",
            "alpha",
        ],
        0,
    );
    assert_eq!(run["calls"], 3);
    assert_eq!(
        run["result"]["Ok"],
        serde_json::json!([["alpha", "src/", "src2/"], [["one", "sub/"], []]])
    );
    assert_eq!(run["evidence"][1]["items"].as_array().unwrap().len(), 3);
    assert!(
        run["evidence"][1]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["path"].as_str().unwrap().starts_with("src/"))
    );
}

#[test]
fn bounded_find_returns_all_thirty_two_handles_in_one_call() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let files: Vec<_> = (0..32).map(|i| format!("{i:02}.rs")).collect();
    let mut args = vec!["run", "files.kaji"];
    for path in files.iter().rev() {
        fs::write(root.join(path), "UNGRANTED").unwrap();
        args.extend(["--file", path]);
    }
    fs::write(root.join("private.rs"), "UNGRANTED").unwrap();
    fs::write(
        root.join("files.kaji"),
        r#"{ Ok(kaji.find("*.rs", 32).await?) }"#,
    )
    .unwrap();
    let check = report(root, &["check", "files.kaji"], 0);
    assert_eq!(check["profile"], "BoundedFindV1");
    assert_eq!(check["operations"], serde_json::json!(["find"]));
    let run = report(root, &args, 0);
    assert_eq!(run["calls"], 1);
    let items = run["result"]["Ok"].as_array().unwrap();
    assert_eq!(items.len(), files.len());
    for (item, path) in items.iter().zip(files) {
        assert_eq!(item["path"], path);
        assert!(!item["handle"].as_str().unwrap().is_empty());
    }
}

#[test]
fn listing_accepts_thirty_two_grants_without_issuing_file_handles_to_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let list = root.join("list.kaji");
    let files: Vec<_> = (0..32).map(|i| format!("file-{i:02}")).collect();
    let mut args = vec!["run", "list.kaji"];
    for file in files.iter().rev() {
        fs::write(root.join(file), "UNGRANTED").unwrap();
        args.extend(["--file", file.as_str()]);
    }
    fs::write(&list, r#"{ Ok(kaji.ls(".").await?) }"#).unwrap();
    let run = report(root, &args, 0);
    assert_eq!(run["result"]["Ok"], serde_json::json!(files));
    assert_eq!(run["calls"], 1);
    fs::write(
        &list,
        r#"{ for name in kaji.ls(".").await? { let page=kaji.read(name,1).await?; } Ok(1) }"#,
    )
    .unwrap();
    assert!(invoke(root, &["check", "list.kaji"], 1).stdout.is_empty());
    for path in [
        "/tmp",
        "..",
        "a/../b",
        "src/",
        "src/*",
        "src//nested",
        "./src",
        &"a".repeat(126),
    ] {
        fs::write(&list, format!(r#"{{ Ok(kaji.ls("{path}").await?) }}"#)).unwrap();
        let fail = invoke(root, &["check", "list.kaji"], 1);
        assert!(String::from_utf8_lossy(&fail.stderr).contains("T009"));
    }
}

fn with_payloads(root: &Path, args: &[&str], raw: &str, status: i32) -> Output {
    let input = root.join("payloads.json");
    fs::write(&input, raw).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .current_dir(root)
        .arg("program")
        .args(args)
        .stdin(fs::File::open(input).unwrap())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(status), "{output:?}");
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("UNGRANTED"));
    }
    output
}

#[test]
fn saved_payloads_bind_all_values_before_any_file_access() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source =
        r#"{let f = kaji.file(kaji.payload("file")).await?; Ok(kaji.read_at(f, 1, 1).await?)}"#;
    fs::write(root.join("probe"), source).unwrap();
    let args = ["check", "probe", "--payloads-stdin"];
    let raw = r#"{"file":"a","other":"UNGRANTED"}"#;
    let output = with_payloads(root, &args, raw, 0);
    let checked: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(checked["profile"], "InputsV1");
    assert_eq!(
        checked["operations"],
        serde_json::json!(["file", "read_at"])
    );
    let run = [
        "run",
        "probe",
        "--payloads-stdin",
        "--expect-image",
        checked["image"].as_str().unwrap(),
        "--file",
        "a",
    ];
    for changed in [
        r#"{"file":"b","other":"UNGRANTED"}"#,
        r#"{"file":"a","other":"different"}"#,
    ] {
        let out = with_payloads(root, &run, changed, 1);
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("image_mismatch"));
    }
    fs::write(root.join("a"), "right\n").unwrap();
    fs::write(root.join("b"), "UNGRANTED\n").unwrap();
    let out = with_payloads(root, &run, r#"{"other":"UNGRANTED","file":"a"}"#, 0);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["calls"], 2);
    assert_eq!(result["result"]["Ok"]["text"], "right\n");
    let out = with_payloads(
        root,
        &["run", "probe", "--payloads-stdin", "--file", "a"],
        r#"{"file":"b"}"#,
        1,
    );
    let denied: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(denied["result"]["Err"].is_string());
}

#[test]
fn saved_payloads_reject_ambiguous_input_and_treat_code_as_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("text"), r#"{Ok(kaji.payload("message"))}"#).unwrap();
    fs::write(root.join("a"), "UNGRANTED").unwrap();
    let run = ["run", "text", "--payloads-stdin", "--file", "a"];
    for raw in [
        r#"{"message":"a","m\u0065ssage":"UNGRANTED"}"#,
        r#"{"message":[1]}"#,
        r#"{"message":null}"#,
        r#"{"message":"x"}{}"#,
        r#"{"bad name":"UNGRANTED"}"#,
        "{}",
        "[]",
        &serde_json::json!({"message":"x".repeat(8193)}).to_string(),
        &format!("{}{}", r#"{"message":"x"}"#, " ".repeat(65536)),
    ] {
        let out = with_payloads(root, &run, raw, 1);
        assert!(out.stdout.is_empty());
    }
    let text = " \"; kaji.read(kaji.file(\"a\").await?,1).await?\n";
    let payload = serde_json::json!({"message":text});
    let out = with_payloads(root, &run, &payload.to_string(), 0);
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["result"]["Ok"], text);
    assert_eq!(result["calls"], 0);
}

#[test]
fn bounded_fold_passes_only_the_last_hit_or_the_fallback_to_read() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("fold.kaji"),
        r#"{
        let hits = kaji.grep_all("candidate").await?;
        let first = kaji.grep("fallback").await?;
        let selected = hits.into_iter().fold(first, |_, hit| hit);
        Ok(kaji.read(selected, 1).await?)
    }"#,
    )
    .unwrap();
    let check = report(root, &["check", "fold.kaji"], 0);
    assert_eq!(check["profile"], "FoldsV1");
    assert_eq!(check["bounds"]["calls"], 3);
    for (body, expected) in [
        ("fallback\n", "fallback\n"),
        (
            "candidate first\nfallback\ncandidate last\n",
            "candidate last\n",
        ),
    ] {
        fs::write(root.join("input"), body).unwrap();
        let run = report(root, &["run", "fold.kaji", "--file", "input"], 0);
        assert_eq!(run["calls"], 3);
        assert_eq!(run["result"]["Ok"]["text"], expected);
    }
}
