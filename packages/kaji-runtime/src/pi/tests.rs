use super::*;
use std::{
    env, fs,
    io::{BufRead, BufReader, PipeReader, PipeWriter, Read, Write, pipe},
    process::Command,
    time::Duration,
};

const PROMPT: Prompt<'_> = Prompt {
    project: "project",
    actor: "scout",
    attempt: "a1",
    session: "private-locator",
    generation: 1,
    message_id: "m1",
    text: "private question",
};

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn pipes() -> (Peer, PipeReader, PipeWriter) {
    let (requests, input) = pipe().unwrap();
    let (output, replies) = pipe().unwrap();
    (Peer::pipes(input, output).unwrap(), requests, replies)
}

fn started(id: SessionId) -> String {
    format!(
        "{{\"type\":\"response\",\"id\":\"prompt-{id}\",\"command\":\"prompt\",\"success\":true,\"data\":{{\"disposition\":\"started\"}}}}\r\n"
    )
}

#[test]
fn crash_on_either_side_of_intent_and_reply_never_resends() {
    if let Some(dir) = env::var_os("KAJI_PI_CUT_DIR") {
        let root = Path::new(&dir);
        let id = env::var("KAJI_PI_CUT_ID").unwrap().parse().unwrap();
        let (mut peer, requests, mut replies) = pipes();
        let mut run =
            Delivery::open(&root.join("db"), Target::Existing(id), &PROMPT, &mut peer).unwrap();
        run.submit(deadline()).unwrap();
        let mut requests = BufReader::new(requests).lines();
        fs::write(root.join("prompt"), requests.next().unwrap().unwrap()).unwrap();
        replies.write_all(started(id).as_bytes()).unwrap();
        run.observe(deadline()).unwrap();
        run.abort(deadline()).unwrap();
        fs::write(root.join("abort"), requests.next().unwrap().unwrap()).unwrap();
        writeln!(
            replies,
            r#"{{"type":"response","command":"abort","id":"abort-{id}","success":false,"error":"too late"}}"#
        ).unwrap();
        run.observe(deadline()).unwrap();
        panic!("did not interrupt the journal commit");
    }

    use Disposition::{Ready, Started, Unknown};
    let idle = Cancellation::None;
    let pending = Cancellation::Unknown;
    let rejected = Cancellation::Rejected;
    for (cut, prompt, cancel, received, retry) in [
        ("before-1", Ready, idle, None, Some("prompt")),
        // The reservation survived but the write never happened. Fail closed.
        ("after-1", Unknown, idle, None, None),
        ("before-2", Unknown, idle, Some("prompt"), None),
        ("after-2", Started, idle, Some("prompt"), Some("abort")),
        ("before-3", Started, idle, Some("prompt"), Some("abort")),
        ("after-3", Started, pending, Some("prompt"), None),
        ("before-4", Started, pending, Some("abort"), None),
        ("after-4", Started, rejected, Some("abort"), None),
    ] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("db");
        let id = Delivery::open(&dir, Target::New, &PROMPT, &mut pipes().0)
            .unwrap()
            .id();
        let child = Command::new(env::current_exe().unwrap())
            .env_clear()
            .env("KAJI_PI_CUT_DIR", root.path())
            .env("KAJI_PI_CUT_ID", id.to_string())
            .env("KAJI_TEST_CUT", cut)
            .args([
                "--exact",
                "pi::tests::crash_on_either_side_of_intent_and_reply_never_resends",
            ])
            .output()
            .unwrap();
        assert_eq!(child.status.code(), Some(71), "{cut}: {child:?}");
        assert_eq!(
            root.path().join("prompt").exists(),
            received.is_some(),
            "{cut}"
        );
        assert_eq!(
            root.path().join("abort").exists(),
            received == Some("abort"),
            "{cut}"
        );
        assert_eq!(
            status(&dir, id, &PROMPT).unwrap(),
            Status {
                prompt,
                cancel,
                settled: None
            },
            "{cut}"
        );

        let (mut peer, mut requests, _replies) = pipes();
        let mut run = Delivery::open(&dir, Target::Existing(id), &PROMPT, &mut peer).unwrap();
        for _ in 0..2 {
            run.submit(deadline()).unwrap();
            if prompt == Disposition::Started {
                run.abort(deadline()).unwrap();
            }
        }
        drop(run);
        drop(peer);
        let mut sent = String::new();
        requests.read_to_string(&mut sent).unwrap();
        let commands: Vec<_> = sent
            .lines()
            .map(|line| {
                serde_json::from_str::<serde_json::Value>(line).unwrap()["type"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(commands, retry.as_slice(), "{cut}");
    }
}

#[test]
fn reconnect_checks_the_assignment_incarnation_and_exclusive_peer() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("db");
    let (mut peer, _commands, _responses) = pipes();
    let run = Delivery::open(&dir, Target::New, &PROMPT, &mut peer).unwrap();
    let id = run.id();
    assert_eq!(status(&dir, id, &PROMPT).unwrap(), run.status());
    assert!(Delivery::open(&dir, Target::Existing(id), &PROMPT, &mut pipes().0).is_err());
    drop(run);
    for changed in [
        Prompt {
            text: "different",
            ..PROMPT
        },
        Prompt {
            generation: 2,
            ..PROMPT
        },
        Prompt {
            session: "other",
            ..PROMPT
        },
        Prompt {
            message_id: "other",
            ..PROMPT
        },
    ] {
        assert!(Delivery::open(&dir, Target::Existing(id), &changed, &mut peer).is_err());
    }
    fs::rename(&dir, tmp.path().join("moved")).unwrap();
    assert!(Delivery::open(&dir, Target::New, &PROMPT, &mut peer).is_err());
    let next = Delivery::open(&dir, Target::New, &PROMPT, &mut pipes().0)
        .unwrap()
        .id();
    assert_ne!(id, next);
    assert!(status(&dir, id, &PROMPT).is_err());
    assert!(Delivery::open(&dir, Target::Existing(id), &PROMPT, &mut peer).is_err());
}

#[test]
fn timeout_preserves_a_partial_frame_and_settlement_does_not_acknowledge_abort() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("db");
    let (mut peer, _requests, mut replies) = pipes();
    let mut run = Delivery::open(&dir, Target::New, &PROMPT, &mut peer).unwrap();
    let id = run.id();
    run.submit(deadline()).unwrap();
    let response = started(id);
    replies.write_all(&response.as_bytes()[..10]).unwrap();
    assert_eq!(
        run.observe(Instant::now() + Duration::from_millis(25))
            .unwrap_err()
            .kind(),
        ErrorKind::TimedOut
    );
    drop(run);
    let mut run = Delivery::open(&dir, Target::Existing(id), &PROMPT, &mut peer).unwrap();
    replies.write_all(&response.as_bytes()[10..]).unwrap();
    assert_eq!(
        run.observe(deadline()).unwrap().prompt,
        Disposition::Started
    );
    run.abort(deadline()).unwrap();
    writeln!(replies, r#"{{"type":"agent_settled","aborted":true}}"#).unwrap();
    let end = run.observe(deadline()).unwrap();
    assert_eq!(end.settled, Some(Settlement::Aborted));
    assert!(!end.is_finished());
    writeln!(
        replies,
        r#"{{"type":"response","command":"abort","id":"abort-{id}","success":true}}"#
    )
    .unwrap();
    let done = run.observe(deadline()).unwrap();
    assert_eq!(done.cancel, Cancellation::Acknowledged);
    assert!(done.is_finished());
    assert_eq!(status(&dir, id, &PROMPT).unwrap(), done);
}

#[test]
fn invalid_frames_cannot_grant_a_receipt_or_skip_to_a_later_record() {
    let wide = format!(
        "{{\"type\":\"agent_end\",\"items\":[{}0]}}\n",
        "0,".repeat(1024)
    );
    let deep = format!(
        "{{\"type\":\"agent_end\",\"items\":{}0{}}}\n",
        "[".repeat(33),
        "]".repeat(33)
    );
    for frame in [
        wide.as_bytes(),
        deep.as_bytes(),
        b"{\"type\":\"agent_settled\",\"aborted\":false}\n".as_slice(),
        b"{\"type\":\"summarization_retry_unknown\"}\n",
        b"{\"type\":\"extension_ui_request\"}\n",
        b"{\"type\":\"extension_ui_request\",\"method\":\"confirm\",\"id\":\"r\",\"title\":\"Approve?\"}\n",
        b"{\"type\":\"extension_ui_request\",\"method\":\"select\",\"id\":\"r\",\"title\":\"Run?\",\"options\":[\"yes\"]}\n",
        b"{\"type\":\"extension_ui_request\",\"method\":\"input\",\"id\":\"r\",\"title\":\"Key\"}\n",
        b"{\"type\":\"extension_ui_request\",\"method\":\"setStatus\",\"statusKey\":\"k\"}\n",
        b"{\"type\":\"extension_ui_request\",\"method\":\"setStatus\",\"id\":\"r\",\"statusKey\":42}\n",
        b"{\"type\":\"extension_ui_request\",\"method\":\"setStatus\",\"id\":\"r\",\"statusKey\":\"k\",\"statusText\":null}\n",
        b"{\"type\":\"extension_ui_request\",\"method\":\"setStatus\",\"id\":\"r\",\"statusKey\":\"k\",\"success\":true}\n",
        b"{\"type\":\"extension_ui_request\",\"method\":\"other\",\"id\":\"r\",\"statusKey\":\"k\"}\n",
        b"{\"type\":\"response\",\"command\":\"prompt\",\"success\":true,\"id\":\"wrong\",\"data\":{\"disposition\":\"handled\"}}\n",
        b"{\"type\":\"agent_end\",\"t\\u0079pe\":\"agent_start\"}\n",
        b"{\"type\":\"agent_end\"}",
        b"\xff\n",
        b"",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let (mut peer, _requests, mut replies) = pipes();
        let dir = tmp.path().join("db");
        let mut run = Delivery::open(&dir, Target::New, &PROMPT, &mut peer).unwrap();
        run.submit(deadline()).unwrap();
        replies.write_all(frame).unwrap();
        if frame.ends_with(b"\n") {
            replies.write_all(started(run.id()).as_bytes()).unwrap();
        }
        drop(replies);
        assert!(run.observe(deadline()).is_err());
        assert!(run.observe(deadline()).is_err());
        assert_eq!(status(&dir, run.id(), &PROMPT).unwrap().prompt, Disposition::Unknown);
    }
}

#[test]
fn oversized_prompt_does_not_reserve_a_journal() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("db");
    let prompt = Prompt {
        text: &"\n".repeat(3000),
        ..PROMPT
    };
    assert!(Delivery::open(&dir, Target::New, &prompt, &mut pipes().0).is_err());
    assert!(!dir.exists());
}

#[test]
fn backpressure_times_out_before_committing_intent() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("db");
    let (_requests, input) = pipe().unwrap();
    let mut fill = input.try_clone().unwrap();
    let (output, _replies) = pipe().unwrap();
    let mut peer = Peer::pipes(input, output).unwrap();
    loop {
        if let Err(error) = fill.write_all(&[0; 4096]) {
            assert_eq!(error.kind(), ErrorKind::WouldBlock);
            break;
        }
    }
    let mut run = Delivery::open(&dir, Target::New, &PROMPT, &mut peer).unwrap();
    assert_eq!(
        run.submit(Instant::now() + Duration::from_millis(25))
            .unwrap_err()
            .kind(),
        ErrorKind::TimedOut
    );
    assert_eq!(
        status(&dir, run.id(), &PROMPT).unwrap().prompt,
        Disposition::Ready
    );
}

#[test]
fn oversized_progress_cannot_hide_a_receipt() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("db");
    let (mut peer, _requests, mut replies) = pipes();
    let mut run = Delivery::open(&dir, Target::New, &PROMPT, &mut peer).unwrap();
    let id = run.id();
    run.submit(deadline()).unwrap();
    let writer = std::thread::spawn(move || {
        let frame = format!(
            "{{\"type\":\"agent_end\"}}{}\n{}",
            " ".repeat(65536),
            started(id)
        );
        let _ = replies.write_all(frame.as_bytes());
    });
    assert_eq!(
        run.observe(deadline()).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        status(&dir, id, &PROMPT).unwrap().prompt,
        Disposition::Unknown
    );
    drop(run);
    drop(peer);
    writer.join().unwrap();
}

#[test]
fn rejection_is_terminal_and_only_the_disposition_is_stored() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("db");
    let (mut peer, _requests, mut replies) = pipes();
    let mut run = Delivery::open(&dir, Target::New, &PROMPT, &mut peer).unwrap();
    let id = run.id();
    run.submit(deadline()).unwrap();
    writeln!(
        replies,
        r#"{{"type":"extension_ui_request","method":"setStatus","id":"ui","statusKey":"task","statusText":"private status"}}"#
    )
    .unwrap();
    writeln!(replies, r#"{{"type":"response","command":"prompt","id":"prompt-{id}","success":false,"error":"private refusal"}}"#).unwrap();
    let rejected = run.observe(deadline()).unwrap();
    assert_eq!(rejected.prompt, Disposition::Rejected);
    assert!(rejected.is_finished());
    assert_eq!(run.submit(deadline()).unwrap(), rejected);
    assert!(run.abort(deadline()).is_err());
    let binding = PROMPT.binding().unwrap();
    assert!(!binding.contains("private"));
    let (_, rows) = Store::inspect(&dir, &binding).unwrap();
    assert_eq!(
        rows,
        [br#""Submit""#.to_vec(), br#"{"Reply":"Rejected"}"#.to_vec()]
    );
}
