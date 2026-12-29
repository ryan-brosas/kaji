#![cfg(all(feature = "herdr", target_os = "linux"))]

use kaji_runtime::herdr::{Binding, Preview, State, preview, status};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    thread,
    time::{Duration, Instant},
};

const BINDING: Binding<'_> = Binding {
    core_id: "core",
    address: "t7",
    created_ms: 100,
    launch: "launch-1",
};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(3)
}

// Check every command including its arguments. A failed check must close the
// channel without issuing any later request.
fn scripted(last: u8, edit: impl Fn(u8, &mut Value) + Send + 'static) -> io::Result<Preview> {
    scripted_with_disconnect(last, None, edit)
}

fn scripted_with_disconnect(
    last: u8,
    disconnect_before: Option<u8>,
    edit: impl Fn(u8, &mut Value) + Send + 'static,
) -> io::Result<Preview> {
    scripted_call(last, disconnect_before, edit, |stream| {
        preview(stream, &BINDING, deadline())
    })
}

fn scripted_call<T>(
    last: u8,
    disconnect_before: Option<u8>,
    edit: impl Fn(u8, &mut Value) + Send + 'static,
    call: impl FnOnce(UnixStream) -> io::Result<T>,
) -> io::Result<T> {
    let (stream, other) = UnixStream::pair().unwrap();
    other
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let worker = thread::spawn(move || {
        let mut reader = BufReader::new(other);
        for id in 1..=last {
            let (method, params, result) = match id {
                1 => (
                    "hello",
                    json!({"generation":1,"framed":false}),
                    json!({
                        "generation":1,"version":"0.1.23","core":{"id":"core"},"framed":false,
                        "methods":["terminal.get","terminal.read","server.status"]
                    }),
                ),
                2 => (
                    "server.status",
                    json!({}),
                    json!({"core":{"id":"core"},"version":"0.1.23"}),
                ),
                3 | 5 => (
                    "terminal.get",
                    json!({"terminal":"t7"}),
                    json!({
                        "address":"t7","created_ms":100,"labels":{"kaji_launch":"launch-1"},
                        "state":"live","keep":false,"rm":false,"exit_code":null,"reason":null
                    }),
                ),
                4 => (
                    "terminal.read",
                    json!({"terminal":"t7","lines":0}),
                    json!({"text":"λ\nready","complete":true,"how":"screen"}),
                ),
                _ => unreachable!(),
            };
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
            );
            if disconnect_before == Some(id) {
                return;
            }
            let mut reply = json!({"jsonrpc":"2.0","id":id,"result":result});
            edit(id, &mut reply);
            write!(reader.get_mut(), "{reply}\r\n").unwrap();
        }
        let mut extra = Vec::new();
        reader.read_to_end(&mut extra).unwrap();
        assert!(extra.is_empty());
    });
    let result = call(stream);
    worker.join().unwrap();
    result
}

#[test]
fn status_returns_live_without_reading_the_screen() {
    let state = scripted_call(
        3,
        None,
        |_, _| {},
        |stream| status(stream, &BINDING, deadline()),
    )
    .unwrap();
    assert_eq!(state, State::Live);
}

#[test]
fn status_returns_exit_code_without_reading_the_screen() {
    let state = scripted_call(
        3,
        None,
        |id, reply| {
            if id == 3 {
                reply["result"]["state"] = json!("finished");
                reply["result"]["reason"] = json!("exited");
                reply["result"]["exit_code"] = json!(17);
            }
        },
        |stream| status(stream, &BINDING, deadline()),
    )
    .unwrap();
    assert_eq!(state, State::Exited(17));
}

#[test]
fn status_rejects_a_stale_launch_without_reading_the_screen() {
    let result = scripted_call(
        3,
        None,
        |id, reply| {
            if id == 3 {
                reply["result"]["labels"]["kaji_launch"] = json!("replacement");
            }
        },
        |stream| status(stream, &BINDING, deadline()),
    );
    assert!(result.is_err());
}

#[test]
fn preview_only_reads_a_bound_screen_and_rechecks_the_launch() {
    let screen = scripted(5, |_, _| {}).unwrap();
    assert_eq!(screen.state, State::Live);
    assert_eq!(screen.text, "λ\nready");
    let end = scripted(5, |id, reply| {
        if id == 3 || id == 5 {
            reply["result"]["state"] = json!("finished");
            reply["result"]["reason"] = json!("exited");
            reply["result"]["exit_code"] = json!(17);
        }
    })
    .unwrap();
    assert_eq!(end.state, State::Exited(17));
}

#[test]
fn reconnect_discards_unchecked_screen_and_rejects_a_replacement() {
    let first = scripted(5, |id, reply| {
        if id == 4 {
            reply["result"]["text"] = json!("before disconnect");
        }
    })
    .unwrap();
    assert_eq!(
        (first.state, first.text.as_str()),
        (State::Live, "before disconnect")
    );

    // The peer has received the postcheck request but drops before replying.
    let interrupted = scripted_with_disconnect(5, Some(5), |id, reply| {
        if id == 4 {
            reply["result"]["text"] = json!("unchecked screen");
        }
    });
    assert_eq!(interrupted.err().unwrap().kind(), ErrorKind::UnexpectedEof);

    assert!(
        scripted(3, |id, reply| if id == 3 {
            reply["result"]["created_ms"] = json!(101);
            reply["result"]["labels"]["kaji_launch"] = json!("replacement");
        })
        .is_err()
    );

    let rejoined = scripted(5, |id, reply| {
        if id == 4 {
            reply["result"]["text"] = json!("after reconnect");
        }
    })
    .unwrap();
    assert_eq!(
        (rejoined.state, rejoined.text.as_str()),
        (State::Live, "after reconnect")
    );
}

fn reject_field(step: u8, key: &'static str, value: Value) {
    assert!(
        scripted(step, move |id, msg| if id == step {
            msg["result"][key] = value.clone();
        })
        .is_err(),
        "accepted {key} at step {step}"
    );
}

#[test]
fn wrong_core_or_protocol_stops_before_screen_access() {
    for (step, key, value) in [
        (1, "generation", json!(2)),
        (1, "version", json!("0.1.22")),
        (1, "framed", json!(true)),
        (1, "methods", json!(["server.status", "terminal.read"])),
        (2, "core", json!({"id":"replacement"})),
        (2, "version", json!("0.2")),
    ] {
        reject_field(step, key, value);
    }
}

#[test]
fn a_replacement_before_or_during_the_read_discards_the_screen() {
    assert!(
        scripted(5, |id, msg| if id == 5 {
            msg["result"]["state"] = json!("finished");
            msg["result"]["reason"] = json!("exited");
            msg["result"]["exit_code"] = json!(0);
        })
        .is_err()
    );
    for step in [3, 5] {
        for (key, value) in [
            ("address", json!("t8")),
            ("created_ms", json!(101)),
            ("labels", json!({"kaji_launch":"new"})),
            ("keep", json!(true)),
            ("rm", json!(true)),
            ("reason", json!("spawn_pending")),
        ] {
            reject_field(step, key, value);
        }
    }
}

#[test]
fn incomplete_unsafe_or_uncorrelated_output_is_refused() {
    for (key, value) in [
        ("complete", json!(false)),
        ("how", json!("history")),
        ("text", json!("\u{1b}]52;c;")),
    ] {
        reject_field(4, key, value);
    }
    for key in ["id", "error", "method", "jsonrpc"] {
        assert!(
            scripted(4, move |id, msg| if id == 4 {
                msg[key] = json!("private error");
            })
            .is_err()
        );
    }
}

#[test]
fn oversized_truncated_or_ambiguous_protocol_frames_fail_closed() {
    for bytes in [
        vec![b' '; 65536],
        b"{".to_vec(),
        b"\xff\n".to_vec(),
        b"{\"id\":1,\"i\\u0064\":1}\n".to_vec(),
    ] {
        let (stream, mut other) = UnixStream::pair().unwrap();
        let peer = thread::spawn(move || {
            BufReader::new(&other)
                .read_line(&mut String::new())
                .unwrap();
            other.write_all(&bytes).unwrap();
        });
        assert!(preview(stream, &BINDING, deadline()).is_err());
        peer.join().unwrap();
    }
}

#[test]
fn expired_deadline_or_nonlocal_address_never_writes() {
    for (address, until) in [
        ("box/t7", deadline()),
        ("t7", Instant::now()),
        ("named", deadline()),
    ] {
        let (stream, mut peer) = UnixStream::pair().unwrap();
        assert!(preview(stream, &Binding { address, ..BINDING }, until).is_err());
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }
}

#[test]
fn a_partial_reply_cannot_hold_the_view_open() {
    let (stream, mut other) = UnixStream::pair().unwrap();
    other.write_all(b"{").unwrap();
    let result = preview(stream, &BINDING, Instant::now() + Duration::from_millis(30));
    assert!(matches!(
        result.err().unwrap().kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut
    ));
}
