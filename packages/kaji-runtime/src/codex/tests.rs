use super::*;

const REPLY: &str = r#"{"id":3,"result":{"turn":{"id":"t","status":"inProgress","items":[]}}}"#;
const START: &str = r#"{"method":"turn/started","params":{"threadId":"s","turn":{"id":"t","status":"inProgress","items":[]}}}"#;
const DONE: &str = r#"{"method":"turn/completed","params":{"threadId":"s","turn":{"id":"t","status":"completed","items":[]}}}"#;
const ERROR: &str = r#"{"method":"error","params":{"threadId":"s","turnId":"t","error":{"message":"private"},"willRetry":false}}"#;

fn pending(frames: &[&str]) -> Turn<'static> {
    let mut turn = Turn::new("s", 3).unwrap();
    for frame in frames {
        assert_eq!(turn.observe(frame.as_bytes()).unwrap(), None);
    }
    turn
}

fn rejects(mut turn: Turn<'_>, frame: &[u8]) {
    let error = turn.observe(frame).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(!error.to_string().contains("private"));
    assert_eq!(
        turn.observe(DONE.as_bytes()).unwrap_err().kind(),
        ErrorKind::BrokenPipe
    );
}

#[test]
fn a_fast_completion_waits_for_the_matching_start_reply() {
    let mut turn = pending(&[START, DONE]);
    assert_eq!(turn.turn_id(), None);
    assert_eq!(
        turn.observe(REPLY.as_bytes()).unwrap(),
        Some(Outcome::Completed)
    );
    assert_eq!(turn.turn_id(), Some("t"));
    assert!(turn.observe(DONE.as_bytes()).is_err());
    rejects(
        pending(&[START, DONE]),
        REPLY.replace("\"t\"", "\"other\"").as_bytes(),
    );
    rejects(pending(&[START]), REPLY.replace('3', "4").as_bytes());
}

#[test]
fn mismatched_or_repeated_events_end_observation() {
    rejects(pending(&[REPLY]), DONE.as_bytes());
    rejects(
        pending(&[REPLY]),
        START.replace("\"t\"", "\"other\"").as_bytes(),
    );
    for frame in [
        REPLY.into(),
        START.into(),
        DONE.replace("\"t\"", "\"other\""),
        DONE.replace("\"s\"", "\"other\""),
        ERROR.replace("\"t\"", "\"other\""),
    ] {
        rejects(pending(&[REPLY, START]), frame.as_bytes());
    }
}

#[test]
fn errors_must_agree_with_the_final_status() {
    rejects(pending(&[REPLY, START, ERROR]), DONE.as_bytes());
    let mut retry = pending(&[REPLY, START, &ERROR.replace("false", "true")]);
    assert_eq!(
        retry.observe(DONE.as_bytes()).unwrap(),
        Some(Outcome::Completed)
    );
    for frame in [
        DONE.replace("\"completed\"", "\"failed\""),
        DONE.replace(
            "\"items\":[]",
            "\"error\":{\"message\":\"private\"},\"items\":[]",
        ),
        DONE.replace("\"completed\"", "\"inProgress\""),
        DONE.replace("\"items\":[]", "\"items\":null"),
    ] {
        rejects(pending(&[REPLY, START]), frame.as_bytes());
    }
}

#[test]
fn requests_and_invalid_envelopes_cannot_grant_a_receipt() {
    for frame in [
        r#"{"id":3,"method":"item/commandExecution/requestApproval","params":{}}"#,
        r#"{"id":3,"method":"item/fileChange/requestApproval","params":{}}"#,
        r#"{"id":3,"error":{"code":-32000,"message":"private"}}"#,
        r#"{"id":3,"result":null}"#,
        r#"{"method":"turn/unknown","params":{"threadId":"s"}}"#,
    ] {
        rejects(pending(&[]), frame.as_bytes());
    }
    for frame in [
        REPLY.replace("\"id\":3", r#""id":4,"\u0069d":3"#),
        REPLY.replace("3,", "3,\"error\":null,"),
        REPLY.repeat(2),
    ] {
        rejects(pending(&[]), frame.as_bytes());
    }
}

#[test]
fn identifiers_and_frames_are_bounded() {
    for thread in ["", "bad\nthread", &"a".repeat(257)] {
        assert!(Turn::new(thread, 3).is_err());
    }
    assert!(Turn::new("s", u64::MAX).is_err());
    rejects(pending(&[]), REPLY.replace("\"t\"", "\"\"").as_bytes());
    rejects(pending(&[]), &[0xff]);
    let mut frame = REPLY.as_bytes().to_vec();
    frame.resize(64 * 1024, b' ');
    assert!(pending(&[]).observe(&frame).is_ok());
    frame.push(b'\n');
    rejects(pending(&[]), &frame);
    for extra in [
        "[".repeat(33) + &"]".repeat(33),
        format!("[{}0]", "0,".repeat(1024)),
    ] {
        rejects(
            pending(&[]),
            REPLY
                .replace("\"items\":[]", &format!("\"items\":{extra}"))
                .as_bytes(),
        );
    }
}

#[test]
fn reconcile_selects_one_saved_turn_even_if_a_newer_turn_completed() {
    let view = r#"{"id":7,"result":{"thread":{"id":"s","turns":[
        {"id":"t","status":"inProgress","items":[]},
        {"id":"next","status":"completed","items":[]}
    ]}}}"#;
    assert_eq!(reconcile("s", "t", 7, view.as_bytes()).unwrap(), None);
    assert_eq!(
        reconcile("s", "next", 7, view.as_bytes()).unwrap(),
        Some(Outcome::Completed)
    );
    assert!(reconcile("other", "t", 7, view.as_bytes()).is_err());
    assert!(reconcile("s", "missing", 7, view.as_bytes()).is_err());
    assert!(reconcile("s", "t", 8, view.as_bytes()).is_err());
    assert!(reconcile("s", "t", 7, view.replace("next", "t").as_bytes()).is_err());
    assert!(reconcile("s", "t", 7, view.replace("inProgress", "failed").as_bytes()).is_err());
}
