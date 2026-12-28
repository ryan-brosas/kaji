//! Use only the public codec, with a real SQLite session and concurrent owner.
#![cfg(all(feature = "local", target_os = "linux"))]
use kaji_runtime::{
    protocol::{Connection, read_frame},
    session::{Command, CommandId, Session, SessionHandle},
};
use serde_json::{Value, json};
use std::{
    io::Read,
    pin::pin,
    task::{Context, Poll, Waker},
};

async fn open() -> (tempfile::TempDir, Session, Connection) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    let owner = Session::scripted_at(dir.clone(), "done".into())
        .await
        .unwrap();
    let connection = Connection::open(dir, owner.id()).await.unwrap();
    (root, owner, connection)
}

async fn exchange(connection: &Connection, raw: &[u8]) -> Value {
    let frame = read_frame(&mut raw.chain(&b"\n"[..])).unwrap().unwrap();
    let mut reply = Vec::new();
    connection.respond(frame, &mut reply).await.unwrap();
    assert_eq!(reply.last(), Some(&b'\n'));
    serde_json::from_slice(&reply).unwrap()
}

async fn request(c: &Connection, id: &str, body: Value) -> Value {
    exchange(
        c,
        &serde_json::to_vec(&json!({"id":id,"body":body})).unwrap(),
    )
    .await
}

#[tokio::test]
async fn published_exchange_follows_one_admission_while_the_owner_runs() {
    let (_dir, owner, connection) = open().await;
    let records = include_str!("../../../docs/releases/session-protocol.jsonl");
    assert_eq!(records.lines().count(), 10);
    let mut lines = records.lines();
    while let Some(line) = lines.next() {
        let expected: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        if expected["id"] == "retry" {
            owner
                .handle()
                .submit(
                    CommandId(u128::MAX),
                    Command::Ask {
                        text: "inspect".into(),
                    },
                )
                .await
                .unwrap();
        }
        let mut reply = exchange(&connection, line.as_bytes()).await;
        if expected["id"] == "h" {
            let instance = reply["ok"]["instance"].as_str().unwrap();
            assert_eq!(instance.len(), 16);
            assert!(instance.bytes().all(|c| c.is_ascii_hexdigit()));
            reply["ok"]["instance"] = expected["ok"]["instance"].clone();
        }
        assert_eq!(reply, expected, "{line}");
    }
    owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn negotiation_fails_closed_and_cannot_be_widened() {
    let (_dir, owner, c) = open().await;
    for (body, code) in [
        (json!({"op":"hello","major":2,"minor":0}), "incompatible"),
        (
            json!({"op":"hello","major":1,"minor":0,"required":["write"]}),
            "unsupported_feature",
        ),
        (json!({"op":"verify"}), "hello_required"),
    ] {
        assert_eq!(request(&c, "a", body).await, json!({"id":"a","error":code}));
    }
    let hello = json!({"op":"hello","major":1,"minor":0,"features":["verify"]});
    assert_eq!(
        request(&c, "a", hello.clone()).await["ok"]["features"],
        json!(["verify"])
    );
    assert_eq!(request(&c, "a", hello).await["error"], "already_ready");
    let receipt = json!({"op":"receipt","command":"10"});
    assert_eq!(request(&c, "a", receipt).await["error"], "feature_required");
    owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn malformed_records_never_echo_payloads_or_ambiguous_ids() {
    let (_dir, owner, c) = open().await;
    for raw in [
        b"\xffsecret".as_slice(),
        b"",
        b"[]",
        br#"{"id":"secret","\u0069d":"b","body":{}}"#,
        br#"{"id":"secret","body":{"op":"verify","\u006fp":"receipt"}}"#,
        br#"{"id":"secret","body":{"op":"hello","features":[["deep"]]}}"#,
        br#"{"id":"x\n","body":{"op":"verify"}}"#,
        &serde_json::to_vec(&json!({"id":"secret","body":{"op":"hello","features":vec!["x";33]}}))
            .unwrap(),
    ] {
        assert_eq!(
            exchange(&c, raw).await,
            json!({"id":null,"error":"invalid_record"})
        );
    }
    let hello = json!({"op":"hello","major":1,"minor":0,"features":["receipt"]});
    assert!(request(&c, "a", hello).await["ok"].is_object());
    for body in [
        json!({"op":"hello","major":"1","minor":0}),
        json!({"op":"verify","session":"secret"}),
        json!(["verify"]),
        json!(["receipt", "1"]),
        json!(["hello", 1, 0]),
        json!({"op":"hello","major":1,"minor":0,"features":"receipt"}),
        json!({"op":"receipt","command":10}),
        json!({"op":"receipt","command":"01"}),
        json!({"op":"receipt","command":"+1"}),
        json!({"op":"steer","text":"secret"}),
    ] {
        assert_eq!(
            request(&c, "q", body).await,
            json!({"id":"q","error":"invalid_record"})
        );
    }
    owner.shutdown().await.unwrap();
}

#[test]
fn outstanding_ids_survive_duplicates_and_are_released_on_cancellation_and_reply() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    rt.block_on(async {
        let (_dir, owner, c) = open().await;
        owner.shutdown().await.unwrap();
        let hello = json!({"op":"hello","major":1,"minor":0,"features":["verify"]});
        assert!(request(&c, "h", hello).await["ok"].is_object());

        // Keep the only blocking thread occupied so all 32 journal reads stay pending.
        let (release, wait) = std::sync::mpsc::channel();
        let worker = tokio::task::spawn_blocking(move || wait.recv());
        let ids: Vec<_> = (0..32).map(|i| i.to_string()).collect();
        let verify = |id| request(&c, id, json!({"op":"verify"}));
        let mut pending: Vec<_> = ids.iter().map(|id| Box::pin(verify(id))).collect();
        let mut cx = Context::from_waker(Waker::noop());
        for f in &mut pending {
            assert!(f.as_mut().poll(&mut cx).is_pending());
        }
        // Rejections must complete without waiting for a journal read.
        assert_eq!(
            pin!(verify("0")).poll(&mut cx),
            Poll::Ready(json!({"id":null,"error":"duplicate_id"}))
        );
        assert_eq!(
            pin!(verify("32")).poll(&mut cx),
            Poll::Ready(json!({"id":"32","error":"busy"}))
        );
        drop(pending.pop());
        release.send(()).unwrap();
        worker.await.unwrap().unwrap();
        assert!(verify("31").await["ok"].is_object());
        for (f, id) in pending.into_iter().zip(ids.iter()) {
            let reply = f.await;
            assert_eq!(reply["id"], *id);
            assert!(reply["ok"].is_object());
        }
        assert!(verify("0").await["ok"].is_object());
    });
}

#[cfg(feature = "daemon")]
mod control {
    use super::*;
    use kaji_runtime::session::{
        Change, Committed, Error, Feed, ModelProfile, OpenOptions, Response, Status, Target,
    };
    use std::{fs, sync::Arc, time::Duration};

    const INSTANCE: &str = "0123456789abcdef";

    async fn owner() -> (tempfile::TempDir, Arc<Session>, Connection) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let owner = Arc::new(
            Session::scripted_at(dir.clone(), "done".into())
                .await
                .unwrap(),
        );
        let c = Connection::for_owner(dir, owner.clone(), INSTANCE.into())
            .await
            .unwrap();
        (root, owner, c)
    }

    async fn close(owner: Arc<Session>, connection: Connection) {
        drop(connection);
        Arc::try_unwrap(owner)
            .ok()
            .unwrap()
            .shutdown()
            .await
            .unwrap();
    }

    async fn hello(c: &Connection) -> Value {
        request(
            c,
            "hello",
            json!({"op":"hello","major":1,"minor":0,"features":["receipt","verify","control"]}),
        )
        .await
    }

    #[tokio::test]
    async fn read_only_connection_cannot_negotiate_or_execute_control() {
        let (_root, owner, c) = open().await;
        let before = owner.handle().snapshot().await.unwrap();
        let session = owner.id().to_string();
        assert_eq!(
            request(
                &c,
                "r",
                json!({"op":"follow_up","session":session,"command":"2","text":"secret"})
            )
            .await["error"],
            "invalid_record"
        );
        assert_eq!(
            request(
                &c,
                "h",
                json!({"op":"hello","major":1,"minor":0,"required":["control"]})
            )
            .await["error"],
            "unsupported_feature"
        );
        let response = hello(&c).await;
        assert_eq!(response["ok"]["features"], json!(["receipt", "verify"]));
        assert!(response["ok"].get("session").is_none());
        for body in [
            json!({"op":"ask","session":session,"command":"1","text":"secret"}),
            json!({"op":"follow_up","session":session,"command":"2","text":"secret"}),
            json!({"op":"stop","session":session,"command":"3","turn":"1"}),
            json!({"op":"resume","session":session,"command":"4","turn":"1","expected":"0"}),
            json!({"op":"withdraw","session":session,"command":"5","queued":"2","expected":"0"}),
            json!({"op":"steer","session":session,"command":"6","turn":"1","expected":"0","text":"secret"}),
            json!({"op":"queued","session":session}),
            json!({"op":"status","session":session}),
        ] {
            assert_eq!(
                request(&c, "r", body).await,
                json!({"id":"r","error":"invalid_record"})
            );
        }
        assert_eq!(owner.handle().snapshot().await.unwrap(), before);
        owner.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn owner_binding_verifies_target_and_launcher_instance() {
        let (root, owner, c) = owner().await;
        let other_dir = root.path().join("other");
        let other = Session::scripted_at(other_dir.clone(), "done".into())
            .await
            .unwrap();
        assert!(
            Connection::for_owner(other_dir, owner.clone(), INSTANCE.into())
                .await
                .is_err()
        );
        for invalid in [
            "",
            "0123456789abcde",
            "0123456789abcdef0",
            "0123456789abcdeF",
            "0123456789abcdeg",
            "0123456789abcdé",
        ] {
            assert!(matches!(
                Connection::for_owner(root.path().join("state"), owner.clone(), invalid.into())
                    .await,
                Err(Error::Denied)
            ));
        }
        let second =
            Connection::for_owner(root.path().join("state"), owner.clone(), INSTANCE.into())
                .await
                .unwrap();
        let a = hello(&c).await;
        let b = request(
            &second,
            "hello",
            json!({"op":"hello","major":1,"minor":0,"required":["control"]}),
        )
        .await;
        assert_eq!(a["ok"]["features"], json!(["receipt", "verify", "control"]));
        assert_eq!(b["ok"]["features"], json!(["control"]));
        for reply in [a, b] {
            assert_eq!(reply["ok"]["session"], owner.id().to_string());
            assert_eq!(reply["ok"]["instance"], INSTANCE);
        }
        drop(second);
        other.shutdown().await.unwrap();
        close(owner, c).await;
    }

    #[tokio::test]
    async fn control_requires_negotiation_and_rejects_malformed_or_foreign_targets() {
        let (_root, owner, c) = owner().await;
        let session = owner.id().to_string();
        let status = json!({"op":"status","session":session});
        assert_eq!(
            request(&c, "q", status.clone()).await["error"],
            "hello_required"
        );
        let hello_reply = request(&c, "h", json!({"op":"hello","major":1,"minor":0})).await;
        assert_eq!(hello_reply["ok"]["features"], json!([]));
        assert!(hello_reply["ok"].get("session").is_none());
        assert_eq!(request(&c, "q", status).await["error"], "feature_required");
        drop(c);
        let dir = _root.path().join("state");
        let c = Connection::for_owner(dir, owner.clone(), INSTANCE.into())
            .await
            .unwrap();
        hello(&c).await;
        let before = owner.handle().snapshot().await.unwrap();
        let foreign = if session == "0" { "1" } else { "0" };
        assert_eq!(
            request(&c, "q", json!({"op":"status","session":foreign})).await["error"],
            "denied"
        );
        assert_eq!(
            request(
                &c,
                "q",
                json!({"op":"ask","session":foreign,"command":"1","text":"secret"})
            )
            .await["error"],
            "denied"
        );
        assert_eq!(
            exchange(
                &c,
                br#"{"id":"q","body":{"op":"status","session":"1","\u0073ession":"2"}}"#
            )
            .await,
            json!({"id":null,"error":"invalid_record"})
        );
        for body in [
            json!({"op":"status"}),
            json!({"op":"status","session":session,"command":"1"}),
            json!({"op":"status","session":format!("0{session}")}),
            json!({"op":"status","session":"+1"}),
            json!({"op":"status","session":"340282366920938463463374607431768211456"}),
            json!({"op":"ask","session":session,"command":"01","text":"x"}),
            json!({"op":"ask","session":session,"command":"+1","text":"x"}),
            json!({"op":"ask","session":session,"command":"340282366920938463463374607431768211456","text":"x"}),
            json!({"op":"ask","session":session,"command":1,"text":"x"}),
            json!({"op":"ask","session":session,"command":"1","text":""}),
            json!({"op":"ask","session":session,"command":"1","text":" \n\t"}),
            json!({"op":"ask","session":session,"command":"1","text":"x".repeat(4097)}),
            json!({"op":"follow_up","session":session,"command":"1","text":"é".repeat(2049)}),
            json!({"op":"ask","session":session,"command":"1","text":"x","extra":true}),
            json!({"op":"stop","session":session,"command":"1","turn":"01"}),
            json!({"op":"resume","session":session,"command":"1","turn":"1","expected":"18446744073709551616"}),
            json!({"op":"withdraw","session":session,"command":"1","queued":"+1","expected":"0"}),
            json!({"op":"steer","session":session,"command":"1","turn":"1","text":"x"}),
            json!({"op":"steer","session":session,"command":"1","turn":"1","expected":"01","text":"x"}),
            json!({"op":"steer","session":session,"command":"1","turn":"1","expected":"0","text":"  "}),
            json!({"op":"queued","session":session,"command":"1"}),
        ] {
            assert_eq!(
                request(&c, "q", body.clone()).await,
                json!({"id":"q","error":"invalid_record"}),
                "{body}"
            );
        }
        assert_eq!(owner.handle().snapshot().await.unwrap(), before);
        close(owner, c).await;
    }

    #[tokio::test]
    async fn queue_and_steering_require_control_of_the_selected_session() {
        let (root, owner, c) = owner().await;
        let session = owner.id().to_string();
        let foreign = if session == "0" { "1" } else { "0" };
        let requests = |target: &str| {
            [
                json!({"op":"queued","session":target}),
                json!({"op":"steer","session":target,"command":"7","turn":"1","expected":"0","text":"secret"}),
            ]
        };
        let before = owner.queued();
        request(&c, "h", json!({"op":"hello","major":1,"minor":0})).await;
        for body in requests(&session) {
            assert_eq!(
                request(&c, "f", body).await,
                json!({"id":"f","error":"feature_required"})
            );
        }
        drop(c);
        let c = Connection::for_owner(root.path().join("state"), owner.clone(), INSTANCE.into())
            .await
            .unwrap();
        hello(&c).await;
        for body in requests(foreign) {
            assert_eq!(
                request(&c, "d", body).await,
                json!({"id":"d","error":"denied"})
            );
        }
        assert_eq!(
            request(&c, "q", json!({"op":"queued","session":session})).await["ok"],
            json!({"revision":"0","cursor":before.cursor.as_str(),"steering":[],"follow_ups":[]})
        );
        assert_eq!(owner.queued(), before);
        close(owner, c).await;
    }

    #[tokio::test]
    async fn owner_commands_preserve_payload_and_retry_receipts() {
        let (root, owner, c) = owner().await;
        hello(&c).await;
        let session = owner.id().to_string();
        let text = format!(" {} ", "é".repeat(2047));
        assert_eq!(text.len(), 4096);
        let command = u128::MAX.to_string();
        let ask = json!({"op":"ask","session":session,"command":command,"text":text});
        let first = request(&c, "a", ask.clone()).await;
        assert_eq!(first["ok"]["command"], command);
        assert_eq!(first["ok"]["admitted"], true);
        assert!(first["ok"]["turn"].is_string());
        assert!(first["ok"]["revision"].is_string());
        assert_eq!(request(&c, "b", ask.clone()).await["ok"], first["ok"]);
        let second =
            Connection::for_owner(root.path().join("state"), owner.clone(), INSTANCE.into())
                .await
                .unwrap();
        hello(&second).await;
        assert_eq!(request(&second, "b", ask).await["ok"], first["ok"]);
        drop(second);
        assert_eq!(
            request(
                &c,
                "c",
                json!({"op":"ask","session":session,"command":command,"text":"different"})
            )
            .await["error"],
            "conflict"
        );
        let direct = owner
            .handle()
            .submit(CommandId(u128::MAX), Command::Ask { text })
            .await
            .unwrap();
        assert_eq!(first["ok"]["revision"], direct.revision.to_string());
        assert_eq!(first["ok"]["turn"], direct.turn.unwrap().to_string());
        assert_eq!(
            request(&c, "lookup", json!({"op":"receipt","command":command})).await["ok"],
            first["ok"]
        );
        close(owner, c).await;
    }

    async fn next(feed: &mut impl Feed<Committed>) -> Committed {
        tokio::time::timeout(Duration::from_secs(10), feed.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn status_reports_uncertain_without_private_response_content() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("main.rs"), "exit(2);\n").unwrap();
        let dir = root.path().join("state");
        let owner = Arc::new(
            Session::open(OpenOptions {
                root: repo,
                allowed: vec!["main.rs".into()],
                allow_directories: true,
                state_dir: dir.clone(),
                target: Target::New,
                profile: ModelProfile::Recorded(vec![Response {
                    text: "private partial response".into(),
                    calls: vec![],
                    usage: None,
                    interrupted: true,
                }]),
                pause_after_tool: false,
            })
            .await
            .unwrap(),
        );
        let mut feed = owner.handle().subscribe(None);
        let c = Connection::for_owner(dir, owner.clone(), INSTANCE.into())
            .await
            .unwrap();
        hello(&c).await;
        let session = owner.id().to_string();
        let ask = request(
            &c,
            "a",
            json!({"op":"ask","session":session,"command":"1","text":"private question"}),
        )
        .await;
        let turn = ask["ok"]["turn"].clone();
        while next(&mut feed).await.change != Change::ReconciliationRequired {}
        let status = request(&c, "s", json!({"op":"status","session":session})).await;
        assert_eq!(status["ok"]["status"], "uncertain");
        assert_eq!(status["ok"]["turn"], turn);
        assert_eq!(status["ok"].as_object().unwrap().len(), 3);
        close(owner, c).await;
    }

    #[tokio::test]
    async fn owner_commands_follow_live_admission_and_status() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("main.rs"), "exit(2);\n").unwrap();
        let dir = root.path().join("state");
        let responses = vec![
            Response {
                text: String::new(),
                calls: vec![(
                    "search".into(),
                    "grep".into(),
                    r#"{"query":"exit(2)"}"#.into(),
                )],
                usage: Some((12, 4)),
                interrupted: false,
            },
            Response {
                text: "done".into(),
                calls: vec![],
                usage: Some((12, 4)),
                interrupted: false,
            },
        ];
        let owner = Arc::new(
            Session::open(OpenOptions {
                root: repo,
                allowed: vec!["main.rs".into()],
                allow_directories: true,
                state_dir: dir.clone(),
                target: Target::New,
                profile: ModelProfile::Recorded(responses),
                pause_after_tool: true,
            })
            .await
            .unwrap(),
        );
        let mut feed = owner.handle().subscribe(None);
        let c = Connection::for_owner(dir, owner.clone(), INSTANCE.into())
            .await
            .unwrap();
        hello(&c).await;
        let session = owner.id().to_string();
        let status = || json!({"op":"status","session":session});
        assert_eq!(
            request(&c, "s", status()).await["ok"],
            json!({"status":"idle","turn":null,"revision":"0"})
        );
        let ask = request(
            &c,
            "a",
            json!({"op":"ask","session":session,"command":"1","text":"find exit"}),
        )
        .await;
        let turn = ask["ok"]["turn"].as_str().unwrap().to_owned();
        while !matches!(next(&mut feed).await.change, Change::ToolSettled { .. }) {}
        let running = request(&c, "s", status()).await;
        assert_eq!(running["ok"]["status"], "running");
        assert_eq!(running["ok"]["turn"], turn);
        assert_eq!(running["ok"].as_object().unwrap().len(), 3);
        assert_eq!(
            request(
                &c,
                "b",
                json!({"op":"ask","session":session,"command":"2","text":"busy"})
            )
            .await["error"],
            "busy"
        );
        let follow = json!({"op":"follow_up","session":session,"command":"3","text":"next"});
        let queued = request(&c, "f", follow.clone()).await;
        assert_eq!(queued["ok"]["admitted"], true);
        assert!(queued["ok"]["turn"].is_null());
        assert_eq!(request(&c, "f2", follow).await["ok"], queued["ok"]);
        let revision = request(&c, "s", status()).await["ok"]["revision"].clone();
        let withdraw = json!({"op":"withdraw","session":session,"command":"4","queued":"3","expected":revision});
        let removed = request(&c, "w", withdraw.clone()).await;
        assert_eq!(removed["ok"]["admitted"], true);
        assert_eq!(request(&c, "w2", withdraw).await["ok"], removed["ok"]);
        let steer = |command: &str| {
            json!({
                "op":"steer", "session":session, "command":command, "turn":turn,
                "expected":removed["ok"]["revision"], "text":"Check the exit code"
            })
        };
        let (a, b) = tokio::join!(
            request(&c, "left", steer("7")),
            request(&c, "right", steer("8"))
        );
        let (accepted, rejected) = if a.get("ok").is_some() {
            (a, b)
        } else {
            (b, a)
        };
        assert_eq!(rejected["error"], "conflict");
        let id = accepted["ok"]["command"].as_str().unwrap();
        let queue = request(&c, "q", json!({"op":"queued","session":session})).await;
        assert_eq!(
            queue["ok"],
            json!({
                "revision":accepted["ok"]["revision"], "cursor":owner.queued().cursor.as_str(),
                "steering":[id], "follow_ups":[]
            })
        );
        let stop = json!({"op":"stop","session":session,"command":"5","turn":turn});
        let stopped = request(&c, "t", stop.clone()).await;
        assert_eq!(stopped["ok"]["admitted"], true);
        while next(&mut feed).await.change != Change::Stopped {}
        assert_eq!(request(&c, "t2", stop).await["ok"], stopped["ok"]);
        let held = request(&c, "s", status()).await;
        assert_eq!(held["ok"]["status"], "held");
        assert_eq!(held["ok"]["turn"], turn);
        assert!(matches!(
            owner.handle().snapshot().await.unwrap().status,
            Status::Held(_)
        ));
        assert_eq!(
            request(
                &c,
                "r",
                json!({"op":"resume","session":session,"command":"6","turn":turn,"expected":"0"})
            )
            .await["error"],
            "conflict"
        );
        let resume = json!({"op":"resume","session":session,"command":"6","turn":turn,"expected":held["ok"]["revision"]});
        let resumed = request(&c, "r", resume.clone()).await;
        assert_eq!(resumed["ok"]["admitted"], true);
        assert_eq!(request(&c, "r2", resume).await["ok"], resumed["ok"]);
        let mut applied = Vec::new();
        loop {
            match next(&mut feed).await.change {
                Change::Steered(command) => applied.push(command.to_string()),
                Change::Answer { .. } => break,
                change @ (Change::Failed { .. } | Change::ReconciliationRequired) => {
                    panic!("unexpected terminal: {change:?}")
                }
                _ => {}
            }
        }
        assert_eq!(applied, [id]);
        assert_eq!(request(&c, "retry", steer(id)).await["ok"], accepted["ok"]);
        let finished = request(&c, "s", status()).await;
        assert_eq!(finished["ok"]["status"], "finished");
        assert_eq!(finished["ok"]["turn"], turn);
        assert_eq!(finished["ok"].as_object().unwrap().len(), 3);
        close(owner, c).await;
    }
}
