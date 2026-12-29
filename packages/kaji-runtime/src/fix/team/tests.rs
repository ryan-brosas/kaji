use super::*;
use serde_json::{Value, json};

fn graph() -> Create {
    serde_json::from_value(json!({
        "id":"init","lead":"lee","peers":["ada","bob"],"attempts":4,
        "tasks":[
            {"id":"join","requires":["build","test"]},
            {"id":"build","requires":[]},
            {"id":"test","requires":[]}
        ]
    }))
    .unwrap()
}

fn command(board: &Board, actor: &str, action: Value) -> Request {
    Request {
        id: format!("request-{}", board.revision),
        board: board.board.clone(),
        expected: board.revision,
        actor: actor.into(),
        action: serde_json::from_value(action).unwrap(),
    }
}

fn claim(task: &str) -> Value {
    json!({"type":"claim","task":task})
}

#[test]
fn boards_without_reviewers_replay_and_serialize_as_before() {
    let row = br#"{"id":"init","lead":"lee","peers":["ada"],"attempts":1,"tasks":[{"id":"a","requires":[]}]}"#;
    let graph: Create = serde_json::from_slice(row).unwrap();
    assert_eq!(bounded(&graph).unwrap(), row);
    let board = replay(123, vec![row.to_vec()]).unwrap();
    assert!(
        serde_json::to_value(board).unwrap()["tasks"]["a"]
            .get("reviewer")
            .is_none()
    );
}

#[test]
fn invalid_inputs_do_not_create_a_board() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    for change in [
        json!({"peers":["lee"]}),
        json!({"peers":["bob","bob"]}),
        json!({"peers": (0..=MAX_PEERS).map(|n| format!("peer{n}")).collect::<Vec<_>>()}),
        json!({"attempts":33}),
        json!({"verifications":{"total":0,"concurrent":1}}),
        json!({"verifications":{"total":2,"concurrent":3}}),
        json!({"verifications":{"total":33,"concurrent":1}}),
        json!({"attempts":2}),
        json!({"tasks":[]}),
        json!({"tasks":[{"id":"a","requires":["b"]}]}),
        json!({"tasks":[{"id":"a","requires":["b"]},{"id":"b","requires":["a"]}]}),
        json!({"tasks":[{"id":"a","requires":[]},{"id":"a","requires":[]}]}),
        json!({"tasks":[{"id":"a","requires":[]},{"id":"b","requires":["a","a"]}]}),
        json!({"tasks":[{"id":"a","requires":[],"reviewer":"x"}]}),
        json!({"tasks":[{"id":"a","requires":[],"reviewer":"lee"}]}),
        json!({"peers":["ada"],"tasks":[{"id":"a","requires":[],"reviewer":"ada"}]}),
        json!({"id":"x".repeat(MAX_REQUEST)}),
    ] {
        let mut raw = serde_json::to_value(graph()).unwrap();
        raw.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        assert!(create(&path, serde_json::from_value(raw).unwrap()).is_err());
        assert!(!path.exists());
    }
    assert!(
        serde_json::from_value::<Action>(json!({"type":"claim","task":"a","owner":"me"})).is_err()
    );
}

#[test]
fn durable_claim_retries_fence_stale_owners_and_preserve_the_global_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    let mut spec = graph();
    spec.attempts = 3;
    let initial = create(&path, spec).unwrap();
    let send_now = |actor, action| send(&path, command(&show(&path).unwrap(), actor, action));
    assert!(send_now("ada", claim("join")).is_err());
    assert!(send_now("lee", claim("build")).is_err());
    let first = command(&initial, "ada", claim("build"));
    let mut loser = command(&initial, "bob", claim("test"));
    loser.id = "loser".into();
    let receipt = send(&path, first.clone()).unwrap();
    assert!(send(&path, loser).is_err());
    assert!(send_now("ada", claim("test")).is_err());
    assert!(send_now("bob", json!({"type":"release","task":"build","epoch":1})).is_err());
    send_now("lee", json!({"type":"release","task":"build","epoch":1})).unwrap();
    send_now("bob", claim("build")).unwrap();
    assert!(send_now("bob", json!({"type":"release","task":"build","epoch":1})).is_err());
    assert!(send_now("ada", json!({"type":"release","task":"build","epoch":2})).is_err());
    assert_eq!(send(&path, first.clone()).unwrap(), receipt);
    let mut changed = first;
    changed.actor = "bob".into();
    assert!(send(&path, changed).is_err());
    let current = show(&path).unwrap();
    assert_eq!(current.tasks["build"].epoch, 2);
    assert_eq!(current.tasks["build"].owner.as_deref(), Some("bob"));
    assert_eq!(current.remaining, 1);
    assert_eq!(current.revision, 4);
    send_now("ada", claim("test")).unwrap();
    send_now("ada", json!({"type":"release","task":"test","epoch":1})).unwrap();
    assert!(send_now("ada", claim("test")).is_err());
    assert_eq!(show(&path).unwrap().remaining, 0);
    assert!(create(&path, graph()).is_err());
    let mut same = graph();
    same.attempts = 3;
    let original = create(&path, same).unwrap();
    assert_eq!(original.board, initial.board);
    assert_eq!(original.revision, 1);
    assert_eq!(show(&path).unwrap().revision, 6);
}

// Exercise the same deterministic transition used for stored proofs without
// executing the external sandbox. The CLI integration covers a real fix.
fn proof(session: &str, accepted: bool) -> Artifact {
    Artifact {
        session: session.into(),
        proposal_hash: "f".repeat(64),
        digest: if accepted { "b" } else { "a" }.repeat(64),
    }
}

fn apply(board: &mut Board, actor: &str, action: Value, session: &str) -> Result<()> {
    let req = command(board, actor, action);
    board
        .apply(req, |_, required| {
            Ok(proof(session, !matches!(required, Evidence::Pending)))
        })
        .map(drop)
}

fn plan(task: &str, epoch: u32) -> Value {
    json!({"type":"plan","task":task,"epoch":epoch,"text":"fix it","fix_dir":"/fix","digest":"a".repeat(64)})
}

fn finish(task: &str) -> Value {
    json!({"type":"complete","task":task,"epoch":1,"fix_dir":"/fix","digest":"b".repeat(64)})
}

fn transfer(successor: &str) -> Value {
    json!({"type":"transfer_lead","successor":successor})
}

#[test]
fn transfer_keeps_verification_reservations_and_routes_completion_to_the_new_lead() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    let mut spec = graph();
    spec.verifications = Some(VerificationLimits {
        total: 1,
        concurrent: 1,
    });
    let mut b = create(&path, spec).unwrap();
    apply(&mut b, "ada", claim("build"), "").unwrap();
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    let approve = json!({"type":"approve","task":"build","epoch":1,"plan":3});
    apply(&mut b, "lee", approve, "5").unwrap();
    apply(&mut b, "lee", transfer("sam"), "").unwrap();
    persist_receipts(&path, &b.log);

    let mut reopened = show(&path).unwrap();
    let credits = reopened.verifications.as_ref().unwrap();
    assert_eq!(
        (credits.remaining, credits.active.as_slice()),
        (0, &[3][..])
    );
    assert_eq!(reopened.remaining, 3);
    let decisions = reopened.inbox("ada", &b.board, 0).unwrap();
    assert_eq!(decisions.entries, [&b.log[2]]);
    assert_eq!(send(&path, b.log[2].request.clone()).unwrap(), b.log[2]);

    apply(&mut reopened, "ada", finish("build"), "5").unwrap();
    persist_receipts(&path, &reopened.log[b.log.len()..]);
    let after = show(&path).unwrap();
    assert!(after.inbox("lee", &b.board, 0).is_err());
    let inbox = after.inbox("sam", &b.board, 0).unwrap();
    assert_eq!(inbox.entries, [&b.log[1], &reopened.log[4]]);
    assert!(
        after
            .inbox("sam", &b.board, inbox.revision)
            .unwrap()
            .entries
            .is_empty()
    );
}

#[test]
fn repeated_transfers_cannot_revive_a_member_or_consume_task_capacity() {
    let mut b = Board::new(graph()).unwrap();
    apply(&mut b, "lee", json!({"type":"revoke","peer":"bob"}), "").unwrap();
    for i in 0..MAX_TRANSFERS {
        let lead = b.lead.clone();
        for invalid in ["", "bad lead", "lee", "ada", "bob", &lead] {
            assert!(apply(&mut b, &lead, transfer(invalid), "").is_err());
        }
        apply(&mut b, &lead, transfer(&format!("next-{i}")), "").unwrap();
    }
    let lead = b.lead.clone();
    assert!(apply(&mut b, &lead, transfer("extra"), "").is_err());
    apply(&mut b, "ada", claim("build"), "").unwrap();
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    let approve = json!({"type":"approve","task":"build","epoch":1,"plan":b.revision});
    apply(&mut b, &lead, approve, "5").unwrap();
}

// Persist the same proof rows the writer commits after observing a fix.
fn persist_receipts(path: &Path, rows: &[Receipt]) {
    let mut store = Store::open(path, PROFILE).unwrap();
    for receipt in rows {
        let row = serde_json::to_vec(&(&receipt.request, receipt.proof())).unwrap();
        store.append(receipt.request.expected, &row).unwrap();
    }
}

#[test]
fn trace_pages_count_only_authored_actions_and_never_link_across_pages() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    let mut b = create(&path, graph()).unwrap();
    let message = json!({"type":"message","to":"lee","text":"PRIVATE"});
    for _ in 0..64 {
        apply(&mut b, "ada", message.clone(), "").unwrap();
        apply(&mut b, "bob", message.clone(), "").unwrap();
    }
    persist_receipts(&path, &b.log);
    let read = |through| trace(&path, "ada", &b.board, through).unwrap();
    let pinned = read(None);
    assert!(pinned["older"].is_null());
    let withdrawal = json!({"type":"withdraw_message","message":2});
    send(&path, command(&b, "ada", withdrawal)).unwrap();
    let page = read(None);
    let events = &page["events"];
    assert_eq!(events.as_array().unwrap().len(), 64);
    assert_eq!(events[0], json!({"seq":1,"kind":"message"}));
    assert_eq!(events[63], json!({"seq":64,"kind":"withdraw_message"}));
    assert_eq!(
        page["blake3"],
        blake3::hash(&serde_json::to_vec(events).unwrap())
            .to_hex()
            .as_str()
    );
    let older = read(page["older"].as_str());
    assert_eq!(older["events"], json!([{"seq":1,"kind":"message"}]));
    assert!(older["older"].is_null());
    assert_eq!(read(pinned["through"].as_str()), pinned);
}

#[test]
fn trace_checks_hidden_history_before_returning_even_a_pinned_page() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    let mut b = create(&path, graph()).unwrap();
    apply(&mut b, "ada", claim("test"), "").unwrap();
    apply(
        &mut b,
        "ada",
        json!({"type":"release","task":"test","epoch":1}),
        "",
    )
    .unwrap();
    apply(&mut b, "ada", claim("build"), "").unwrap();
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    persist_receipts(&path, &b.log);
    let page = trace(&path, "ada", &b.board, None).unwrap();
    assert_eq!(
        page["events"],
        json!([
            {"seq":1,"kind":"claim","task":1},
            {"seq":2,"kind":"release","task":1},
            {"seq":3,"kind":"claim","task":2},
            {"seq":4,"kind":"plan","task":2}
        ])
    );
    // The tail belongs to a different actor and contains an invalid action.
    let row = json!([{"id":"bad","board":b.board,"expected":b.revision,
        "actor":"bob","action":{"type":"PRIVATE"}},null]);
    Store::open(&path, PROFILE)
        .unwrap()
        .append(b.revision, &serde_json::to_vec(&row).unwrap())
        .unwrap();
    let error = trace(&path, "ada", &b.board, page["through"].as_str()).unwrap_err();
    assert_eq!(error.to_string(), "cannot verify team board");
}

#[test]
fn plans_are_revision_bound_and_only_distinct_accepted_fixes_unlock_the_join() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    let mut b = create(&path, graph()).unwrap();
    apply(&mut b, "ada", claim("build"), "").unwrap();
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    let approve = |plan| json!({"type":"approve","task":"build","epoch":1,"plan":plan});
    assert!(apply(&mut b, "ada", approve(3), "5").is_err());
    assert!(apply(&mut b, "lee", approve(3), "6").is_err());
    apply(
        &mut b,
        "lee",
        json!({"type":"reject","task":"build","epoch":1,"plan":3,"reason":"revise"}),
        "",
    )
    .unwrap();
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    assert!(apply(&mut b, "lee", approve(3), "5").is_err());
    apply(
        &mut b,
        "lee",
        json!({"type":"message","to":"ada","text":"approved"}),
        "",
    )
    .unwrap();
    assert!(apply(&mut b, "ada", finish("build"), "5").is_err());
    apply(&mut b, "lee", approve(5), "5").unwrap();
    assert!(apply(&mut b, "ada", finish("build"), "6").is_err());
    let req = command(&b, "ada", finish("build"));
    assert!(
        b.apply(req, |_, _| Ok(Artifact {
            proposal_hash: "d".repeat(64),
            ..proof("5", true)
        }))
        .is_err()
    );
    apply(&mut b, "ada", finish("build"), "5").unwrap();
    assert!(apply(&mut b, "ada", finish("build"), "5").is_err());
    assert_eq!(b.tasks["join"].status, Status::Blocked);
    apply(&mut b, "bob", claim("test"), "").unwrap();
    assert!(apply(&mut b, "bob", plan("test", 1), "5").is_err());
    apply(&mut b, "bob", plan("test", 1), "6").unwrap();
    apply(
        &mut b,
        "lee",
        json!({"type":"approve","task":"test","epoch":1,"plan":10}),
        "6",
    )
    .unwrap();
    apply(&mut b, "bob", finish("test"), "6").unwrap();
    assert_eq!(b.tasks["join"].status, Status::Ready);

    // Recover committed rows with no fix directory available. An old
    // completion request must return its exact receipt before inspecting files.
    persist_receipts(&path, &b.log);
    let old = &b.log[6];
    assert!(old.completion.is_some());
    assert_eq!(&send(&path, old.request.clone()).unwrap(), old);
    let reopened = show(&path).unwrap();
    assert_eq!(reopened.log, b.log);
    assert_eq!(reopened.tasks["join"].status, Status::Ready);
}

#[test]
fn a_replacement_in_one_claim_needs_another_approval_credit() {
    let mut spec = graph();
    spec.tasks[1].reviewer = Some("bob".into());
    spec.verifications = Some(VerificationLimits {
        total: 1,
        concurrent: 1,
    });
    let mut b = Board::new(spec).unwrap();
    let approve = |plan| json!({"type":"approve","task":"build","epoch":1,"plan":plan});
    apply(&mut b, "ada", claim("build"), "").unwrap();
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    apply(&mut b, "lee", approve(3), "5").unwrap();
    apply(
        &mut b,
        "bob",
        json!({"type":"reject","task":"build","epoch":1,"plan":3,"reason":"new fix"}),
        "",
    )
    .unwrap();
    let settle = json!({"type":"settle","plan":3,"digest":"b".repeat(64)});
    assert!(apply(&mut b, "bob", settle.clone(), "5").is_err());
    assert!(apply(&mut b, "lee", settle.clone(), "6").is_err());
    apply(&mut b, "lee", settle, "5").unwrap();
    apply(&mut b, "ada", plan("build", 1), "6").unwrap();
    let error = apply(&mut b, "lee", approve(7), "6").unwrap_err();
    assert_eq!(error.to_string(), "verification budget exhausted");
    assert_eq!(b.tasks["build"].status, Status::Submitted);
}

#[test]
fn release_never_transfers_the_original_preview_to_another_claim() {
    let mut b = Board::new(graph()).unwrap();
    apply(&mut b, "ada", claim("build"), "").unwrap();
    apply(&mut b, "ada", plan("build", 1), "7").unwrap();
    apply(
        &mut b,
        "lee",
        json!({"type":"release","task":"build","epoch":1}),
        "",
    )
    .unwrap();
    apply(&mut b, "ada", claim("build"), "").unwrap();
    assert!(apply(&mut b, "ada", plan("build", 1), "8").is_err());
    assert!(apply(&mut b, "ada", plan("build", 2), "7").is_err());
    apply(&mut b, "ada", plan("build", 2), "8").unwrap();
    apply(
        &mut b,
        "lee",
        json!({"type":"approve","task":"build","epoch":2,"plan":6}),
        "8",
    )
    .unwrap();
    assert!(apply(&mut b, "ada", finish("build"), "8").is_err());
}

#[test]
fn review_is_bound_to_the_current_plan_owner_epoch_and_exact_test_evidence() {
    let mut spec = graph();
    spec.tasks[1].reviewer = Some("bob".into());
    spec.peers.push("eve".into());
    let mut b = Board::new(spec).unwrap();
    assert!(apply(&mut b, "bob", claim("build"), "").is_err());
    assert_eq!(b.remaining, 4);
    apply(&mut b, "ada", claim("build"), "").unwrap();
    let approval = |epoch, plan| json!({"type":"approve","task":"build","epoch":epoch,"plan":plan});
    let review = |kind: &str, epoch, plan| json!({"type":kind,"task":"build","epoch":epoch,"plan":plan,"digest":"b".repeat(64)});
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    let request = review("request_review", 1, 3);
    assert!(apply(&mut b, "ada", request.clone(), "5").is_err());
    apply(&mut b, "lee", approval(1, 3), "5").unwrap();
    assert!(apply(&mut b, "ada", request.clone(), "6").is_err());
    let req = command(&b, "ada", request.clone());
    assert!(
        b.apply(req, |_, _| Ok(Artifact {
            proposal_hash: "d".repeat(64),
            ..proof("5", true)
        }))
        .is_err()
    );
    apply(&mut b, "ada", request, "5").unwrap();
    let accept = review("review", 1, 3);
    for other in ["lee", "ada", "eve"] {
        assert!(apply(&mut b, other, accept.clone(), "").is_err());
    }
    apply(&mut b, "bob", accept.clone(), "").unwrap();

    // Matching the proposal alone is insufficient after review.
    let mut changed = finish("build");
    changed["digest"] = json!("c".repeat(64));
    let req = command(&b, "ada", changed);
    assert!(
        b.apply(req, |_, _| Ok(Artifact {
            digest: "c".repeat(64),
            ..proof("5", true)
        }))
        .is_err()
    );
    let revoke = json!({"type":"reject","task":"build","epoch":1,"plan":3,"reason":"revise"});
    assert!(apply(&mut b, "eve", revoke.clone(), "").is_err());
    apply(&mut b, "bob", revoke, "").unwrap();
    assert!(apply(&mut b, "ada", finish("build"), "5").is_err());
    apply(&mut b, "ada", plan("build", 1), "6").unwrap();
    apply(&mut b, "lee", approval(1, 8), "6").unwrap();
    apply(&mut b, "ada", review("request_review", 1, 8), "6").unwrap();
    let requests = b.inbox("bob", &b.board, 0).unwrap();
    assert_eq!(requests.entries.len(), 1);
    assert_eq!(requests.entries[0].revision, 10);
    let view = b.context("bob", &b.board, None).unwrap();
    assert_eq!(view["assignments"]["build"]["plan"], 8);
    assert_eq!(view["assignments"]["build"]["epoch"], 1);
    assert!(!view.to_string().contains("/fix"));
    assert!(!view.to_string().contains("fix it"));
    assert!(apply(&mut b, "bob", accept, "").is_err());
    assert!(apply(&mut b, "ada", finish("build"), "6").is_err());

    apply(
        &mut b,
        "lee",
        json!({"type":"release","task":"build","epoch":1}),
        "",
    )
    .unwrap();
    apply(&mut b, "eve", claim("build"), "").unwrap();
    apply(&mut b, "eve", plan("build", 2), "7").unwrap();
    apply(&mut b, "lee", approval(2, 13), "7").unwrap();
    apply(&mut b, "eve", review("request_review", 2, 13), "7").unwrap();
    assert!(apply(&mut b, "bob", review("review", 1, 13), "").is_err());
    assert!(apply(&mut b, "bob", review("review", 1, 8), "").is_err());
    apply(&mut b, "bob", review("review", 2, 13), "").unwrap();
    assert!(apply(&mut b, "ada", finish("build"), "7").is_err());
    let mut done = finish("build");
    done["epoch"] = json!(2);
    apply(&mut b, "eve", done, "7").unwrap();
}

#[test]
fn repeated_rejections_cannot_block_the_last_plans_approval_or_completion() {
    let mut b = Board::new(graph()).unwrap();
    apply(&mut b, "ada", claim("build"), "").unwrap();
    apply(&mut b, "bob", claim("test"), "").unwrap();
    for _ in 1..MAX_PLANS {
        apply(&mut b, "ada", plan("build", 1), "5").unwrap();
        let reject =
            json!({"type":"reject","task":"build","epoch":1,"plan":b.revision,"reason":"revise"});
        apply(&mut b, "lee", reject, "").unwrap();
    }
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    assert!(apply(&mut b, "bob", plan("test", 1), "6").is_err());
    let approve = json!({"type":"approve","task":"build","epoch":1,"plan":b.revision});
    apply(&mut b, "lee", approve, "5").unwrap();
    apply(&mut b, "ada", finish("build"), "5").unwrap();
    assert_eq!(b.tasks["build"].status, Status::Completed);
}

#[test]
fn only_direct_bounded_messages_enter_the_log() {
    let mut b = Board::new(graph()).unwrap();
    for (actor, to, text) in [
        ("x", "ada", "hello"),
        ("bob", "bob", "hello"),
        ("lee", "x", "hello"),
        ("lee", "ada", "   "),
        ("lee", "ada", "\0"),
        ("lee", "ada", &"x".repeat(2049)),
    ] {
        assert!(
            apply(
                &mut b,
                actor,
                json!({"type":"message","to":to,"text":text}),
                ""
            )
            .is_err()
        );
    }
    let message = json!({"type":"message","to":"ada","text":"hello"});
    for _ in 0..MAX_MESSAGES {
        apply(&mut b, "lee", message.clone(), "").unwrap();
    }
    assert!(apply(&mut b, "lee", message, "").is_err());
    assert_eq!(b.log.len(), MAX_MESSAGES);
    for message in 2..=b.revision {
        let admit = json!({"type":"admit_review","message":message,"session":message.to_string()});
        apply(&mut b, "ada", admit, "").unwrap();
        if message == 2 {
            let withdraw = json!({"type":"withdraw_message","message":message});
            assert!(apply(&mut b, "lee", withdraw, "").is_err());
        }
        let processed = json!({"type":"processed","message":message});
        let reply = json!({"type":"reply","message":message,"text":"seen"});
        apply(&mut b, "ada", processed, "").unwrap();
        apply(&mut b, "ada", reply, "").unwrap();
    }
    assert_eq!(b.log.len(), 4 * MAX_MESSAGES);
    apply(&mut b, "ada", claim("build"), "").unwrap();
}

#[test]
fn a_reply_is_addressed_history_until_its_author_is_revoked() {
    let mut b = Board::new(graph()).unwrap();
    apply(
        &mut b,
        "bob",
        json!({"type":"message","to":"ada","text":"ready?"}),
        "",
    )
    .unwrap();
    apply(&mut b, "ada", json!({"type":"processed","message":2}), "").unwrap();
    let withdraw = json!({"type":"withdraw_message","message":2});
    assert!(apply(&mut b, "bob", withdraw, "").is_err());
    apply(
        &mut b,
        "ada",
        json!({"type":"reply","message":2,"text":"ready"}),
        "",
    )
    .unwrap();
    let view = b.context("bob", &b.board, Some("ready")).unwrap();
    assert_eq!(
        view["messages"],
        json!([{"revision":4,"from":"ada","reply_to":2,"text":"ready"}])
    );
    apply(&mut b, "lee", json!({"type":"revoke","peer":"ada"}), "").unwrap();
    assert_eq!(
        b.context("bob", &b.board, Some("ready")).unwrap()["messages"],
        json!([])
    );
}

#[cfg(feature = "guest")]
#[test]
fn review_admission_rechecks_withdrawal_and_sender_even_on_retry() {
    for admitted in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("board");
        let b = create(&dir, graph()).unwrap();
        let message = json!({"type":"message","to":"ada","text":"review"});
        send(&dir, command(&b, "bob", message)).unwrap();
        let snapshot = show(&dir).unwrap();
        let (actor, action) = if admitted {
            // A concurrent, unrelated delivery between lookup and admission
            // must not invalidate the original pending message.
            let other = json!({"type":"message","to":"bob","text":"other"});
            send(&dir, command(&snapshot, "lee", other)).unwrap();
            admit_review(&dir, &snapshot, "ada", 2, "7").unwrap();
            admit_review(&dir, &snapshot, "ada", 2, "7").unwrap();
            let current = show(&dir).unwrap();
            assert_eq!(current.revision, 4);
            assert_eq!(current.log.last().unwrap().request.expected, 3);
            ("lee", json!({"type":"revoke","peer":"bob"}))
        } else {
            ("bob", json!({"type":"withdraw_message","message":2}))
        };
        let before = show(&dir).unwrap();
        send(&dir, command(&before, actor, action)).unwrap();
        assert!(admit_review(&dir, &snapshot, "ada", 2, "7").is_err());
        assert_eq!(show(&dir).unwrap().revision, before.revision + 1);
    }
}

#[test]
fn a_commit_with_a_lost_reply_has_one_durable_message() {
    if let Some(dir) = std::env::var_os("KAJI_TEAM_TEST_CRASH") {
        let board = show(Path::new(&dir)).unwrap();
        let action = json!({"type":"message","to":"bob","text":"please review"});
        send(Path::new(&dir), command(&board, "ada", action)).unwrap();
        panic!("the process continued past its commit");
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("board");
    let board = create(&dir, graph()).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "fix::team::tests::a_commit_with_a_lost_reply_has_one_durable_message",
        ])
        .env("KAJI_TEAM_TEST_CRASH", &dir)
        .env("KAJI_TEST_CUT", "after-2")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(71), "{out:?}");
    let action = json!({"type":"message","to":"bob","text":"please review"});
    let receipt = send(&dir, command(&board, "ada", action)).unwrap();
    let board = show(&dir).unwrap();
    assert_eq!(board.revision, 2);
    assert_eq!(board.log, vec![receipt]);
}

#[test]
fn assigning_a_blocked_task_does_not_reserve_work_or_bypass_review() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    let mut spec = graph();
    spec.tasks[0].requires = vec!["build".into()];
    spec.tasks[0].reviewer = Some("bob".into());
    let initial = create(&path, spec).unwrap();
    let assign = |peer: &str| json!({"type":"assign","task":"join","peer":peer});
    for (actor, peer) in [
        ("lee", "bob"),
        ("lee", "lee"),
        ("lee", "other"),
        ("ada", "ada"),
    ] {
        assert!(send(&path, command(&initial, actor, assign(peer))).is_err());
    }
    let offer = command(&initial, "lee", assign("ada"));
    let receipt = send(&path, offer.clone()).unwrap();
    let mut b = show(&path).unwrap();
    assert_eq!(b.remaining, initial.remaining);
    assert_eq!(b.tasks["join"].owner, None);
    assert_eq!(b.tasks["join"].epoch, 0);
    assert_eq!(b.tasks["join"].status, Status::Blocked);
    assert_eq!(send(&path, offer).unwrap(), receipt);
    assert!(apply(&mut b, "ada", claim("join"), "").is_err());
    apply(&mut b, "ada", claim("build"), "").unwrap();
    assert!(
        apply(
            &mut b,
            "lee",
            json!({"type":"assign","task":"build","peer":"bob"}),
            ""
        )
        .is_err()
    );
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    apply(
        &mut b,
        "lee",
        json!({"type":"approve","task":"build","epoch":1,"plan":4}),
        "5",
    )
    .unwrap();
    apply(&mut b, "ada", finish("build"), "5").unwrap();
    assert_eq!(b.tasks["join"].status, Status::Ready);
    assert_eq!(b.tasks["join"].assignment.as_ref().unwrap().revision, 2);
    apply(&mut b, "ada", claim("join"), "").unwrap();
    assert_eq!(b.tasks["join"].epoch, 1);
    assert!(b.tasks["join"].assignment.is_none());
    assert!(apply(&mut b, "lee", json!({"type":"unassign","task":"join"}), "").is_err());
}

#[test]
fn withdrawing_the_last_offer_leaves_room_to_claim_and_finish() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    let mut b = create(&path, graph()).unwrap();
    let offer = json!({"type":"assign","task":"build","peer":"ada"});
    let withdraw = json!({"type":"unassign","task":"build"});
    for _ in 0..MAX_ASSIGNMENTS {
        apply(&mut b, "lee", offer.clone(), "").unwrap();
        assert!(apply(&mut b, "ada", withdraw.clone(), "").is_err());
        apply(&mut b, "lee", withdraw.clone(), "").unwrap();
    }
    assert!(apply(&mut b, "lee", offer, "").is_err());
    assert!(b.inbox("ada", &b.board, 0).unwrap().entries.is_empty());
    assert_eq!(b.remaining, b.attempts);
    apply(&mut b, "bob", claim("build"), "").unwrap();
    assert_eq!(b.remaining, b.attempts - 1);
    apply(&mut b, "bob", plan("build", 1), "5").unwrap();
    let approval = json!({"type":"approve","task":"build","epoch":1,"plan":b.revision});
    apply(&mut b, "lee", approval, "5").unwrap();
    apply(&mut b, "bob", finish("build"), "5").unwrap();
    assert_eq!(b.tasks["build"].status, Status::Completed);
}

#[test]
fn model_limits_require_a_first_lead_decision_and_work_owned_reservations() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("board");
    let init = create(&dir, graph()).unwrap();
    assert!(
        serde_json::to_value(&init)
            .unwrap()
            .get("remaining_models")
            .is_none()
    );
    let limit = json!({"type":"limit_models","budget":{"requests":17,"cost_microusd":10}});
    assert!(send(&dir, command(&init, "ada", limit.clone())).is_err());
    send(&dir, command(&init, "lee", limit.clone())).unwrap();
    let b = show(&dir).unwrap();
    assert!(send(&dir, command(&b, "lee", limit)).is_err());
    send(&dir, command(&b, "ada", claim("build"))).unwrap();
    let reservation = json!({"type":"reserve_models","task":"build","epoch":1,"budget":{"requests":1,"cost_microusd":0}});
    assert!(send(&dir, command(&show(&dir).unwrap(), "ada", reservation)).is_err());
    assert_eq!(show(&dir).unwrap().revision, 3);
}

#[cfg(all(feature = "guest", feature = "deepseek"))]
#[test]
fn racing_work_claims_cannot_spend_the_same_model_allowance() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    let init = create(&path, graph()).unwrap();
    let limit = json!({"type":"limit_models","budget":{"requests":34,"cost_microusd":100}});
    send(&path, command(&init, "lee", limit)).unwrap();
    let [a, b] = [("ada", "build"), ("bob", "test")].map(|(actor, task)| {
        send(&path, command(&show(&path).unwrap(), actor, claim(task))).unwrap();
        budget::Claim::pin(
            &path,
            task,
            ModelBudget {
                requests: 17,
                cost_microusd: 60,
            },
            &tmp.path().join("repo"),
        )
        .unwrap()
    });
    let barrier = std::sync::Barrier::new(2);
    let results = std::thread::scope(|s| {
        [(&a, "left"), (&b, "right")]
            .map(|(bound, key)| {
                let gate = &barrier;
                s.spawn(move || {
                    gate.wait();
                    bound.admit(key, true).is_ok()
                })
            })
            .map(|h| h.join().unwrap())
    });
    assert_ne!(results[0], results[1]);
    for ((bound, key), won) in [(&a, "left"), (&b, "right")].into_iter().zip(results) {
        assert_eq!(bound.admit(key, true).is_ok(), won);
        assert_eq!(bound.admit(key, false).is_ok(), won);
    }
    let b = show(&path).unwrap();
    assert_eq!(b.revision, 5);
    assert_eq!(
        b.remaining_models,
        Some(ModelBudget {
            requests: 17,
            cost_microusd: 40
        })
    );
}

#[cfg(feature = "guest")]
#[test]
fn inbox_review_recovers_the_same_admission_and_report_after_each_crash() {
    use crate::review;
    use std::env;
    if let Some(dir) = env::var_os("KAJI_INBOX_CUT") {
        let digest = env::var("KAJI_INBOX_DIGEST").unwrap();
        if env::var("KAJI_INBOX_WATCH").unwrap() == "true" {
            let until = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 30;
            review::watch_inbox(Path::new(&dir), &digest, until).unwrap();
        } else {
            review::decide(Path::new(&dir), &digest, review::Action::Run).unwrap();
        }
        panic!("did not interrupt delivery");
    }
    for watch in [false, true] {
        recover_inbox_review(watch);
    }
}

#[cfg(feature = "guest")]
fn recover_inbox_review(watch: bool) {
    use crate::review::{self, Action::Run, Outcome};
    use std::{env, fs};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("board");
    let repo = tmp.path().join("repo");
    let state = tmp.path().join("assignment");
    let second = tmp.path().join("second");
    fs::create_dir(&repo).unwrap();
    fs::write(repo.join("index"), "private excerpt").unwrap();
    fs::write(
        tmp.path().join("ada.kaji"),
        r#"{
        let file=kaji.file(kaji.payload("message")).await?;
        Ok((kaji.payload("sender"),kaji.read_at(file,1,1).await?))
    }"#,
    )
    .unwrap();
    let initial = create(&dir, graph()).unwrap();
    let waiting = watch.then(|| {
        review::start_inbox(
            &state,
            &repo,
            tmp.path(),
            "ada",
            review::InboxWatch {
                dir: dir.clone(),
                board: initial.board.clone(),
                after: initial.revision,
                sender: "lee".into(),
            },
            vec!["index".into()],
        )
        .unwrap()
    });
    let message = json!({"type":"message","to":"ada","text":"index"});
    send(&dir, command(&initial, "lee", message.clone())).unwrap();
    let stage = |path: &Path| {
        review::start_message(
            path,
            &repo,
            tmp.path(),
            "ada",
            review::Message {
                dir: dir.clone(),
                board: initial.board.clone(),
                revision: 2,
            },
            vec!["index".into()],
        )
    };
    let first = waiting.unwrap_or_else(|| stage(&state).unwrap());
    let other = stage(&second).unwrap();
    let before = show(&dir).unwrap();
    let forged = json!({"type":"admit_review","message":2,"session":first.view.session});
    assert!(send(&dir, command(&before, "ada", forged)).is_err());
    let cut = |at: &str| {
        let out=std::process::Command::new(env::current_exe().unwrap())
            .args(["--exact","fix::team::tests::inbox_review_recovers_the_same_admission_and_report_after_each_crash"])
            .env("KAJI_INBOX_CUT",&state)
            .env("KAJI_INBOX_WATCH",watch.to_string())
            .env("KAJI_INBOX_DIGEST",&first.digest)
            .env("KAJI_TEST_CUT",at)
            .output().unwrap();
        assert_eq!(out.status.code(), Some(71), "{at} {out:?}");
    };
    let deliveries = |board: &Board| {
        serde_json::to_value(board.deliveries("ada", &initial.board).unwrap()).unwrap()
    };
    cut("before-3");
    let stored = show(&dir).unwrap();
    assert_eq!(stored.revision, 2);
    assert_eq!(
        deliveries(&stored),
        json!([{"message":2,"status":"stored","revision":2}])
    );
    cut("after-3");
    assert!(matches!(
        review::show(&state).unwrap().view.outcome,
        Outcome::Ready
    ));
    let admitted = show(&dir).unwrap();
    assert_eq!(admitted.revision, 3);
    let admission =
        json!({"message":2,"status":"admitted","revision":3,"session":first.view.session});
    assert_eq!(deliveries(&admitted), json!([admission]));
    assert!(
        matches!(&admitted.log[1].request.action,Action::AdmitReview{message:2,session} if session==&first.view.session)
    );
    assert!(!admitted.processed(2));
    assert!(review::decide(&second, &other.digest, Run).is_err());
    assert!(stage(&tmp.path().join("third")).is_err());
    send(&dir, command(&admitted, "bob", message)).unwrap();
    let both = json!([admission, {"message":4,"status":"stored","revision":4}]);
    cut("before-2");
    assert_eq!(deliveries(&show(&dir).unwrap()), both);
    cut("after-2");
    let board = show(&dir).unwrap();
    assert_eq!(board.revision, 4);
    assert_eq!(deliveries(&board), both);
    assert!(
        !serde_json::to_string(&board)
            .unwrap()
            .contains("private excerpt")
    );
    assert_eq!(
        board.inbox("ada", &initial.board, 0).unwrap().entries.len(),
        2
    );
    assert!(
        board
            .inbox("lee", &initial.board, 0)
            .unwrap()
            .entries
            .is_empty()
    );
    send(
        &dir,
        command(&board, "ada", json!({"type":"processed","message":2})),
    )
    .unwrap();
    assert_eq!(
        deliveries(&show(&dir).unwrap()),
        json!([
            {"message":2,"status":"processed","revision":5,"session":first.view.session},
            {"message":4,"status":"stored","revision":4}
        ])
    );
    fs::rename(&dir, tmp.path().join("offline")).unwrap();
    fs::remove_file(repo.join("index")).unwrap();
    let saved = review::decide(&state, &first.digest, Run).unwrap();
    assert_eq!(saved.view.revision, 2);
    let Outcome::Reported {
        result: Ok(value),
        calls: 2,
        ..
    } = saved.view.outcome
    else {
        panic!("missing report")
    };
    assert_eq!(value[0], "lee");
    assert_eq!(value[1]["text"], "private excerpt");
    assert_eq!(review::history(&state).unwrap().len(), 2);
}

#[test]
fn actor_context_budgets_whole_escaped_messages_after_search() {
    let mut b = Board::new(graph()).unwrap();
    let send = |b: &mut Board, text: String| {
        apply(
            b,
            "lee",
            json!({"type":"message","to":"ada","text":text}),
            "",
        )
        .unwrap();
    };
    for i in 0..10 {
        send(&mut b, format!("item-{i}"));
    }
    let view = b.context("ada", &b.board, None).unwrap();
    assert_eq!(view["omitted"], 2);
    assert_eq!(view["messages"][0]["text"], "item-2");
    let large = format!("x{}", "\n".repeat(2047));
    send(&mut b, large.clone());
    send(&mut b, large.clone());
    let view = b.context("ada", &b.board, None).unwrap();
    assert!(serde_json::to_vec(&view).unwrap().len() <= 8192);
    assert_eq!(view["omitted"], 11);
    assert_eq!(view["messages"][0]["text"], large);
    let view = b.context("ada", &b.board, Some("item-0")).unwrap();
    assert_eq!(view["omitted"], 0);
    assert_eq!(view["messages"][0]["text"], "item-0");
    assert!(b.context("ada", "wrong", None).is_err());
    assert!(b.context("ada", &b.board, Some(" ")).is_err());
}

#[test]
fn revoking_a_reviewer_preserves_spend_and_fences_the_old_claim() {
    let mut spec = graph();
    spec.peers.push("eve".into());
    spec.tasks[1].reviewer = Some("bob".into());
    spec.verifications = Some(VerificationLimits {
        total: 2,
        concurrent: 1,
    });
    let mut b = Board::new(spec).unwrap();
    let revoke = json!({"type":"revoke","peer":"bob"});
    let replace = json!({"type":"replace_reviewer","task":"build","peer":"eve"});
    assert!(apply(&mut b, "lee", replace.clone(), "").is_err());
    apply(&mut b, "ada", claim("build"), "").unwrap();
    apply(&mut b, "ada", plan("build", 1), "5").unwrap();
    apply(
        &mut b,
        "lee",
        json!({"type":"approve","task":"build","epoch":1,"plan":3}),
        "5",
    )
    .unwrap();
    let view = b.context("bob", &b.board, None).unwrap();
    assert_eq!(view["assignments"]["build"]["plan"], 3);
    assert!(!view.to_string().contains("/fix"));
    assert!(apply(&mut b, "ada", revoke.clone(), "").is_err());
    apply(&mut b, "lee", revoke, "").unwrap();
    assert!(b.context("bob", &b.board, None).is_err());
    assert!(apply(&mut b, "ada", claim("build"), "").is_err());
    assert!(apply(&mut b, "ada", replace.clone(), "").is_err());
    apply(&mut b, "lee", replace, "").unwrap();
    assert!(apply(&mut b, "eve", claim("build"), "").is_err());
    apply(&mut b, "ada", claim("build"), "").unwrap();
    assert!(apply(&mut b, "ada", plan("build", 1), "5").is_err());
    apply(&mut b, "ada", plan("build", 2), "6").unwrap();
    let view = b.context("eve", &b.board, None).unwrap();
    assert_eq!(view["assignments"]["build"]["plan"], b.revision);
    assert_eq!(view["assignments"]["build"]["epoch"], 2);
    assert!(view["messages"].as_array().unwrap().is_empty());
    let limits = b.verifications.as_ref().unwrap();
    assert_eq!(limits.active, [3]);
    assert_eq!(limits.remaining, 1);
    assert_eq!(b.remaining, 2);
    apply(
        &mut b,
        "lee",
        json!({"type":"settle","plan":3,"digest":"b".repeat(64)}),
        "5",
    )
    .unwrap();
    assert!(b.verifications.unwrap().active.is_empty());
}

#[test]
fn a_replacement_reviewer_only_receives_the_new_request_after_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    let mut spec = graph();
    spec.peers.push("eve".into());
    spec.tasks[1].reviewer = Some("bob".into());
    let mut b = create(&path, spec).unwrap();
    let request = |b: &mut Board, epoch, session: &str| {
        apply(b, "ada", claim("build"), "").unwrap();
        apply(b, "ada", plan("build", epoch), session).unwrap();
        let plan = b.revision;
        let approve = json!({"type":"approve","task":"build","epoch":epoch,"plan":plan});
        apply(b, "lee", approve, session).unwrap();
        let ask = json!({"type":"request_review","task":"build","epoch":epoch,"plan":plan,"digest":"b".repeat(64)});
        apply(b, "ada", ask, session).unwrap();
        json!({"type":"review","task":"build","epoch":epoch,"plan":plan,"digest":"b".repeat(64)})
    };
    let stale = request(&mut b, 1, "5");
    persist_receipts(&path, &b.log);
    let lead = |action| send(&path, command(&show(&path).unwrap(), "lee", action));
    lead(json!({"type":"revoke","peer":"bob"})).unwrap();
    lead(json!({"type":"assign","task":"build","peer":"ada"})).unwrap();
    let replace = |peer: &str| json!({"type":"replace_reviewer","task":"build","peer":peer});
    assert!(lead(replace("ada")).is_err());
    lead(replace("eve")).unwrap();
    let mut b = show(&path).unwrap();
    assert!(b.inbox("eve", &b.board, 0).unwrap().entries.is_empty());
    let prior = b.log.len();
    let current = request(&mut b, 2, "6");
    persist_receipts(&path, &b.log[prior..]);
    let b = show(&path).unwrap();
    let inbox = b.inbox("eve", &b.board, 0).unwrap();
    assert_eq!(inbox.entries.len(), 1);
    assert_eq!(inbox.entries[0].revision, b.revision);
    assert!(send(&path, command(&b, "eve", stale)).is_err());
    send(&path, command(&b, "eve", current)).unwrap();
    let mut b = show(&path).unwrap();
    let mut done = finish("build");
    done["epoch"] = json!(2);
    apply(&mut b, "ada", done, "6").unwrap();
    persist_receipts(&path, &b.log[b.log.len() - 1..]);
    assert_eq!(
        show(&path).unwrap().tasks["build"].status,
        Status::Completed
    );
}
