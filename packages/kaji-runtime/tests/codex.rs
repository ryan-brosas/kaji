#![cfg(feature = "codex")]

use kaji_runtime::codex::{Outcome, Turn};

// Selected offline CLI records with IDs, times and message text redacted.
// The host routes turn records after filtering unrelated responses and notifications.
const START_REPLY: &str =
    r#"{"id":3,"result":{"turn":{"id":"turn","items":[],"status":"inProgress","error":null}}}"#;
const STARTED: &str = concat!(
    r#"{"method":"turn/started","params":{"threadId":"thread","turn":{"id":"turn","#,
    r#""items":[],"status":"inProgress","error":null}},"emittedAtMs":1}"#,
    "\n"
);

#[test]
fn completed_turn_is_observed_after_reply_then_started() {
    let mut turn = Turn::new("thread", 3).unwrap();
    assert_eq!(turn.turn_id(), None);
    assert!(turn.observe(START_REPLY.as_bytes()).unwrap().is_none());
    assert_eq!(turn.turn_id(), Some("turn"));
    assert!(turn.observe(STARTED.as_bytes()).unwrap().is_none());

    let completed = concat!(
        r#"{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","#,
        r#""items":[{"type":"agentMessage","id":"item","text":"redacted"}],"#,
        r#""status":"completed","error":null}},"emittedAtMs":2}"#,
    );
    assert!(matches!(
        turn.observe(completed.as_bytes()).unwrap(),
        Some(Outcome::Completed)
    ));
}

#[test]
fn interrupted_turn_is_observed_when_started_precedes_reply() {
    let mut turn = Turn::new("thread", 3).unwrap();
    assert!(turn.observe(STARTED.as_bytes()).unwrap().is_none());
    assert_eq!(turn.turn_id(), None);
    assert!(turn.observe(START_REPLY.as_bytes()).unwrap().is_none());
    assert_eq!(turn.turn_id(), Some("turn"));

    let interrupted = concat!(
        r#"{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","#,
        r#""items":[],"status":"interrupted","error":null}},"emittedAtMs":2}"#,
    );
    assert!(matches!(
        turn.observe(interrupted.as_bytes()).unwrap(),
        Some(Outcome::Interrupted)
    ));
}

#[test]
fn failed_turn_is_observed_after_non_retrying_error_notification() {
    let mut turn = Turn::new("thread", 3).unwrap();
    assert!(turn.observe(START_REPLY.as_bytes()).unwrap().is_none());
    assert!(turn.observe(STARTED.as_bytes()).unwrap().is_none());

    let error = concat!(
        r#"{"method":"error","params":{"threadId":"thread","turnId":"turn","#,
        r#""error":{"message":"redacted","codexErrorInfo":"other"},"willRetry":false},"emittedAtMs":2}"#,
    );
    assert!(turn.observe(error.as_bytes()).unwrap().is_none());
    let failed = concat!(
        r#"{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"turn","#,
        r#""items":[],"status":"failed","error":{"message":"redacted","codexErrorInfo":"other"}}},"emittedAtMs":3}"#,
    );
    assert!(matches!(
        turn.observe(failed.as_bytes()).unwrap(),
        Some(Outcome::Failed)
    ));
}
