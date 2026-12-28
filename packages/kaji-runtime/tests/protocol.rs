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
