//! Exercise the team and the actual proposed patch across process boundaries.
use super::Fixture;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

fn cli(board: &Path, verb: &str, request: Option<&Value>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
    command
        .env_clear()
        .args(["team", verb])
        .arg(board)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(req) = request {
        let file = board.with_extension(format!("{}.json", req["id"].as_str().unwrap()));
        fs::write(&file, serde_json::to_vec(req).unwrap()).unwrap();
        command.arg(file);
    }
    command
}

fn ok(board: &Path, verb: &str, request: Option<&Value>) -> Value {
    let out = cli(board, verb, request).output().unwrap();
    assert!(out.status.success(), "{request:?} {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn trace(dir: &Path, who: &str, id: &str, flags: &[&str]) -> (Vec<u8>, Value) {
    let out = cli(dir, "trace", None)
        .args([who, id])
        .args(flags)
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let view: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        view,
        json!({"v":1,"kind":"team_trace","through":view["through"],
        "older":null,"events":view["events"],"blake3":view["blake3"]})
    );
    for key in ["through", "blake3"] {
        let value = view[key].as_str().unwrap();
        assert!(value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    (out.stdout, view)
}

fn transfer_board(dir: &Path) -> String {
    let created = ok(
        dir,
        "create",
        Some(
            &json!({"id":"start","lead":"lee","peers":["ada","bob"],"attempts":1,
            "tasks":[{"id":"task","requires":[]}]}),
        ),
    );
    created["board"].as_str().unwrap().to_owned()
}

fn team_inbox(dir: &Path, actor: &str, board: &str) -> Value {
    let out = cli(dir, "inbox", None)
        .args([actor, board, "0"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn handoff(board: &str, revision: u64) -> Value {
    json!({"id":"handoff","actor":"lee","board":board,"expected":revision,
        "action":{"type":"transfer_lead","successor":"sam"}})
}

#[test]
fn lead_transfer_requires_authority_and_revision_and_replays_the_receipt() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("board");
    let board = transfer_board(&dir);
    let request = handoff(&board, 1);
    let before = ok(&dir, "show", None);
    let mut peer = request.clone();
    peer["actor"] = json!("ada");
    for invalid in [handoff(&board, 0), peer] {
        let out = cli(&dir, "send", Some(&invalid)).output().unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{invalid} {out:?}"
        );
        assert_eq!(ok(&dir, "show", None), before);
    }

    let receipt = ok(&dir, "send", Some(&request));
    assert_eq!(receipt["revision"], 2);
    let after = ok(&dir, "show", None);
    assert_eq!(after["lead"], "sam");
    assert_eq!(after["peers"], json!(["ada", "bob"]));
    assert_eq!(ok(&dir, "send", Some(&request)), receipt);
    assert_eq!(ok(&dir, "show", None), after);
    let mut changed = request.clone();
    changed["action"]["successor"] = json!("other");
    let mut invalid = vec![changed];
    for actor in ["lee", "ada"] {
        invalid.push(json!({"id":"next","actor":actor,"board":board,"expected":2,
            "action":{"type":"transfer_lead","successor":"other"}}));
    }
    for actor in ["lee", "sam"] {
        invalid.push(
            json!({"id":"claim","actor":actor,"board":board,"expected":2,
            "action":{"type":"claim","task":"task"}}),
        );
        invalid.push(
            json!({"id":"offer","actor":"sam","board":board,"expected":2,
            "action":{"type":"assign","task":"task","peer":actor}}),
        );
    }
    for request in invalid {
        let out = cli(&dir, "send", Some(&request)).output().unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{request} {out:?}"
        );
        assert_eq!(ok(&dir, "show", None), after);
    }
}

#[test]
fn lead_transfer_preserves_the_pending_offer_for_the_peer_to_claim() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("board");
    let board = transfer_board(&dir);
    let request = json!({"id":"offer","board":board,"actor":"lee","expected":1,
        "action":{"type":"assign","task":"task","peer":"ada"}});
    let offer = ok(&dir, "send", Some(&request));
    assert_eq!(team_inbox(&dir, "ada", &board)["entries"], json!([offer]));
    ok(&dir, "send", Some(&handoff(&board, 2)));
    assert_eq!(team_inbox(&dir, "ada", &board)["entries"], json!([offer]));
    assert_eq!(
        ok(&dir, "show", None)["tasks"]["task"]["assignment"],
        json!({"peer":"ada","revision":2})
    );
    let claim = json!({"id":"claim","board":board,"actor":"ada","expected":3,
        "action":{"type":"claim","task":"task"}});
    ok(&dir, "send", Some(&claim));
    let after = ok(&dir, "show", None);
    assert_eq!(after["tasks"]["task"]["owner"], "ada");
    assert!(after["tasks"]["task"].get("assignment").is_none());
}

#[test]
fn lead_transfer_does_not_reassign_old_lead_direct_mail() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("board");
    let board = transfer_board(&dir);
    let message = |expected: u64, actor: &str, to: &str, text: &str| {
        let request = json!({"id":format!("msg-{expected}"),"board":board,"actor":actor,
            "expected":expected,"action":{"type":"message","to":to,"text":text}});
        ok(&dir, "send", Some(&request))
    };
    let outgoing = message(1, "lee", "ada", "old outgoing");
    let incoming = message(2, "ada", "lee", "old incoming");
    assert_eq!(
        team_inbox(&dir, "ada", &board)["entries"],
        json!([outgoing])
    );
    assert_eq!(
        team_inbox(&dir, "lee", &board)["entries"],
        json!([incoming])
    );
    ok(&dir, "send", Some(&handoff(&board, 3)));
    assert_eq!(team_inbox(&dir, "sam", &board)["entries"], json!([]));
    assert_eq!(team_inbox(&dir, "ada", &board)["entries"], json!([]));
    let old_inbox = cli(&dir, "inbox", None)
        .args(["lee", board.as_str(), "0"])
        .output()
        .unwrap();
    assert!(!old_inbox.status.success() && old_inbox.stdout.is_empty());
    let after = ok(&dir, "show", None);
    assert_eq!(after["log"][0], outgoing);
    assert_eq!(after["log"][1], incoming);
    let current = message(4, "sam", "ada", "new outgoing");
    assert_eq!(team_inbox(&dir, "ada", &board)["entries"], json!([current]));
}

#[cfg(feature = "terminal")]
#[test]
fn team_terminal_refreshes_the_selected_task_without_mutating_the_board() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("board");
    let init = json!({"id":"start","lead":"lee","peers":["ada","bob"],"attempts":2,
        "tasks":[{"id":"zeta","requires":[]},{"id":"alpha","requires":[]}]});
    let created = ok(&dir, "create", Some(&init));
    let board = created["board"].as_str().unwrap();
    let message = json!({"id":"private","board":board,"actor":"lee","expected":1,
        "action":{"type":"message","to":"ada","text":"PRIVATE_MESSAGE_SENTINEL"}});
    ok(&dir, "send", Some(&message));
    let before = ok(&dir, "show", None);
    let assign = json!({"id":"offer","board":board,"actor":"lee","expected":2,
        "action":{"type":"assign","task":"zeta","peer":"ada"}});
    let request = tmp.path().join("offer.json");
    fs::write(&request, assign.to_string()).unwrap();

    let out = Command::new("python3")
        .current_dir(tmp.path())
        .env_clear()
        .env("TERM", "xterm-256color")
        .arg("-c")
        .arg(concat!(
            include_str!("../terminal.py"),
            "\n",
            include_str!("team_terminal.py")
        ))
        .arg(env!("CARGO_BIN_EXE_kaji"))
        .arg(&dir)
        .arg(board)
        .arg(&request)
        .output()
        .unwrap();
    assert!(out.status.success(), "PTY regression failed: {out:?}");
    let receipt: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(receipt["revision"], 3);
    let mut expected = before;
    expected["revision"] = json!(3);
    expected["tasks"]["zeta"]["assignment"] = json!({"peer":"ada","revision":3});
    expected["log"].as_array_mut().unwrap().push(receipt);
    assert_eq!(ok(&dir, "show", None), expected);
}

#[test]
fn team_trace_is_stable_scoped_and_revocation_checked() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("board");
    let other_dir = tmp.path().join("other-board");
    let init = json!({"id":"start","lead":"lee","peers":["ada","bob"],"attempts":2,
        "tasks":[{"id":"task","requires":[]}]});
    let created = ok(&dir, "create", Some(&init));
    let other = ok(&other_dir, "create", Some(&init));
    let board = created["board"].as_str().unwrap();
    let other_board = other["board"].as_str().unwrap();
    assert_ne!(board, other_board);
    let send = |actor: &str, expected: u64, action: Value| {
        ok(
            &dir,
            "send",
            Some(&json!({"id":format!("request-{expected}"),
            "board":board,"actor":actor,"expected":expected,"action":action})),
        )
    };
    let before = ok(&dir, "show", None);
    let (empty, view) = trace(&dir, "ada", board, &[]);
    assert_eq!(view["events"], json!([]));
    assert_eq!(trace(&dir, "ada", board, &[]).0, empty);
    assert_eq!(ok(&dir, "show", None), before);

    send(
        "lee",
        1,
        json!({"type":"message","to":"ada","text":"incoming"}),
    );
    send(
        "lee",
        2,
        json!({"type":"assign","task":"task","peer":"ada"}),
    );
    assert_eq!(trace(&dir, "ada", board, &[]).0, empty);
    send(
        "ada",
        3,
        json!({"type":"message","to":"bob","text":"outgoing"}),
    );
    let (first, first_view) = trace(&dir, "ada", board, &[]);
    assert_eq!(first_view["events"], json!([{"seq":1,"kind":"message"}]));
    let through = first_view["through"].as_str().unwrap();
    send(
        "bob",
        4,
        json!({"type":"message","to":"ada","text":"other"}),
    );
    send("lee", 5, json!({"type":"message","to":"bob","text":"else"}));
    assert_eq!(trace(&dir, "ada", board, &[]).0, first);
    send("ada", 6, json!({"type":"withdraw_message","message":4}));
    let (_, current) = trace(&dir, "ada", board, &[]);
    assert_ne!(current["blake3"], first_view["blake3"]);
    assert_eq!(
        current["events"],
        json!([
            {"seq":1,"kind":"message"},{"seq":2,"kind":"withdraw_message","link":1}
        ])
    );
    assert_eq!(trace(&dir, "ada", board, &["--through", through]).0, first);

    send("ada", 7, json!({"type":"processed","message":2}));
    send("ada", 8, json!({"type":"reply","message":2,"text":"reply"}));
    send("ada", 9, json!({"type":"claim","task":"task"}));
    send("ada", 10, json!({"type":"release","task":"task","epoch":1}));
    let before = ok(&dir, "show", None);
    let other_before = ok(&other_dir, "show", None);
    let (_, view) = trace(&dir, "ada", board, &[]);
    assert_eq!(
        view["events"],
        json!([
            {"seq":1,"kind":"message"}, {"seq":2,"kind":"withdraw_message","link":1},
            {"seq":3,"kind":"processed"}, {"seq":4,"kind":"reply","link":3},
            {"seq":5,"kind":"claim","task":1}, {"seq":6,"kind":"release","task":1}
        ])
    );
    assert_eq!(trace(&dir, "ada", board, &["--through", through]).0, first);

    let denied = |dir: &Path, args: &[&str]| {
        let out = cli(dir, "trace", None).args(args).output().unwrap();
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "{args:?} {out:?}"
        );
    };
    denied(&dir, &["bob", board, "--through", through]);
    denied(&other_dir, &["ada", other_board, "--through", through]);
    let unknown = "0".repeat(64);
    for args in [
        &[][..],
        &["ada"][..],
        &["unknown", board][..],
        &["ada", "0"][..],
        &["ada", board, "--through"][..],
        &["ada", board, "--through", "bad"][..],
        &["ada", board, "--through", &unknown][..],
        &["ada", board, "--unknown", through][..],
        &["ada", board, "--through", through, "extra"][..],
    ] {
        denied(&dir, args);
    }
    assert_eq!(ok(&dir, "show", None), before);
    assert_eq!(ok(&other_dir, "show", None), other_before);
    send("lee", 11, json!({"type":"revoke","peer":"ada"}));
    let after = ok(&dir, "show", None);
    denied(&dir, &["ada", board, "--through", through]);
    denied(&dir, &["ada", board]);
    assert_eq!(ok(&dir, "show", None), after);
}

#[test]
fn peer_context_stays_stable_and_forgets_revoked_senders() {
    for count in [1, 5, 20] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("team");
        let peers: Vec<_> = (0..count).map(|i| format!("peer{i}")).collect();
        let init = json!({"id":"start","lead":"lead","peers":peers,"attempts":1,
            "tasks":[{"id":"patch","requires":[]}]});
        let board = ok(&dir, "create", Some(&init));
        let id = board["board"].as_str().unwrap();
        let send = |actor: &str, expected: u64, action: Value| {
            let request = json!({"id":format!("req-{expected}"),"board":id,
                "actor":actor,"expected":expected,"action":action});
            ok(&dir, "send", Some(&request))
        };
        let context = |member: &str| {
            let mut cmd = cli(&dir, "context", None);
            cmd.args([member, id]);
            cmd
        };
        let render = |args: &[&str]| {
            let out = context("peer0").args(args).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            out.stdout
        };
        let parse = |bytes: &[u8]| serde_json::from_slice::<Value>(bytes).unwrap();
        let note = json!({"type":"message","to":"peer0","text":"CI [passed]"});
        let receipt = send("lead", 1, note.clone());
        assert_eq!(send("lead", 1, note), receipt);
        let bytes = render(&[]);
        let initial = parse(&bytes);
        assert_eq!(initial["v"], 1);
        assert_eq!(initial["omitted"], 0);
        let messages = &initial["messages"];
        assert_eq!(messages.as_array().unwrap().len(), 1);
        assert_eq!(messages[0]["revision"], receipt["revision"]);
        assert_eq!(messages[0]["from"], "lead");
        assert_eq!(messages[0]["text"], "CI [passed]");
        if count == 1 {
            continue;
        }

        // Each other recipient receives a private message and has their
        // own view. Neither the text nor the global revision enters peer0's.
        let mut revision = 2;
        for peer in &peers[1..] {
            send(
                "lead",
                revision,
                json!({"type":"message","to":peer,"text":format!("only {peer}")}),
            );
            revision += 1;
            let out = context(peer).output().unwrap();
            assert!(out.status.success());
            let view = parse(&out.stdout);
            assert_eq!(view["messages"].as_array().unwrap().len(), 1);
            assert_eq!(view["messages"][0]["text"], format!("only {peer}"));
        }
        assert_eq!(render(&[]), bytes);

        let conflict = json!({"type":"message","to":"peer0","text":"CI [failed]"});
        send("peer1", revision, conflict);
        let search = ["--search", "[failed]"];
        assert_eq!(parse(&render(&[]))["messages"].as_array().unwrap().len(), 2);
        let found = parse(&render(&search));
        assert_eq!(found["messages"].as_array().unwrap().len(), 1);
        assert_eq!(found["messages"][0]["from"], "peer1");
        assert_eq!(found["messages"][0]["text"], "CI [failed]");

        send(
            "lead",
            revision + 1,
            json!({"type":"revoke","peer":"peer1"}),
        );
        assert_eq!(&parse(&render(&[]))["messages"], messages);
        assert_eq!(parse(&render(&search))["messages"], json!([]));
        let denied = context("peer1").output().unwrap();
        assert!(!denied.status.success() && denied.stdout.is_empty());
    }
}

#[test]
fn verification_slots_survive_replay_and_release_until_the_fix_settles() {
    use kaji_runtime::fix::{self, Decision, Review};

    let f = Fixture::new();
    let first = f.propose();
    let left = Path::new(&f.state);
    let right = f.root.with_file_name("other-fix");
    let second = fix::propose(
        &f.root,
        &right,
        super::PATCH.into(),
        vec!["/usr/bin/false".into()],
    )
    .unwrap();
    let dir = f.root.with_file_name("team");
    let init = ok(
        &dir,
        "create",
        Some(&json!({
            "id":"start","lead":"lee","peers":["ada","bob"],"attempts":3,
            "verifications":{"total":2,"concurrent":1},
            "tasks":[{"id":"a","requires":[]},{"id":"b","requires":[]}]
        })),
    );
    let req = |actor: &str, expected: u64, action: Value| {
        json!({"id":format!("req-{expected}"),"board":init["board"],
            "actor":actor,"expected":expected,"action":action})
    };
    let send = |r: &Value| ok(&dir, "send", Some(r));
    let denied = |r: &Value| {
        let out = cli(&dir, "send", Some(r)).output().unwrap();
        assert!(!out.status.success(), "{r}");
    };
    send(&req("ada", 1, json!({"type":"claim","task":"a"})));
    send(&req("bob", 2, json!({"type":"claim","task":"b"})));
    send(&req(
        "ada",
        3,
        json!({"type":"plan","task":"a","epoch":1,"text":"first",
            "fix_dir":left,"digest":first["digest"]}),
    ));
    send(&req(
        "bob",
        4,
        json!({"type":"plan","task":"b","epoch":1,"text":"second",
            "fix_dir":right,"digest":second.digest}),
    ));
    let approve = |rev, task: &str, plan| {
        req(
            "lee",
            rev,
            json!({"type":"approve","task":task,"epoch":1,"plan":plan}),
        )
    };
    let request = approve(5, "a", 4);
    assert_eq!(send(&request), send(&request));
    denied(&approve(6, "b", 5));
    // Exhaust direct messages while one slot is reserved. Each send
    // reopens the same durable board, including the old 128-entry boundary.
    let message = |rev| {
        req(
            "ada",
            rev,
            json!({"type":"message","to":"bob","text":"progress"}),
        )
    };
    let mut rev = 6;
    for _ in 0..128 {
        let request = serde_json::from_value(message(rev)).unwrap();
        rev = fix::team::send(&dir, request).unwrap().revision;
    }
    denied(&message(rev));
    assert_eq!(send(&message(6))["revision"], 7);
    send(&req("bob", rev, json!({"type":"processed","message":7})));
    send(&req(
        "bob",
        rev + 1,
        json!({"type":"reply","message":7,"text":"seen"}),
    ));
    send(&req(
        "lee",
        rev + 2,
        json!({"type":"release","task":"a","epoch":1}),
    ));
    denied(&approve(rev + 3, "b", 5));
    let settle = |digest: &str| {
        req(
            "lee",
            rev + 3,
            json!({"type":"settle","plan":4,"digest":digest}),
        )
    };
    let view = Review::show(left).unwrap();
    view.request_stop(left).unwrap();
    denied(&settle(&view.digest));
    let result = fix::decide(left, &view.digest, Decision::Verify).unwrap();
    let release = settle(&result.digest);
    let receipt = send(&release);
    assert_eq!(receipt["settled"]["session"], first["session"]);
    assert_eq!(send(&release), receipt);
    send(&approve(rev + 4, "b", 5));
    let state = ok(&dir, "show", None);
    assert_eq!(state["verifications"]["remaining"], 0);
    assert_eq!(state["verifications"]["active"], json!([5]));
    assert_eq!(state["tasks"]["a"]["status"], "ready");
    f.original();
}

#[test]
fn deliveries_track_the_recipient_without_repeating_private_content() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("board");
    let created = ok(
        &dir,
        "create",
        Some(&json!({
            "id":"start","lead":"lee","peers":["ada","bob"],"attempts":1,
            "tasks":[{"id":"test","requires":[]}]
        })),
    );
    let board = created["board"].as_str().unwrap();
    let send = |actor: &str, expected: u64, action: Value| {
        ok(
            &dir,
            "send",
            Some(&json!({
                "id":format!("r{expected}"),"board":board,"actor":actor,"expected":expected,"action":action
            })),
        )
    };
    let read = |member: &str| {
        let out = cli(&dir, "deliveries", None)
            .args([member, board])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(out.stderr.is_empty());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    send(
        "lee",
        1,
        json!({"type":"message","to":"ada","text":"private question"}),
    );
    send(
        "lee",
        2,
        json!({"type":"message","to":"bob","text":"other mail"}),
    );
    assert_eq!(
        read("ada"),
        json!([{"message":2,"status":"stored","revision":2}])
    );
    send("ada", 3, json!({"type":"processed","message":2}));
    assert_eq!(
        read("ada"),
        json!([{"message":2,"status":"processed","revision":4}])
    );
    send(
        "ada",
        4,
        json!({"type":"reply","message":2,"text":"private reply"}),
    );
    assert_eq!(
        read("ada"),
        json!([{"message":2,"status":"replied","revision":5}])
    );
    assert_eq!(
        read("bob"),
        json!([{"message":3,"status":"stored","revision":3}])
    );
    assert_eq!(read("lee"), json!([]));
    for args in [["ada", "0"], ["unknown", board]] {
        let out = cli(&dir, "deliveries", None).args(args).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
    }
    assert_eq!(ok(&dir, "show", None)["revision"], 5);
}

#[test]
fn peers_race_then_one_verified_completion_unlocks_the_dependent_task() {
    let f = Fixture::new();
    let dir = f.root.with_file_name("team");
    let init = ok(
        &dir,
        "create",
        Some(&json!({
            "id":"start","lead":"lead","peers":["ada","bob","cy"],"attempts":4,
            "verifications":{"total":2,"concurrent":1},
            "tasks":[{"id":"patch","requires":[],"reviewer":"cy"},{"id":"followup","requires":["patch"]}]
        })),
    );
    let request = |id: &str, actor: &str, expected: u64, action: Value| {
        json!({
            "id":id,"board":init["board"],"actor":actor,"expected":expected,"action":action
        })
    };
    let send = |r: &Value| ok(&dir, "send", Some(r));
    let show = || ok(&dir, "show", None);
    let claims = ["ada", "bob"].map(|who| {
        cli(
            &dir,
            "send",
            Some(&request(
                who,
                who,
                1,
                json!({"type":"claim","task":"patch"}),
            )),
        )
        .spawn()
        .unwrap()
    });
    let results = claims.map(|c| c.wait_with_output().unwrap());
    assert_eq!(
        results.iter().filter(|o| o.status.success()).count(),
        1,
        "{results:?}"
    );
    let board = show();
    assert_eq!(board["remaining"], 3);
    let owner = board["tasks"]["patch"]["owner"].as_str().unwrap();
    let peer = if owner == "ada" { "bob" } else { "ada" };
    #[cfg(not(feature = "author"))]
    let proposal = f.propose();
    #[cfg(feature = "author")]
    let (f, proposal) = {
        let mut f = f;
        let draft = super::author::draft(&f);
        fs::write(&f.patch, r#"{"before":"wrong","after":"right"}"#).unwrap();
        let proposal = f.ok(
            "generate",
            &[draft["digest"].as_str().unwrap(), "--reply", &f.patch],
        );
        f.state.push_str("/fix");
        (f, proposal)
    };
    let plan = |text: &str| {
        json!({"type":"plan","task":"patch","epoch":1,"text":text,
        "fix_dir":f.state,"digest":proposal["digest"]})
    };
    send(&request("first", owner, 2, plan("Change answer")));
    send(&request(
        "reject",
        "lead",
        3,
        json!({"type":"reject","task":"patch","epoch":1,"plan":3,"reason":"Explain the test"}),
    ));
    send(&request(
        "second",
        owner,
        4,
        plan("Change answer and verify test.py before and after"),
    ));
    let pending = show();
    fs::write(f.root.join("answer"), "changed during review\n").unwrap();
    let stale = request(
        "stale",
        "lead",
        5,
        json!({"type":"approve","task":"patch","epoch":1,"plan":5}),
    );
    assert!(
        !cli(&dir, "send", Some(&stale))
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(show(), pending);
    fs::write(f.root.join("answer"), "wrong\n").unwrap();
    send(&request(
        "approve",
        "lead",
        5,
        json!({"type":"approve","task":"patch","epoch":1,"plan":5}),
    ));
    let blocked = request(
        "blocked",
        peer,
        6,
        json!({"type":"claim","task":"followup"}),
    );
    assert!(
        !cli(&dir, "send", Some(&blocked))
            .output()
            .unwrap()
            .status
            .success()
    );
    let job = |op: &str, key: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .args(["job", op, &f.state, key])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let launch = job("start", proposal["digest"].as_str().unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let tested = loop {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let view = job("show", launch["id"].as_str().unwrap());
        if view["status"] == "failed" && std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none() {
            assert_eq!(
                view["review"]["steps"].as_array().unwrap().last().unwrap()["reason"],
                "sandbox unavailable"
            );
            assert_eq!(show()["tasks"]["followup"]["status"], "blocked");
            return;
        }
        if view["status"] == "awaiting_acceptance" {
            break view["review"].clone();
        }
        assert!(
            matches!(view["status"].as_str(), Some("running" | "uncertain"))
                && std::time::Instant::now() < deadline,
            "{view:?}"
        );
    };
    #[cfg(feature = "inspect")]
    review_candidate(&f);
    let accepted = f.ok("accept", &[tested["digest"].as_str().unwrap()]);
    let decision = |kind: &str| json!({"type":kind,"task":"patch","epoch":1,"plan":5,"digest":accepted["digest"]});
    assert_eq!(show()["verifications"]["active"], json!([5]));
    send(&request("submit", owner, 6, decision("request_review")));
    let awaiting = show();
    assert_eq!(awaiting["verifications"]["active"], json!([]));
    assert_eq!(awaiting["verifications"]["remaining"], 1);
    assert_eq!(awaiting["tasks"]["followup"]["status"], "blocked");
    assert_eq!(awaiting["tasks"]["patch"]["status"], "awaiting_review");

    let args = [
        f.state.as_str(),
        init["board"].as_str().unwrap(),
        "patch",
        "1",
        "5",
        "cy",
        accepted["digest"].as_str().unwrap(),
    ];
    let evidence = |args: [&str; 7]| cli(&dir, "evidence", None).args(args).output().unwrap();
    let out = evidence(args);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({
            "board":init["board"],"task":"patch","epoch":1,"plan":5,"reviewer":"cy",
            "digest":accepted["digest"],
            "proposal_hash":awaiting["tasks"]["patch"]["plan"]["verified"]["proposal_hash"],
            "patch":accepted["steps"][0]["proposal"]["patch"],
            "baseline":{"success":false,"timed_out":false,"code":1,"truncated":false},
            "candidate":{"success":true,"timed_out":false,"code":0,"truncated":false}
        })
    );
    let again = evidence(args);
    assert!(again.status.success());
    assert_eq!(again.stdout, out.stdout);
    let denied = |args| {
        let out = evidence(args);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    };
    for (index, wrong) in [
        (0, f.root.to_str().unwrap()),
        (1, accepted["session"].as_str().unwrap()),
        (2, "followup"),
        (3, "2"),
        (4, "3"),
        (5, owner),
        (6, tested["digest"].as_str().unwrap()),
    ] {
        let mut stale = args;
        stale[index] = wrong;
        denied(stale);
    }
    // A board receipt alone cannot supply evidence after the fix disappears.
    let moved = f.root.with_file_name("moved-fix");
    fs::rename(&f.state, &moved).unwrap();
    denied(args);
    fs::rename(&moved, &f.state).unwrap();
    assert_eq!(show(), awaiting);
    assert_eq!(f.ok("show", &[]), accepted);

    let review = request("inspect", "cy", 7, decision("review"));
    let ack = send(&review);
    assert_eq!(send(&review), ack);
    denied(args);
    let completion = request(
        "done",
        owner,
        8,
        json!({"type":"complete","task":"patch","epoch":1,
        "fix_dir":f.state,"digest":accepted["digest"]}),
    );
    let receipt = send(&completion);
    assert_eq!(receipt["completion"]["session"], accepted["session"]);
    // A lost reply and a restarted lead cannot deliver a second completion.
    assert_eq!(receipt, send(&completion));
    let after = show();
    assert_eq!(after["revision"], 9);
    assert_eq!(after["tasks"]["followup"]["status"], "ready");
    assert_eq!(
        after["log"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r.get("completion").is_some())
            .count(),
        1
    );
    send(&request(
        "next",
        peer,
        9,
        json!({"type":"claim","task":"followup"}),
    ));
    assert_eq!(show()["tasks"]["followup"]["owner"], peer);
    let inbox = |actor: &str, after: &str| {
        let out = cli(&dir, "inbox", None)
            .args([actor, init["board"].as_str().unwrap(), after])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let message = request(
        "notice",
        owner,
        10,
        json!({"type":"message","to":peer,"text":"Ready for followup"}),
    );
    assert_eq!(send(&message), send(&message));
    assert_eq!(inbox(peer, "0")["entries"].as_array().unwrap().len(), 1);
    assert_eq!(inbox(owner, "0")["entries"].as_array().unwrap().len(), 3);
    assert_eq!(inbox("lead", "6")["entries"], json!([receipt]));
    assert_eq!(inbox("lead", "11")["entries"], json!([]));
    let exported = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .args(["job", "collect", &f.state, launch["id"].as_str().unwrap()])
        .output()
        .unwrap();
    assert!(exported.status.success());
    assert!(exported.stdout.ends_with(b"-wrong\n+right\n"));
    assert_eq!(
        exported.stdout,
        proposal["steps"][0]["proposal"]["patch"]
            .as_str()
            .unwrap()
            .as_bytes()
    );
    f.original();
}

/// The reviewer only sees the candidate file selected by the operator.
/// Verification alone cannot release the patch.
#[cfg(feature = "inspect")]
fn review_candidate(f: &Fixture) {
    let catalog = f.root.with_file_name("catalog");
    let state = f.root.with_file_name("review");
    fs::create_dir(&catalog).unwrap();
    fs::write(
        catalog.join("answer.kaji"),
        r#"{ let hit=kaji.grep("right").await?; Ok(kaji.read(hit,1).await?) }"#,
    )
    .unwrap();
    let run = |op: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .current_dir(Path::new(&f.state).join("tree"))
            .args(["review", op])
            .arg(&state)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{op} {out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let ready = run(
        "start",
        &[catalog.to_str().unwrap(), "answer", "--file", "answer"],
    );
    let report = run("run", &[ready["digest"].as_str().unwrap()]);
    let result = &report["view"]["outcome"]["result"]["Ok"];
    assert_eq!(result["text"].as_str().unwrap().trim(), "right");
    assert_eq!(report, run("show", &[]));
    assert!(!f.call("patch", &[]).status.success());
}
