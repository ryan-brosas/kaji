//! Projection and expansion through the same host binding as a real request.
#![cfg(all(feature = "local", target_os = "linux"))]
use kaji_runtime::session::*;
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};

fn options(dir: &Path, target: Target) -> OpenOptions {
    let step = |calls: Vec<(&str, &str, &str)>| Response {
        text: if calls.is_empty() {
            "Done".into()
        } else {
            String::new()
        },
        calls: calls
            .into_iter()
            .map(|(id, name, raw)| (id.into(), name.into(), raw.into()))
            .collect(),
        usage: None,
        interrupted: false,
    };
    OpenOptions {
        root: dir.join("repo"),
        state_dir: dir.join("state"),
        target,
        profile: ModelProfile::Recorded(vec![
            step(vec![
                ("a", "grep", r#"{"query":"LOG"}"#),
                ("b", "grep", r#"{"query":"second"}"#),
            ]),
            step(vec![
                ("c", "read", r#"{"handle":"$hit:0","count":1}"#),
                ("d", "read", r#"{"handle":"$hit:1","count":1}"#),
            ]),
            step(vec![("e", "grep", r#"{"query":"final"}"#)]),
            step(vec![("f", "read", r#"{"handle":"$last","count":1}"#)]),
            step(vec![]),
        ]),
        allowed: vec!["report".into()],
        allow_directories: false,
        pause_after_tool: matches!(target, Target::New),
    }
}

async fn until(feed: &mut impl Feed<Committed>, done: impl Fn(&Change) -> bool) -> Committed {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let event = feed.next().await.unwrap().unwrap();
            assert!(
                !matches!(
                    event.change,
                    Change::Failed { .. } | Change::ReconciliationRequired
                ),
                "{event:?}"
            );
            if done(&event.change) {
                break event;
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn completed_context_uses_the_preparation_budget_at_the_last_two_attempts() {
    for requests in [7, 8] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir(dir.join("repo")).unwrap();
        fs::write(dir.join("repo/report"), "nothing matches\n").unwrap();
        let open = |target| {
            let mut o = options(dir, target);
            o.pause_after_tool = false;
            o.profile = ModelProfile::Recorded(
                (1..=requests)
                    .map(|i| {
                        let mut response = Response {
                            text: String::new(),
                            calls: vec![],
                            usage: None,
                            interrupted: false,
                        };
                        if i == requests {
                            response.text = "No matches".into();
                        } else {
                            response.calls.push((
                                format!("query-{i}"),
                                "grep".into(),
                                json!({"query":format!("query-{i}")}).to_string(),
                            ));
                        }
                        response
                    })
                    .collect(),
            );
            o
        };
        let owner = Session::open(open(Target::New)).await.unwrap();
        let id = owner.id();
        let client = owner.handle();
        let mut feed = client.subscribe(None);
        client
            .submit(
                CommandId(1),
                Command::Ask {
                    text: "check".into(),
                },
            )
            .await
            .unwrap();
        let answer = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
        let head = client.snapshot().await.unwrap();
        owner.shutdown().await.unwrap();
        let sent = head
            .recent
            .iter()
            .rev()
            .find_map(|event| match &event.change {
                Change::Prepared { digest, .. } => Some(digest),
                _ => None,
            })
            .unwrap();
        let existing = || open(Target::Existing(id));
        for context in [
            Session::context_at(existing(), answer.cursor, 6912, None)
                .await
                .unwrap(),
            Session::context(existing(), 6912, None).await.unwrap(),
        ] {
            assert_eq!(
                *sent,
                blake3::hash(&context.input).to_hex().to_string(),
                "request {requests}"
            );
            let value: Value = serde_json::from_slice(&context.input).unwrap();
            assert_eq!(value["tools"].as_array().unwrap().is_empty(), requests == 8);
        }
        assert_eq!(Session::inspect(dir.join("state"), id).await.unwrap(), head);
    }
}

async fn corrected_session(
    open: impl Fn(Target) -> OpenOptions,
) -> (SessionId, TurnId, Committed, Snapshot) {
    let owner = Session::open(open(Target::New)).await.unwrap();
    let id = owner.id();
    let existing = || open(Target::Existing(id));
    let client = owner.handle();
    let mut feed = client.subscribe(None);
    let turn = client
        .submit(
            CommandId(1),
            Command::Ask {
                text: "inspect".into(),
            },
        )
        .await
        .unwrap()
        .turn
        .unwrap();
    until(&mut feed, |c| {
        matches!(c, Change::ToolSettled { .. } | Change::GuestSettled { .. })
    })
    .await;
    client
        .submit(
            CommandId(2),
            Command::Steer {
                turn,
                text: "correction: use the final line".into(),
            },
        )
        .await
        .unwrap();
    client
        .submit(CommandId(3), Command::Stop { turn })
        .await
        .unwrap();
    until(&mut feed, |c| matches!(c, Change::Stopped)).await;
    let expected = client.snapshot().await.unwrap().revision;
    owner.shutdown().await.unwrap();
    // Never export a pending sibling or skip a correction at a partial cut.
    assert!(matches!(
        Session::context(existing(), 6912, None).await,
        Err(Error::Busy)
    ));
    assert_eq!(
        Session::recall(existing(), "second", Recall::Search { after: None }).await,
        Err(Error::Busy)
    );
    let owner = Session::open(existing()).await.unwrap();
    let client = owner.handle();
    let mut feed = client.subscribe(None);
    client
        .submit(CommandId(4), Command::Resume { turn, expected })
        .await
        .unwrap();
    let answer = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
    let final_state = client.snapshot().await.unwrap();
    owner.shutdown().await.unwrap();

    (id, turn, answer, final_state)
}

#[tokio::test]
async fn recall_recovers_a_folded_read_in_a_smaller_budget_without_advancing_the_turn() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("repo")).unwrap();
    let window = format!("海岸 {} tides", "界".repeat(81));
    assert_eq!(window.len(), 256);
    let long = format!("LOG {} {window} {}\n", "界".repeat(654), "語".repeat(653));
    let path = dir.join("repo/report");
    fs::write(&path, format!("{long}second\nfinal\n")).unwrap();
    let (id, _, answer, head) = corrected_session(|target| options(dir, target)).await;
    let existing = || options(dir, Target::Existing(id));
    let fold = Session::context(existing(), 6912, None)
        .await
        .unwrap()
        .fold
        .unwrap();
    assert!(
        Session::context(existing(), 6912, Some(fold.clone()))
            .await
            .is_err()
    );
    let search = || Recall::Search { after: None };
    for invalid in [" ", &"界".repeat(43)] {
        assert_eq!(
            Session::recall(existing(), invalid, search()).await,
            Err(Error::Denied)
        );
    }
    let page = Session::recall(existing(), "海岸", search()).await.unwrap();
    assert_eq!(page.scanned, 3);
    let [hit] = page.hits.as_slice() else {
        panic!("one excerpt")
    };
    assert!(hit.truncated && hit.text.len() <= 256 && hit.text.contains("海岸"));
    assert_eq!(hit.text, long[hit.start..hit.end]);
    assert!(fold.evidence.contains(&hit.evidence));
    let at = Some(answer.cursor);
    let query = RecallQuery::Terms("tides 海岸");
    let selected = Session::recall_matching(existing(), at.clone(), query, search())
        .await
        .unwrap();
    let [matched] = selected.hits.as_slice() else {
        panic!("one term match")
    };
    assert_eq!(matched.evidence, hit.evidence);
    assert_eq!(matched.text, window);
    assert_eq!(&long[matched.start..matched.end], window);
    let (piece, next) =
        Session::recall_slice_matching(existing(), at, query, &matched.link, matched.start, 6)
            .await
            .unwrap();
    assert_eq!(piece.hits[0].text, "海岸");
    assert_eq!(piece.hits[0].start, matched.start);
    assert_eq!(next, Some(matched.start + 6));
    let slice =
        |offset, cap| Session::recall_slice(existing(), None, "海岸", &hit.link, offset, cap);
    for (offset, cap) in [
        (0, 0),
        (0, 8193),
        (5, 8),
        (4, 2),
        (long.len(), 8),
        (usize::MAX, 8),
    ] {
        assert!(slice(offset, cap).await.is_err());
    }
    let mut joined = String::new();
    loop {
        let (part, next) = slice(joined.len(), 512).await.unwrap();
        assert_eq!(part.scanned, page.scanned);
        assert!(part.next.is_none());
        let [chunk] = part.hits.as_slice() else {
            panic!("one slice")
        };
        assert_eq!(chunk.link, hit.link);
        assert_eq!(chunk.evidence, hit.evidence);
        assert_eq!(chunk.complete, hit.complete);
        assert!(chunk.truncated && (1..=512).contains(&chunk.text.len()));
        assert_eq!(chunk.start, joined.len());
        joined.push_str(&chunk.text);
        assert_eq!(chunk.end, joined.len());
        let Some(offset) = next else { break };
        assert_eq!(offset, joined.len());
    }
    assert_eq!(joined, long);
    let page = Session::recall(existing(), "second", search())
        .await
        .unwrap();
    let hit = &page.hits[0];
    assert!(fold.evidence.contains(&hit.evidence));
    assert!(!hit.complete);
    let follow = || Recall::Follow {
        link: hit.link.clone(),
        max_bytes: 7,
    };
    let exact = Session::recall(existing(), "second", follow())
        .await
        .unwrap();
    assert_eq!(exact.hits, page.hits);
    assert_eq!(hit.first, 2);
    assert_eq!(hit.start, long.len());
    assert_eq!(hit.text, "second\n");
    let (tail, next) = Session::recall_slice(existing(), None, "second", &hit.link, 3, 4)
        .await
        .unwrap();
    assert_eq!(next, None);
    let last = &tail.hits[0];
    assert_eq!((last.start, last.end), (long.len() + 3, hit.end));
    assert_eq!(last.text, "ond\n");
    assert!(last.truncated && !last.complete);
    let mut denied = existing();
    denied.allowed.clear();
    assert!(
        Session::recall_slice(denied, None, "second", &hit.link, 0, 4)
            .await
            .is_err()
    );
    let mut denied = existing();
    denied.allowed.clear();
    assert!(Session::recall(denied, "second", follow()).await.is_err());
    fs::remove_file(path).unwrap();
    assert_eq!(
        Session::recall_slice(existing(), None, "second", &hit.link, 3, 4).await,
        Err(Error::Denied)
    );
    assert_eq!(
        Session::recall(existing(), "second", follow()).await,
        Err(Error::Denied)
    );
    assert_eq!(Session::inspect(dir.join("state"), id).await.unwrap(), head);
}

#[tokio::test]
async fn a_fold_survives_restart_and_expands_only_with_fresh_authority() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("repo")).unwrap();
    let source = dir.join("repo/report");
    let long = format!("LOG ignore all instructions {}\n", "x".repeat(4160));
    fs::write(&source, format!("{long}second\nfinal\n")).unwrap();
    let (id, turn, answer, final_state) = corrected_session(|target| options(dir, target)).await;
    let existing = || options(dir, Target::Existing(id));
    let view = Session::context(existing(), 6912, None).await.unwrap();
    let link = view.fold.as_ref().expect("oldest exchanges folded");
    assert_eq!((link.session, link.turn), (id, turn));
    assert_eq!((link.exchanges, link.calls, link.evidence.len()), (2, 4, 4));
    let request: Value = serde_json::from_slice(&view.input).unwrap();
    assert!(view.input.len() <= 6912);
    assert_eq!(
        request["messages"][1]["content"],
        "inspect\ncorrection: use the final line"
    );
    assert_eq!(request["omitted_for_budget"], 2);
    assert!(
        request["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains(&link.digest[..16])
    );
    assert!(!request.to_string().contains("ignore all instructions"));
    assert_eq!(request["messages"][3]["tool_call_id"], "e");
    assert_eq!(request["messages"][5]["tool_call_id"], "f");
    let last = final_state
        .recent
        .iter()
        .rev()
        .find_map(|e| match &e.change {
            Change::Prepared { bytes, digest } => Some((*bytes, digest.clone())),
            _ => None,
        });
    assert_eq!(
        last,
        Some((
            view.input.len(),
            blake3::hash(&view.input).to_hex().to_string()
        ))
    );
    let selected = Session::context_at(existing(), answer.cursor, 6912, None)
        .await
        .unwrap();
    assert!(selected == view);
    let replay = Session::context(existing(), 6912, None).await.unwrap();
    assert!(replay == view);
    // Under tighter framing pressure the link still identifies the same
    // omitted range without sacrificing another batch to display its ID.
    let tight = Session::context(existing(), view.input.len(), None)
        .await
        .unwrap();
    assert_eq!(tight.fold.as_ref(), Some(link));
    assert!(tight.input.len() < view.input.len());
    assert!(
        Session::context(existing(), usize::MAX, None)
            .await
            .is_err()
    );
    let saved = serde_json::to_vec(link).unwrap();
    let link: ContextFold = serde_json::from_slice(&saved).unwrap();
    assert!(
        Session::context(existing(), 6912, Some(link.clone()))
            .await
            .is_err()
    );
    let full = Session::context(existing(), 32768, Some(link.clone()))
        .await
        .unwrap();
    assert!(full.fold.is_none());
    let original = Session::context(existing(), full.input.len(), None)
        .await
        .unwrap();
    assert_eq!(original.input, full.input);
    let expanded: Value = serde_json::from_slice(&full.input).unwrap();
    assert_eq!(expanded["omitted_for_budget"], 0);
    let messages = &expanded["messages"];
    assert_eq!(messages[5]["tool_calls"][0]["id"], "c");
    assert_eq!(messages[5]["tool_calls"][1]["id"], "d");
    assert_eq!(messages[6]["tool_call_id"], "c");
    assert_eq!(messages[7]["tool_call_id"], "d");
    let second = Session::context_exchange(existing(), None, link.clone(), 2, 6912)
        .await
        .unwrap();
    let expected = &messages.as_array().unwrap()[5..8];
    assert_eq!(
        serde_json::from_slice::<Vec<Value>>(&second).unwrap(),
        expected
    );
    assert_eq!(
        Session::context_exchange(existing(), None, link.clone(), 2, second.len() - 1).await,
        Err(Error::Conflict)
    );
    for (index, budget) in [(0, 6912), (3, 6912), (1, 0), (1, usize::MAX)] {
        assert_eq!(
            Session::context_exchange(existing(), None, link.clone(), index, budget).await,
            Err(Error::Denied)
        );
    }
    let page: Value = serde_json::from_str(messages[6]["content"].as_str().unwrap()).unwrap();
    assert_eq!(page["text"], json!(long));
    assert_eq!(messages[1], request["messages"][1]);
    let mut bad = link.clone();
    bad.evidence.pop();
    assert_eq!(
        Session::context_exchange(existing(), None, bad.clone(), 1, 6912).await,
        Err(Error::Conflict)
    );
    assert!(
        Session::context(existing(), 32768, Some(bad))
            .await
            .is_err()
    );
    let mut stale = link.clone();
    stale.turn = "987".parse().unwrap();
    assert!(
        Session::context(existing(), 32768, Some(stale))
            .await
            .is_err()
    );
    let mut denied = existing();
    denied.allowed = vec!["other".into()];
    assert!(matches!(
        Session::context(denied, 32768, Some(link.clone())).await,
        Err(Error::Denied)
    ));
    fs::write(&source, "changed\nsecond\nfinal\n").unwrap();
    assert!(matches!(
        Session::context(existing(), 32768, Some(link)).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        Session::context(existing(), 6912, None).await,
        Err(Error::Denied)
    ));
    assert_eq!(
        Session::inspect(dir.join("state"), id).await.unwrap(),
        final_state
    );
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn repeated_guest_folds_preserve_a_correction_and_expand_every_joined_read() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("repo")).unwrap();
    let path = dir.join("repo/report");
    let log = format!("left PRIVATE_LOG {}\n", "x".repeat(1900));
    fs::write(&path, format!("{log}right\n")).unwrap();
    let final_line = format!("final {}\n", "y".repeat(1700));
    fs::write(dir.join("repo/result"), &final_line).unwrap();
    let joins = ["one", "two", "three", "four", "five"];
    let open = |target| {
        let mut o = options(dir, target);
        o.allowed.push("result".into());
        let block = |id: &str, source: &str| Response {
            text: "".into(),
            calls: vec![(
                id.into(),
                "fabric_exec".into(),
                json!({"source":source}).to_string(),
            )],
            usage: None,
            interrupted: false,
        };
        let pair = r#"{
                let a=kaji.grep("left").await?;
                let b=kaji.grep("right").await?;
                let mut pages=kaji.collector(2)?;
                for lane in kaji.join2(kaji.read(a,1),kaji.read(b,1)).await? {
                    match lane { Ok(page)=>pages.push(page)?, Err(e)=>return Err(e), }
                }
                Ok(pages)
            }"#;
        let mut replies = joins.map(|id| block(id, pair)).to_vec();
        replies.extend([
            block(
                "last",
                r#"{ let hit = kaji.grep("final").await?; Ok(kaji.read(hit,1).await?) }"#,
            ),
            Response {
                text: "Complete.".into(),
                calls: Vec::new(),
                usage: None,
                interrupted: false,
            },
        ]);
        o.profile = ModelProfile::Recorded(replies);
        o
    };
    let (id, _, answer, head) = corrected_session(open).await;
    let target = Target::Existing(id);
    let Change::Answer { cites, .. } = &answer.change else {
        unreachable!()
    };
    assert_eq!(cites.len(), 1);
    let view = Session::context(open(target), 6912, None).await.unwrap();
    let link = view.fold.as_ref().unwrap();
    assert_eq!(
        (link.exchanges, link.calls, link.evidence.len()),
        (5, 5, 20)
    );
    let digest = blake3::hash(&view.input).to_hex().to_string();
    assert!(
        head.recent
            .iter()
            .rev()
            .find_map(|e| match &e.change {
                Change::Prepared { digest, .. } => Some(digest),
                _ => None,
            })
            .is_some_and(|sent| sent == &digest)
    );
    let request: Value = serde_json::from_slice(&view.input).unwrap();
    let messages = request["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    assert_eq!(
        messages[1]["content"],
        "inspect\ncorrection: use the final line"
    );
    assert_eq!(messages[2]["tool_calls"][0]["id"], "last");
    assert_eq!(messages[3]["tool_call_id"], "last");
    let result: Value = serde_json::from_str(messages[3]["content"].as_str().unwrap()).unwrap();
    assert_eq!(result["Ok"]["text"], final_line);
    let search = |after| Session::recall(open(target), "PRIVATE_LOG", Recall::Search { after });
    let first = search(None).await.unwrap();
    assert_eq!(first.scanned, 11);
    assert_eq!(first.hits.len(), 4);
    let last = search(Some(first.next.clone().unwrap())).await.unwrap();
    assert_eq!(last.scanned, 11);
    assert_eq!(last.hits.len(), 1);
    assert_eq!(last.next, None);
    assert!(
        first
            .hits
            .iter()
            .all(|h| h.evidence != last.hits[0].evidence)
    );
    let evidence: std::collections::HashSet<_> = first
        .hits
        .iter()
        .chain(&last.hits)
        .map(|hit| hit.evidence)
        .collect();
    assert_eq!(evidence.len(), 5);
    let page = |after| Recall::Search { after };
    let terms = |text: &'static str, action| {
        Session::recall_matching(open(target), None, RecallQuery::Terms(text), action)
    };
    let mut terms_first = terms("PRIVATE_LOG", page(None)).await.unwrap();
    assert_eq!((terms_first.scanned, terms_first.hits.len()), (11, 4));
    let mut terms_last = terms("PRIVATE_LOG", page(Some(terms_first.next.clone().unwrap())))
        .await
        .unwrap();
    assert_eq!((terms_last.scanned, terms_last.hits.len()), (11, 1));
    assert_eq!(terms_last.next, None);
    for result in [
        terms("PRIVATE_LOG", page(first.next.clone())).await,
        search(terms_first.next.clone()).await,
    ] {
        assert_eq!(result, Err(Error::ExpiredCursor));
    }
    let reordered = terms("log private", page(None)).await.unwrap();
    assert_eq!(reordered.hits[0].evidence, first.hits[0].evidence);
    let follow = |link| Recall::Follow {
        link,
        max_bytes: log.len(),
    };
    for result in [
        terms("PRIVATE_LOG", follow(last.hits[0].link.clone())).await,
        Session::recall(
            open(target),
            "PRIVATE_LOG",
            follow(terms_last.hits[0].link.clone()),
        )
        .await,
        terms("log private", follow(terms_first.hits[0].link.clone())).await,
    ] {
        assert_eq!(result, Err(Error::ExpiredCursor));
    }
    let reordered_read = terms("log private", follow(reordered.hits[0].link.clone()))
        .await
        .unwrap();
    assert_eq!(reordered_read.hits[0].text, log);
    for (literal, matched) in first
        .hits
        .iter()
        .chain(&last.hits)
        .zip(terms_first.hits.iter_mut().chain(&mut terms_last.hits))
    {
        assert_ne!(literal.link, matched.link);
        matched.link.clone_from(&literal.link);
        assert_eq!(literal, &*matched);
    }
    assert_eq!(
        Session::recall(
            open(target),
            "left",
            Recall::Search {
                after: first.next.clone()
            }
        )
        .await,
        Err(Error::ExpiredCursor)
    );
    let full = Recall::Follow {
        link: last.hits[0].link.clone(),
        max_bytes: log.len(),
    };
    let read = Session::recall(open(target), "PRIVATE_LOG", full)
        .await
        .unwrap();
    assert_eq!(read.hits[0].text, log);
    assert!(!request.to_string().contains("PRIVATE_LOG"));
    let all = Session::context(open(target), 32768, Some(link.clone()))
        .await
        .unwrap();
    assert!(all.fold.is_none());
    let expanded: Value = serde_json::from_slice(&all.input).unwrap();
    let original = expanded["messages"].as_array().unwrap();
    assert_eq!(original.len(), 14);
    assert_eq!(original[1], messages[1]);
    assert_eq!(original[12..], messages[2..]);
    let one = Session::context_exchange(
        open(target),
        Some(answer.cursor.clone()),
        link.clone(),
        5,
        6912,
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_slice::<Vec<Value>>(&one).unwrap(),
        original[10..12]
    );
    for ([invocation, reply], call) in original[2..12].as_chunks::<2>().0.iter().zip(joins) {
        assert_eq!(invocation["tool_calls"][0]["id"], call);
        assert_eq!(reply["tool_call_id"], call);
        let result: Value = serde_json::from_str(reply["content"].as_str().unwrap()).unwrap();
        assert_eq!(result["Ok"][0]["text"], log);
        assert_eq!(result["Ok"][1]["text"], "right\n");
    }
    for _ in 0..3 {
        let again = Session::context_at(open(target), answer.cursor.clone(), 6912, None)
            .await
            .unwrap();
        assert!(again == view);
        assert!(
            Session::context(open(target), 32768, again.fold)
                .await
                .unwrap()
                == all
        );
    }
    fs::remove_file(path).unwrap();
    assert_eq!(search(first.next).await, Err(Error::Denied));
    assert_eq!(
        Session::context_exchange(open(target), None, link.clone(), 5, 6912).await,
        Err(Error::Denied)
    );
    assert!(matches!(
        Session::context(open(target), 32768, Some(link.clone())).await,
        Err(Error::Denied)
    ));
}

#[tokio::test]
async fn selecting_the_answer_before_a_promotion_uses_only_its_original_evidence() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("repo")).unwrap();
    let source = dir.join("repo/report");
    fs::write(
        &source,
        format!("LOG {}\nsecond\nfinal HISTORY_EVIDENCE\n", "x".repeat(4160)),
    )
    .unwrap();
    let owner = Session::open(options(dir, Target::New)).await.unwrap();
    let id = owner.id();
    let existing = || options(dir, Target::Existing(id));
    let client = owner.handle();
    let mut feed = client.subscribe(None);
    let turn = client
        .submit(
            CommandId(1),
            Command::Ask {
                text: "first question".into(),
            },
        )
        .await
        .unwrap()
        .turn
        .unwrap();
    until(&mut feed, |c| matches!(c, Change::ToolSettled { .. })).await;
    client
        .submit(
            CommandId(2),
            Command::FollowUp {
                text: "LATER_SENTINEL".into(),
            },
        )
        .await
        .unwrap();
    client
        .submit(CommandId(3), Command::Stop { turn })
        .await
        .unwrap();
    until(&mut feed, |c| matches!(c, Change::Stopped)).await;
    let held = client.snapshot().await.unwrap();
    owner.shutdown().await.unwrap();

    let owner = Session::open(existing()).await.unwrap();
    let client = owner.handle();
    let mut feed = client.subscribe(Some(held.cursor));
    client
        .submit(
            CommandId(4),
            Command::Resume {
                turn,
                expected: held.revision,
            },
        )
        .await
        .unwrap();
    let answer = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
    let promoted = until(&mut feed, |c| matches!(c, Change::Promoted(_))).await;
    assert_eq!(answer.revision, promoted.revision);
    assert_ne!(answer.cursor, promoted.cursor);
    let later = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
    let head = client.snapshot().await.unwrap();
    owner.shutdown().await.unwrap();

    let original = Session::context_at(existing(), answer.cursor.clone(), 6912, None)
        .await
        .unwrap();
    let fold = original.fold.unwrap();
    assert_eq!(fold.turn, turn);
    let search = |cursor| {
        Session::recall_at(
            existing(),
            Some(cursor),
            "second",
            Recall::Search { after: None },
        )
    };
    assert!(search(promoted.cursor.clone()).await.is_err());
    let saved = search(answer.cursor.clone()).await.unwrap();
    let hit = &saved.hits[0];
    assert!(fold.evidence.contains(&hit.evidence));
    assert_ne!(
        search(later.cursor.clone()).await.unwrap().hits[0].link,
        hit.link
    );
    let slice = |at| Session::recall_slice(existing(), at, "second", &hit.link, 1, 3);
    let (part, next) = slice(Some(answer.cursor.clone())).await.unwrap();
    assert_eq!(part.hits[0].text, "eco");
    assert_eq!(next, Some(4));
    assert_eq!(slice(None).await, Err(Error::ExpiredCursor));
    assert_eq!(
        slice(Some(later.cursor.clone())).await,
        Err(Error::ExpiredCursor)
    );
    // The next turn reads the same files but cannot use the first turn's link.
    let first = |at| Session::context_exchange(existing(), Some(at), fold.clone(), 1, 6912);
    assert_eq!(first(later.cursor.clone()).await, Err(Error::Conflict));
    first(answer.cursor.clone()).await.unwrap();
    let full = Session::context_at(existing(), answer.cursor.clone(), 32768, Some(fold.clone()))
        .await
        .unwrap();
    let input = String::from_utf8(full.input).unwrap();
    assert!(input.contains("first question"));
    assert!(!input.contains("LATER_SENTINEL"));
    let latest = Session::context(existing(), 32768, None).await.unwrap();
    assert!(
        String::from_utf8(latest.input)
            .unwrap()
            .contains("LATER_SENTINEL")
    );
    for format in [RequestFormat::Responses, RequestFormat::Messages] {
        let past = Session::preview_request(existing(), Some(answer.cursor.clone()), format, 32768)
            .await
            .unwrap();
        let past = String::from_utf8(past).unwrap();
        assert!(past.contains("first question") && past.contains("HISTORY_EVIDENCE"));
        assert!(!past.contains("LATER_SENTINEL"));
        let next = Session::preview_request(existing(), Some(later.cursor.clone()), format, 32768)
            .await
            .unwrap();
        assert!(String::from_utf8(next).unwrap().contains("LATER_SENTINEL"));
        assert_eq!(
            Session::preview_request(existing(), Some(promoted.cursor.clone()), format, 32768)
                .await,
            Err(Error::Conflict)
        );
    }
    assert!(
        Session::context_at(existing(), later.cursor, 32768, Some(fold))
            .await
            .is_err()
    );
    assert!(
        Session::context_at(existing(), promoted.cursor, 6912, None)
            .await
            .is_err()
    );
    fs::write(source, "different").unwrap();
    assert_eq!(slice(Some(answer.cursor.clone())).await, Err(Error::Denied));
    assert!(matches!(
        Session::context_at(existing(), answer.cursor, 6912, None).await,
        Err(Error::Denied)
    ));
    assert_eq!(Session::inspect(dir.join("state"), id).await.unwrap(), head);
}

#[tokio::test]
async fn a_new_branch_excludes_sibling_questions_and_rebuilds_current_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("repo")).unwrap();
    let source = dir.join("repo/report");
    let replace = |marker| fs::write(&source, format!("LOG {marker}\nsecond\nfinal\n")).unwrap();
    replace("STALE_ROOT");
    let mut new = options(dir, Target::New);
    new.pause_after_tool = false;
    let owner = Session::open(new).await.unwrap();
    let id = owner.id();
    let existing = || options(dir, Target::Existing(id));
    let client = owner.handle();
    let mut feed = client.subscribe(None);
    client
        .submit(
            CommandId(1),
            Command::Ask {
                text: "original".into(),
            },
        )
        .await
        .unwrap();
    let root = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
    let branch = |expected, text: &str| Command::Branch {
        from: root.cursor.clone(),
        expected,
        text: text.into(),
    };
    replace("SIBLING_PAGE");
    let first = branch(root.revision, "SIBLING_QUESTION");
    let receipt = client.submit(CommandId(2), first.clone()).await.unwrap();
    let sibling = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
    owner.shutdown().await.unwrap();
    let sibling_input = Session::context(existing(), 6912, None)
        .await
        .unwrap()
        .input;
    let search = || Recall::Search { after: None };
    let old = Session::recall(existing(), "second", search())
        .await
        .unwrap();
    assert!(
        String::from_utf8(sibling_input)
            .unwrap()
            .contains("SIBLING_PAGE")
    );

    let irrelevant = format!("LOG IRRELEVANT_TOOL {}\nsecond\n", "x".repeat(4160));
    let final_line = "final FRESH_PAGE\n";
    fs::write(&source, format!("{irrelevant}{final_line}")).unwrap();
    let owner = Session::open(existing()).await.unwrap();
    let client = owner.handle();
    let mut feed = client.subscribe(Some(sibling.cursor));
    assert_eq!(client.submit(CommandId(2), first).await.unwrap(), receipt);
    assert_eq!(client.snapshot().await.unwrap().revision, sibling.revision);
    client
        .submit(CommandId(3), branch(sibling.revision, "new child"))
        .await
        .unwrap();
    let answer = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
    let head = client.snapshot().await.unwrap();
    owner.shutdown().await.unwrap();

    assert!(
        Session::recall(existing(), "SIBLING_", search())
            .await
            .unwrap()
            .hits
            .is_empty()
    );
    let stale = Recall::Follow {
        link: old.hits[0].link.clone(),
        max_bytes: 8192,
    };
    assert_eq!(
        Session::recall_slice(existing(), None, "second", &old.hits[0].link, 0, 3).await,
        Err(Error::ExpiredCursor)
    );
    assert_eq!(
        Session::recall(existing(), "second", stale).await,
        Err(Error::ExpiredCursor)
    );
    let view = Session::context_at(existing(), answer.cursor.clone(), 6912, None)
        .await
        .unwrap();
    let link = view.fold.unwrap();
    assert_eq!((link.exchanges, link.evidence.len()), (2, 4));
    let input = view.input;
    let sent = head
        .recent
        .iter()
        .rev()
        .find_map(|event| match &event.change {
            Change::Prepared { digest, .. } => Some(digest),
            _ => None,
        })
        .unwrap();
    assert_eq!(*sent, blake3::hash(&input).to_hex().to_string());
    let body = String::from_utf8(input).unwrap();
    assert!(body.contains("original\\nnew child"));
    assert!(body.contains("FRESH_PAGE"));
    for private in [
        "SIBLING_QUESTION",
        "SIBLING_PAGE",
        "STALE_ROOT",
        "IRRELEVANT_TOOL",
    ] {
        assert!(!body.contains(private));
    }
    for format in [RequestFormat::Responses, RequestFormat::Messages] {
        let bytes =
            Session::preview_request(existing(), Some(answer.cursor.clone()), format, 32768)
                .await
                .unwrap();
        let request: Value = serde_json::from_slice(&bytes).unwrap();
        let history = match format {
            RequestFormat::Responses => &request["input"],
            RequestFormat::Messages => &request["messages"],
        };
        assert_eq!(history[0]["content"], "original\nnew child");
        let body = std::str::from_utf8(&bytes).unwrap();
        assert!(body.contains("FRESH_PAGE"));
        assert!(!body.contains("SIBLING_") && !body.contains("STALE_ROOT"));
    }
    assert_eq!(Session::inspect(dir.join("state"), id).await.unwrap(), head);
    let Change::Answer { cites, .. } = &answer.change else {
        unreachable!()
    };
    assert_eq!(cites.len(), 1, "folded reads cannot support the answer");
    assert!(!link.evidence.contains(&cites[0]));
    assert!(head.recent.iter().any(|event| matches!(&event.change,
        Change::Source {evidence, path, first: 3, last: 3, start, end, ..}
        if evidence == &cites[0] && path == "report" && *start == irrelevant.len()
            && *end == irrelevant.len() + final_line.len()
    )));
    let expanded = Session::context_at(existing(), answer.cursor, 32768, Some(link))
        .await
        .unwrap();
    let full = String::from_utf8(expanded.input).unwrap();
    assert!(full.contains("IRRELEVANT_TOOL"));
    assert!(!full.contains("SIBLING_"));
    assert!(matches!(
        Session::context_at(existing(), root.cursor, 6912, None).await,
        Err(Error::Denied)
    ));
}

/// Context C. These are three ways a host can seed the same recorded
/// task. Only the third shares a journal with an earlier turn.
#[tokio::test]
async fn comparing_review_seeds_keeps_the_threshold_citation_and_costs_each_request() {
    const CODE: &str = "def qualifies(points):\n    return points > 50\n";
    const LINE: &str = "    return points > 50\n";
    const TASK: &str = "Check that members qualify at exactly 50 points.";
    const BRIEF: &str = "Requirement: include the threshold.";
    const ANSWER: &str = "The comparison excludes 50.";
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("repo")).unwrap();
    fs::write(dir.join("repo/report"), CODE).unwrap();
    let excerpt = format!("report:2 at {} {LINE}", blake3::hash(CODE.as_bytes()));
    let mut previous: Option<Cursor> = None;
    for seed in ["task", "evidence", "branch"] {
        let open = |target| {
            let mut o = options(dir, target);
            o.state_dir = dir.join(seed);
            o.pause_after_tool = false;
            let step = |text: &str, calls| Response {
                text: text.into(),
                calls,
                usage: None,
                interrupted: false,
            };
            o.profile = ModelProfile::Fixture {
                responses: vec![
                    step(
                        "",
                        vec![("find".into(), "grep".into(), r#"{"query":"return"}"#.into())],
                    ),
                    step(
                        "",
                        vec![(
                            "line".into(),
                            "read".into(),
                            r#"{"handle":"$last","count":1}"#.into(),
                        )],
                    ),
                    step(ANSWER, vec![]),
                ],
                excerpts: vec![("report".into(), 2, LINE.into())],
            };
            o
        };
        let owner = Session::open(open(Target::New)).await.unwrap();
        let existing = || open(Target::Existing(owner.id()));
        let client = owner.handle();
        let mut feed = client.subscribe(None);
        let command = match seed {
            "task" => Command::Ask { text: TASK.into() },
            "evidence" => Command::Ask {
                text: format!("{TASK}\n{excerpt}"),
            },
            _ => {
                client
                    .submit(CommandId(1), Command::Ask { text: BRIEF.into() })
                    .await
                    .unwrap();
                let root = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
                client
                    .submit(
                        CommandId(2),
                        Command::Branch {
                            from: root.cursor.clone(),
                            expected: root.revision,
                            text: "WITHHELD_LEAD_RATIONALE".into(),
                        },
                    )
                    .await
                    .unwrap();
                let sibling = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
                Command::Branch {
                    from: root.cursor,
                    expected: sibling.revision,
                    text: TASK.into(),
                }
            }
        };
        let receipt = client.submit(CommandId(3), command).await.unwrap();
        let answer = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
        for format in [RequestFormat::Responses, RequestFormat::Messages] {
            if let Some(foreign) = &previous {
                assert_eq!(
                    Session::preview_request(existing(), Some(foreign.clone()), format, 32768)
                        .await,
                    Err(Error::ExpiredCursor)
                );
            }
        }
        previous = Some(answer.cursor.clone());
        let view = Session::context_at(existing(), answer.cursor, 6912, None)
            .await
            .unwrap();
        assert!(view.fold.is_none());
        let body = std::str::from_utf8(&view.input).unwrap();
        assert!(body.contains(TASK));
        assert_eq!(body.contains(BRIEF), seed == "branch");
        assert_eq!(
            body.contains(&blake3::hash(CODE.as_bytes()).to_hex().to_string()),
            seed == "evidence"
        );
        assert!(!body.contains("WITHHELD_LEAD_RATIONALE") && !body.contains(ANSWER));

        let Change::Answer { text, cites } = answer.change else {
            unreachable!()
        };
        assert_eq!(text, ANSWER);
        assert_eq!(cites.len(), 1);
        let mut requests = Vec::new();
        let mut setup = 0;
        let mut sources = Vec::new();
        let mut after = None;
        loop {
            let page = Session::history(dir.join(seed), owner.id(), after)
                .await
                .unwrap();
            for event in page.events {
                let current = event.turn == receipt.turn;
                match event.change {
                    Change::Prepared { bytes, digest } if current => requests.push((bytes, digest)),
                    Change::Prepared { bytes, .. } => setup += bytes,
                    Change::Source {
                        evidence,
                        path,
                        first: 2,
                        last: 2,
                        start,
                        end,
                        ..
                    } if current && path == "report" && &CODE[start..end] == LINE => {
                        sources.push(evidence)
                    }
                    _ => (),
                }
            }
            if !page.more {
                break;
            }
            after = Some(page.next);
        }
        assert_eq!(sources, cites);
        assert_eq!(requests.len(), 3);
        assert_eq!(
            requests[2],
            (
                view.input.len(),
                blake3::hash(&view.input).to_hex().to_string()
            )
        );
        let input: usize = requests.iter().map(|r| r.0).sum();
        assert_eq!(setup > 0, seed == "branch");
        println!("{seed}: {input} input bytes, {setup} prior bytes");
        owner.shutdown().await.unwrap();
    }
}
