#![cfg(target_os = "linux")]
use super::*;
use crate::session::{Change, Response, Status};
use std::{cell::RefCell, fs, time::Duration};

const QUESTION: &str = "Does rejects_extra_arguments check stderr or only the exit code?";
const MARKER: &str = "PRIVATE_UNRELATED_LINE";
const CLI: &str = include_str!("../../../../apps/cli/tests/cli.rs");
const QUERY: &str = r#"{"query":"fn rejects_extra_arguments"}"#;

// Tokio's current-thread test runtime sends on the same thread as the test.
// Only tests opting into capture retain request bytes.
thread_local! {
    pub(super) static SENT: RefCell<Option<Vec<Vec<u8>>>> = const {RefCell::new(None)};
}
pub(super) fn sent(input: &[u8]) {
    SENT.with_borrow_mut(|trace| {
        if let Some(trace) = trace {
            trace.push(input.to_vec())
        }
    });
}

fn response(text: &str, calls: &[(&str, &str, &str)]) -> Response {
    Response {
        text: text.into(),
        calls: calls
            .iter()
            .map(|&(id, name, args)| (id.into(), name.into(), args.into()))
            .collect(),
        usage: Some((50, 10)),
        interrupted: false,
    }
}

async fn run(
    files: &[(&str, &str)],
    question: &str,
    responses: Vec<Response>,
) -> (Snapshot, crate::journal::Turn, Vec<Vec<u8>>) {
    let root = tempfile::tempdir().unwrap();
    let mut allowed = Vec::new();
    for &(file, contents) in files {
        let path = root.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
        allowed.push(file.into());
    }
    let session = Session::recorded(root.path().into(), allowed, responses, None)
        .await
        .unwrap();
    let client = session.client.clone();
    let mut previews = client.previews();
    let mut events = client.subscribe(None);
    SENT.set(Some(vec![]));
    client
        .submit(
            CommandId(1),
            Command::Ask {
                text: question.into(),
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = events.next().await.unwrap().unwrap();
            if matches!(
                event.change,
                Change::Answer { .. } | Change::Failed { .. } | Change::ReconciliationRequired
            ) {
                break;
            }
        }
    })
    .await
    .expect("owner did not settle");
    session.shutdown().await.unwrap();
    let sent = SENT.take().unwrap();
    let snapshot = client.snapshot().await.unwrap();
    let turn = (*client.view.borrow().turn).clone();
    assert_eq!(turn.attempts, sent.len());
    let prepared: Vec<_> = snapshot
        .recent
        .iter()
        .filter_map(|event| match &event.change {
            Change::Prepared { bytes, digest } => Some((*bytes, digest.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(prepared.len(), sent.len());
    for ((size, digest), input) in prepared.into_iter().zip(&sent) {
        assert_eq!(size, input.len());
        assert!(size <= 6912);
        assert_eq!(digest, blake3::hash(input).to_hex().as_str());
        assert!(!str::from_utf8(input).unwrap().contains(MARKER));
    }
    assert!(!serde_json::to_string(&turn).unwrap().contains(MARKER));
    let mut text = String::new();
    while let Some(preview) = previews.next().await.unwrap() {
        assert!(preview.attempt > 0 && preview.attempt <= sent.len() as u64);
        text.push_str(&preview.text);
    }
    assert!(!text.contains(MARKER));
    if let Change::Answer { text: answer, .. } = &snapshot.recent.last().unwrap().change {
        assert_eq!(&text, answer);
    }
    (snapshot, turn, sent)
}

fn citations(snapshot: &Snapshot, reads: usize) {
    let ids: Vec<_> = snapshot
        .recent
        .iter()
        .filter_map(|event| match event.change {
            Change::ToolSettled { evidence } => Some(evidence),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), reads * 2);
    let Change::Answer { cites, .. } = &snapshot.recent.last().unwrap().change else {
        panic!("{snapshot:?}")
    };
    let mut settlements = cites.clone();
    settlements.sort_by_key(|id| id.0);
    assert_eq!(settlements, &ids[reads..]);
    let mut issued = Vec::new();
    for (index, event) in snapshot.recent.iter().enumerate() {
        if let Change::Source { evidence, .. } = event.change {
            let settled = &snapshot.recent[index - 1];
            assert_eq!(settled.change, Change::ToolSettled { evidence });
            assert_eq!(settled.revision, event.revision);
            assert_ne!(settled.cursor, event.cursor);
            issued.push(evidence);
        }
    }
    assert_eq!(issued, settlements);
}

#[cfg(feature = "profiles")]
#[tokio::test]
async fn a_hundred_user_only_skills_add_no_bytes_to_the_recorded_model_request() {
    use crate::skills::{Catalog, Invoker};

    let dir = tempfile::tempdir().unwrap();
    let roots = [("local", dir.path())];
    let prompt = || {
        Catalog::discover(&roots)
            .unwrap()
            .view(Invoker::Model)
            .prompt(2048)
            .unwrap()
    };
    let capture = |context: String| async move {
        let (_, _, sent) = run(
            &[("tests/cli.rs", CLI)],
            &format!("{context}{QUESTION}"),
            vec![response("done", &[])],
        )
        .await;
        assert_eq!(sent.len(), 1);
        sent
    };
    let empty = capture(prompt()).await;
    for n in 0..100 {
        let name = format!("guide-{n}");
        let path = dir.path().join(&name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("SKILL.md"), format!(
            "---\nname: {name}\ndescription: {MARKER}\ndisable-model-invocation: true\n---\n{MARKER}"
        )).unwrap();
    }
    assert_eq!(
        Catalog::discover(&roots)
            .unwrap()
            .view(Invoker::Operator)
            .entries()
            .count(),
        100
    );
    let private = prompt();
    assert!(private.is_empty());
    assert_eq!(capture(private).await, empty);
    fs::write(
        dir.path().join("guide-0/SKILL.md"),
        "---\nname: guide-0\ndescription: Public guide\n---\nBody",
    )
    .unwrap();
    let visible = capture(prompt()).await;
    assert!(
        str::from_utf8(&visible[0])
            .unwrap()
            .contains("local/guide-0")
    );
    assert!(visible[0].len() > empty[0].len());
}

#[tokio::test]
async fn dependent_read_uses_three_bounded_requests_and_two_operations() {
    let source = format!("{CLI}\n// {MARKER}\n");
    let (snapshot, turn, sent) = run(
        &[("tests/cli.rs", &source)],
        QUESTION,
        vec![
            response("", &[("find-test", "grep", QUERY)]),
            response("", &[("body", "read", r#"{"handle":"$last","count":3}"#)]),
            response(
                "The test checks exit code 2 only. It does not assert stderr.",
                &[],
            ),
        ],
    )
    .await;
    assert_eq!(sent.len(), 3);
    citations(&snapshot, 1);
    let pages: Vec<_> = turn.pages().collect();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].items[0].line, pages[1].items[0].line);
    assert_eq!(
        pages[1].text.as_deref(),
        Some(
            "fn rejects_extra_arguments() {\n    assert_eq!(kaji(&[\"--help\", \"extra\"]).status.code(), Some(2));\n}\n"
        )
    );
    for (i, input) in sent.iter().enumerate() {
        let request: serde_json::Value = serde_json::from_slice(input).unwrap();
        assert_eq!(request["tools"].as_array().unwrap().len(), 3);
        let tools: Vec<_> = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "tool")
            .collect();
        assert_eq!(tools.len(), i);
        for (tool, page) in tools.iter().zip(&pages) {
            assert_eq!(tool["content"], serde_json::to_string(page).unwrap());
        }
    }
    println!(
        "dependent read sends={} tools={} rendered bytes={:?}",
        sent.len(),
        pages.len(),
        sent.iter().map(Vec::len).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn source_events_preserve_utf8_offsets_without_disclosing_text() {
    let body = "π
line one
line two";
    let (snapshot, turn, _) = run(
        &[("src/unicode.rs", body)],
        "Read the last two lines",
        vec![
            response("", &[("hit", "grep", r#"{"query":"line one"}"#)]),
            response(
                "",
                &[("excerpt", "read", r#"{"handle":"$last","count":2}"#)],
            ),
            response("Two lines found.", &[]),
        ],
    )
    .await;
    citations(&snapshot, 1);
    let page = turn.pages().last().unwrap();
    let span = &page.items[0];
    let source = snapshot
        .recent
        .iter()
        .find(|row| matches!(row.change, Change::Source { .. }))
        .unwrap();
    assert_eq!(
        source.change,
        Change::Source {
            evidence: turn.citations()[0],
            path: "src/unicode.rs".into(),
            first: 2,
            last: 3,
            start: "π
"
            .len(),
            end: body.len(),
            revision: span.revision.clone(),
        }
    );
    let rendered = serde_json::to_string(source).unwrap();
    assert!(!rendered.contains("line one"));
    assert!(!rendered.contains(&span.handle));
}

#[tokio::test]
async fn shuffled_files_yield_two_ordered_citations() {
    let branch = include_str!("../../../../tests/fixtures/inspect/repo/src/main.rs");
    let test = include_str!("../../../../tests/fixtures/inspect/repo/tests/cli.rs");
    let (snapshot, turn, sent) = run(
        &[("z/branch.rs", branch), ("a/cover.rs", test)],
        "Where does this CLI reject extra arguments, and which test covers it?",
        vec![
            response(
                "",
                &[
                    (
                        "branch",
                        "grep",
                        r#"{"query":"eprintln!(\"Invalid arguments."}"#,
                    ),
                    ("test", "grep", QUERY),
                ],
            ),
            response(
                "",
                &[
                    ("branch-body", "read", r#"{"handle":"$hit:0","count":2}"#),
                    ("test-body", "read", r#"{"handle":"$hit:1","count":3}"#),
                ],
            ),
            response(
                "The wildcard arm exits with code 2, covered by rejects_extra_arguments.",
                &[],
            ),
        ],
    )
    .await;
    assert_eq!(sent.len(), 3);
    citations(&snapshot, 2);
    let pages: Vec<_> = turn.pages().collect();
    for (i, (path, needle)) in [
        ("z/branch.rs", "ExitCode::from(2)"),
        ("a/cover.rs", "Some(2)"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(pages[i + 2].items[0].path, path);
        assert!(snapshot.recent.iter().any(|event| matches!(
            &event.change, Change::Source { evidence, path: file, .. }
            if *evidence == turn.citations()[i] && file == path
        )));
        assert_eq!(pages[i + 2].items[0].line, pages[i].items[0].line);
        assert!(pages[i + 2].text.as_ref().unwrap().contains(needle));
    }
}

#[tokio::test]
async fn rejected_turns_never_dispatch_even_a_valid_sibling() {
    let good = ("valid", "grep", QUERY);
    let bad = ("invalid", "grep", r#"{"query":"one","query":"two"}"#);
    let mut interrupted = response("looking", &[good]);
    interrupted.interrupted = true;
    for (question, reply, error, sends) in [
        (
            QUESTION.to_string(),
            response("", &[good, bad]),
            Some("invalid_call"),
            1,
        ),
        (
            QUESTION.to_string(),
            response("", &[good, ("glob", "find", r#"{"glob":"["}"#)]),
            Some("invalid_call"),
            1,
        ),
        (
            QUESTION.to_string(),
            response(
                "",
                &[
                    good,
                    ("read", "read", r#"{"handle":"not-issued","count":1}"#),
                ],
            ),
            Some("invalid_call"),
            1,
        ),
        (
            QUESTION.to_string(),
            response(
                "",
                &[good, ("grep", "grep", r#"{"query":"a","after":"foreign"}"#)],
            ),
            Some("invalid_call"),
            1,
        ),
        (QUESTION.to_string(), interrupted, None, 1),
        (
            "x".repeat(7200),
            response("", &[good]),
            Some("context_limit"),
            0,
        ),
    ] {
        let (snapshot, turn, sent) = run(&[("tests/cli.rs", CLI)], &question, vec![reply]).await;
        assert_eq!(sent.len(), sends);
        let usage = snapshot
            .recent
            .iter()
            .filter_map(|event| match event.change {
                Change::Usage { input, output, .. } => Some((input, output)),
                _ => None,
            });
        assert!(usage.eq(std::iter::repeat_n((50, 10), sends)));
        assert!(turn.batches.is_empty());
        assert_eq!(turn.ledger, crate::actions::Ledger::default());
        assert!(!snapshot.recent.iter().any(|event| matches!(
            event.change,
            Change::CallsAccepted { .. } | Change::ToolSettled { .. } | Change::Answer { .. }
        )));
        match error {
            Some(code) => {
                assert!(matches!(snapshot.status, Status::Held(_)));
                assert_eq!(
                    snapshot.recent.last().unwrap().change,
                    Change::Failed { code: code.into() }
                );
            }
            None => {
                assert!(matches!(snapshot.status, Status::Uncertain(_)));
                assert_eq!(
                    snapshot.recent.last().unwrap().change,
                    Change::ReconciliationRequired
                );
            }
        }
    }
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn compiler_diagnostic_is_a_committed_rejection_before_any_tool() {
    let source = r#"{ let hit = if true { kaji.grep("a").await? } else { false }; Ok(kaji.read(hit, 1).await?) }"#;
    let raw = serde_json::json!({"source":source}).to_string();
    let reply = response("", &[("bad", "fabric_exec", &raw)]);
    let (snapshot, turn, _) = run(&[("main.rs", "a")], QUESTION, vec![reply]).await;
    assert!(turn.batches.is_empty());
    assert_eq!(turn.ledger, crate::actions::Ledger::default());
    let error = snapshot
        .recent
        .iter()
        .find_map(|event| match &event.change {
            Change::GuestRejected(d) => Some(d),
            _ => None,
        })
        .unwrap();
    assert_eq!(error.code, "T002");
    assert!(!source[error.start..error.end].is_empty());
    assert!(!error.expected.is_empty() && !error.hint.is_empty());
    assert!(snapshot.recent.iter().any(|e| matches!(
        e.change,
        Change::Usage {
            input: 50,
            output: 10,
            cache: None
        }
    )));
    assert!(matches!(snapshot.status, Status::Held(_)));
}

#[tokio::test]
async fn correction_requires_new_calls_and_closes_every_rejected_sibling() {
    let bad = response(
        "",
        &[
            ("unused", "grep", QUERY),
            (
                "invalid",
                "read",
                r#"{"handle":"tests/cli.rs","line":1,"count":2}"#,
            ),
        ],
    );
    let (snapshot, turn, sent) = run(
        &[("tests/cli.rs", CLI)],
        QUESTION,
        vec![
            bad,
            response("", &[("lookup", "grep", QUERY)]),
            response(
                "",
                &[("excerpt", "read", r#"{"handle":"$last","count":3}"#)],
            ),
            response("It checks only code 2.", &[]),
        ],
    )
    .await;
    citations(&snapshot, 1);
    assert_eq!(sent.len(), 4);
    assert_eq!(turn.repairs_left(), 1);
    assert_eq!(turn.pages().count(), 2);
    let request: serde_json::Value = serde_json::from_slice(&sent[1]).unwrap();
    let messages = request["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 5);
    for (i, id) in ["unused", "invalid"].iter().enumerate() {
        assert_eq!(messages[3 + i]["tool_call_id"], *id);
        assert_eq!(messages[3 + i]["content"], crate::context::DIRECT_REJECTION);
    }
    assert!(snapshot.recent.iter().any(|e| matches!(
        e.change,
        Change::BatchRejected {
            count: 2,
            remaining: 1
        }
    )));
}

#[tokio::test]
async fn correction_limit_stops_repeated_bad_references_and_malformed_streams_stop_immediately() {
    let bad = response("", &[("bad", "read", r#"{"handle":"unissued","count":1}"#)]);
    let malformed = response(
        "",
        &[("bad", "read", r#"{"handle":"a","handle":"b","count":1}"#)],
    );
    for (first, attempts) in [(bad.clone(), 3), (malformed, 1)] {
        let (snapshot, turn, sent) = run(
            &[("tests/cli.rs", CLI)],
            QUESTION,
            vec![first, bad.clone(), bad.clone(), response("unused", &[])],
        )
        .await;
        assert_eq!(sent.len(), attempts);
        assert_eq!(turn.ledger, crate::actions::Ledger::default());
        assert_eq!(turn.pages().count(), 0);
        assert_eq!(turn.batches.len(), attempts - 1);
        assert!(matches!(
            snapshot.recent.last().unwrap().change,
            Change::Failed { .. }
        ));
    }
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn correction_recompiles_fresh_rust_and_preserves_the_rejected_source() {
    let bad =
        r#"{ let f = kaji.file("tests/cli.rs").await?; Ok(vec![kaji.read_at(f, 1, 2).await?]) }"#;
    let bang = bad.find('!').unwrap();
    check_guest_correction(bad, "S001", bang..bang + 1).await;
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn correction_points_to_the_second_consumed_handle_in_utf8_bytes() {
    let prefix = concat!(
        "// 🦀 cafe\u{301}\r\n\tlet h = kaji.grep(\"a\").await?;\r\n",
        "let _a = kaji.join2(\r\n\tkaji.read(h,1),\r\n\tkaji.read(",
    );
    let bad = format!("{prefix}h,1)).await?; Ok(true)");
    check_guest_correction(&bad, "T004", prefix.len()..prefix.len() + 1).await;
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn correction_points_to_eof_after_a_truncated_bare_body() {
    let bad = "// 🦀\r\n\tlet f = kaji.file(\"tests/cli.rs\").await?;\r\nlet x = ";
    check_guest_correction(bad, "P001", bad.len()..bad.len()).await;
}

#[cfg(feature = "guest")]
async fn check_guest_correction(bad: &str, code: &str, range: std::ops::Range<usize>) {
    let call = |id, source: &str| {
        response(
            "",
            &[(
                id,
                "fabric_exec",
                &serde_json::json!({"source":source}).to_string(),
            )],
        )
    };
    let good = r#"{ let f = kaji.file("tests/cli.rs").await?; Ok(kaji.read_at(f, 1, 2).await?) }"#;
    let (snapshot, turn, sent) = run(
        &[("tests/cli.rs", CLI)],
        QUESTION,
        vec![
            call("bad", bad),
            call("new", good),
            response("Here are the two lines.", &[]),
        ],
    )
    .await;
    assert_eq!(sent.len(), 3);
    assert_eq!(turn.pages().count(), 2);
    assert_eq!(serde_json::to_value(&turn.ledger).unwrap()["calls"], 2);
    assert_eq!(turn.repairs_left(), 1);
    let rejected = snapshot
        .recent
        .iter()
        .position(|event| {
            matches!(
                &event.change,
                Change::GuestRejected(d) if d.code == code && (d.start..d.end) == range
            )
        })
        .unwrap();
    assert!(!snapshot.recent[..rejected].iter().any(|event| matches!(
        event.change,
        Change::GuestWaiting { .. } | Change::GuestSettled { .. }
    )));
    let wire: serde_json::Value = serde_json::from_slice(&sent[1]).unwrap();
    let original: serde_json::Value = serde_json::from_str(
        wire["messages"][2]["tool_calls"][0]["function"]["arguments"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(original["source"], bad);
    assert_eq!(wire["messages"][3]["tool_call_id"], "bad");
    let feedback: serde_json::Value =
        serde_json::from_str(wire["messages"][3]["content"].as_str().unwrap()).unwrap();
    let error = feedback["Err"].as_str().unwrap();
    assert!(
        error.starts_with(&format!("No calls ran. {code} at bytes {range:?} ")),
        "{error}"
    );
    assert!(matches!(
        snapshot.recent.last().unwrap().change,
        Change::Answer { .. }
    ));
}

#[tokio::test]
async fn last_request_preserves_call_and_result_for_an_answer_without_more_tools() {
    let (_, mut turn, _) = run(
        &[("tests/cli.rs", CLI)],
        QUESTION,
        vec![
            response("", &[("lookup", "grep", QUERY)]),
            response(
                "",
                &[("excerpt", "read", r#"{"handle":"$last","count":3}"#)],
            ),
            response("Exit code only.", &[]),
        ],
    )
    .await;
    let project = |turn: &crate::journal::Turn| {
        let input = crate::context::for_turn(
            (SessionId(1), crate::session::TurnId(1)),
            turn,
            QUESTION,
            false,
            6912,
            None,
            &Default::default(),
        )
        .unwrap();
        serde_json::from_slice::<serde_json::Value>(&input.input).unwrap()
    };
    let normal = project(&turn);
    assert_eq!(normal["tools"].as_array().unwrap().len(), 3);
    turn.attempts = 7;
    let final_request = project(&turn);
    assert_eq!(final_request["tools"], serde_json::json!([]));
    assert_eq!(
        &normal["messages"].as_array().unwrap()[1..],
        &final_request["messages"].as_array().unwrap()[1..]
    );
    let bad = response(
        "",
        &[("missing", "read", r#"{"handle":"invalid","count":1}"#)],
    );
    let (snap, turn, _) = run(
        &[("tests/cli.rs", CLI)],
        QUESTION,
        vec![bad, response("I read the file.", &[])],
    )
    .await;
    assert!(
        matches!(&snap.recent.last().unwrap().change, Change::Failed{code} if code=="invalid_call")
    );
    assert_eq!(turn.pages().count(), 0);
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn terminal_rejection_precedes_correction_in_either_sibling_order() {
    let bad = r#"{"source":"{ Ok(vec![1]) }"}"#;
    let cycle = r#"{"source":"{ fn f()->u64 {g()} fn g()->u64 {f()} Ok(1) }"}"#;
    for (a, b) in [(bad, cycle), (cycle, bad)] {
        let batch = response("", &[("a", "fabric_exec", a), ("b", "fabric_exec", b)]);
        let (snapshot, turn, sent) = run(
            &[("main.rs", "a")],
            QUESTION,
            vec![batch, response("unused", &[])],
        )
        .await;
        assert_eq!(sent.len(), 1);
        assert_eq!(turn.repairs_left(), 2);
        assert!(turn.batches.is_empty());
        assert_eq!(turn.ledger, crate::actions::Ledger::default());
        assert!(
            snapshot
                .recent
                .iter()
                .any(|e| matches!(&e.change, Change::GuestRejected(d) if d.code == "N003"))
        );
        assert!(matches!(snapshot.status, Status::Held(_)));
    }
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn large_model_reads_fit_a_followup_without_shortening_issued_evidence() {
    for line in ["x".repeat(111), "π\"\\".repeat(25)] {
        let content = format!("{line}\n").repeat(64);
        let args = serde_json::json!({"source":r#"let f = kaji.file("rows.rs").await?; Ok(kaji.read_at(f, 1, 64).await?)"#}).to_string();
        for mut replies in [
            vec![
                response("", &[("file", "find", r#"{"glob":"rows.rs"}"#)]),
                response("", &[("lines", "read", r#"{"handle":"$last","count":64}"#)]),
            ],
            vec![response("", &[("lines", "fabric_exec", &args)])],
        ] {
            replies.push(response("Partial excerpt.", &[]));
            let attempts = replies.len();
            let (snapshot, turn, sent) =
                run(&[("rows.rs", &content)], "Read the first rows.", replies).await;
            assert_eq!(sent.len(), attempts);
            citations(&snapshot, 1);
            let page = turn.pages().last().unwrap();
            let text = page.text.as_deref().unwrap();
            assert!(content.starts_with(text) && text.ends_with('\n'));
            assert!(!page.complete && page.next.is_some());
            assert_eq!(page.items[0].end, text.len());
            let input = sent.last().unwrap();
            assert!(input.len() <= 6400);
            let view: serde_json::Value = serde_json::from_slice(input).unwrap();
            let raw = view["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap();
            let result: serde_json::Value = serde_json::from_str(raw).unwrap();
            assert_eq!(
                result.get("Ok").unwrap_or(&result),
                &serde_json::to_value(page).unwrap()
            );
        }
    }
}
