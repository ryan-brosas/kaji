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
fn invalid_inputs_do_not_create_a_board() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("board");
    for change in [
        json!({"peers":["lee"]}),
        json!({"peers":["bob","bob"]}),
        json!({"peers": ["a","b","c","d","e","f","g","h","i"]}),
        json!({"attempts":33}),
        json!({"attempts":2}),
        json!({"tasks":[]}),
        json!({"tasks":[{"id":"a","requires":["b"]}]}),
        json!({"tasks":[{"id":"a","requires":["b"]},{"id":"b","requires":["a"]}]}),
        json!({"tasks":[{"id":"a","requires":[]},{"id":"a","requires":[]}]}),
        json!({"tasks":[{"id":"a","requires":[]},{"id":"b","requires":["a","a"]}]}),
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
        .apply(req, |_, accepted| Ok(proof(session, accepted)))
        .map(drop)
}

fn plan(task: &str, epoch: u32) -> Value {
    json!({"type":"plan","task":task,"epoch":epoch,"text":"fix it","fix_dir":"/fix","digest":"a".repeat(64)})
}

fn finish(task: &str) -> Value {
    json!({"type":"complete","task":task,"epoch":1,"fix_dir":"/fix","digest":"b".repeat(64)})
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
    {
        let mut store = Store::open(&path, PROFILE).unwrap();
        for receipt in &b.log {
            let row = serde_json::to_vec(&(&receipt.request, receipt.proof())).unwrap();
            store.append(receipt.request.expected, &row).unwrap();
        }
    }
    let old = &b.log[6];
    assert!(old.completion.is_some());
    assert_eq!(&send(&path, old.request.clone()).unwrap(), old);
    let reopened = show(&path).unwrap();
    assert_eq!(reopened.log, b.log);
    assert_eq!(reopened.tasks["join"].status, Status::Ready);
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
    for _ in 0..MAX_LOG {
        apply(&mut b, "lee", message.clone(), "").unwrap();
    }
    assert!(apply(&mut b, "lee", message, "").is_err());
    assert_eq!(b.log.len(), MAX_LOG);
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
