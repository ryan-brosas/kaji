#![cfg(all(feature = "pi", target_os = "linux"))]

use kaji_runtime::{
    pi::{Cancellation, Delivery, Disposition, Peer, Prompt, Settlement},
    session::Target,
};
use std::{
    fs,
    io::ErrorKind,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const MESSAGE: &str = "Please check café\u{2028}next";
const PEER: &str = r#"
import json, signal, sys, time
from pathlib import Path

signal.alarm(15)
mode, root = sys.argv[1:]
root = Path(root)

def receive(command, **extra):
    line = sys.stdin.buffer.readline()
    assert line.endswith(b"\n")
    frame = json.loads(line)
    req = frame["id"]
    assert isinstance(req, str) and req
    assert frame == dict(type=command, id=req, **extra)
    return req

def emit(kind, **fields):
    print(json.dumps(dict(type=kind, **fields), ensure_ascii=False))

def release():
    (root / "received").touch()
    while not (root / "release").exists():
        time.sleep(.005)

req = receive("prompt", message="Please check café\u2028next")
print('{"type":"agent_settled","aborted":true}', file=sys.stderr)
if mode == "lost":
    release()
disposition = mode if mode in ("handled", "queued") else "started"
# Pi 1.12.0 with pi-fabric 0.154.3 can clear its status before the response.
if mode == "compaction":
    emit("extension_ui_request", id="2db08b66-167d-4a76-bfac-255c9ad098f8",
         method="setStatus", statusKey="fabric-permissions")
emit("response", command="prompt", id=req, success=True, data=dict(disposition=disposition))
if mode == "queued":
    emit("message_update", text="café\u2028next")
    emit("agent_end")
    emit("auto_retry_start")
    release()
    emit("auto_retry_end")
    emit("agent_end")
elif mode == "compaction":
    emit("extension_ui_request", id="9026bfd7-b0f0-4229-8f3b-3d3514ddc699",
         method="setStatus", statusKey="fabric-permissions", statusText="private permission status")
    emit("agent_end", messages=[], willRetry=False)
    emit("compaction_start", reason="threshold")
    emit("summarization_retry_scheduled", attempt=1, maxAttempts=3, delayMs=2000, errorMessage="terminated")
    emit("summarization_retry_attempt_start", source="compaction", reason="threshold")
    emit("summarization_retry_finished")
    emit("compaction_end", reason="threshold", aborted=False, willRetry=False,
         result=dict(summary="Summary", firstKeptEntryId="abc123", tokensBefore=150000))
    release()
elif mode == "abort":
    abort = receive("abort")
    assert abort != req
    emit("response", command="abort", id=abort, success=True)
elif mode == "exit":
    sys.exit(0)
if mode != "handled":
    emit("agent_settled", aborted=mode == "abort")
if mode == "lost":
    (root / "sent").touch()
# EOF proves there were no duplicate prompts, aborts, UI replies or partial writes.
assert sys.stdin.buffer.read() == b""
"#;

struct Script {
    child: Child,
    root: tempfile::TempDir,
}

impl Script {
    fn start(mode: &str) -> (Peer, Self) {
        let root = tempfile::tempdir().unwrap();
        let child = Command::new("python3")
            .args(["-I", "-u", "-c", PEER, mode])
            .arg(root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut script = Self { child, root };
        let peer = Peer::new(
            script.child.stdin.take().unwrap(),
            script.child.stdout.take().unwrap(),
        )
        .unwrap();
        (peer, script)
    }

    fn state(&self) -> PathBuf {
        self.root.path().join("state")
    }

    fn wait(&self, name: &str) {
        let until = deadline();
        while !self.root.path().join(name).exists() {
            assert!(Instant::now() < until, "waiting for {name}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn release(&self) {
        fs::write(self.root.path().join("release"), "").unwrap();
    }

    fn finish(mut self, peer: Peer) {
        drop(peer);
        let status = self.child.wait().unwrap();
        let stderr = std::io::read_to_string(self.child.stderr.take().unwrap()).unwrap();
        assert!(status.success(), "{status}: {stderr}");
        assert_eq!(stderr.trim(), r#"{"type":"agent_settled","aborted":true}"#);
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn prompt() -> Prompt<'static> {
    Prompt {
        project: "project",
        actor: "actor",
        attempt: "attempt",
        session: "session",
        message_id: "message",
        text: MESSAGE,
        generation: 1,
    }
}

#[test]
fn handled_finishes_without_settlement_and_survives_reopen() {
    let (mut peer, script) = Script::start("handled");
    let state = script.state();
    let prompt = prompt();
    let mut delivery = Delivery::open(&state, Target::New, &prompt, &mut peer).unwrap();
    assert_eq!(
        delivery.submit(deadline()).unwrap().prompt,
        Disposition::Unknown
    );
    let handled = delivery.observe(deadline()).unwrap();
    assert_eq!(handled.prompt, Disposition::Handled);
    assert_eq!(handled.cancel, Cancellation::None);
    assert_eq!(handled.settled, None);
    assert!(handled.is_finished());

    let id = delivery.id();
    drop(delivery);
    let mut reopened = Delivery::open(&state, Target::Existing(id), &prompt, &mut peer).unwrap();
    assert_eq!(reopened.status(), handled);
    assert_eq!(reopened.submit(deadline()).unwrap(), handled);
    drop(reopened);
    script.finish(peer);
}

#[test]
fn queued_waits_through_agent_end_and_delayed_retry_for_settlement() {
    waits_for_settlement("queued", Disposition::Queued);
}

#[test]
fn started_waits_through_status_and_compaction_for_settlement() {
    waits_for_settlement("compaction", Disposition::Started);
}

fn waits_for_settlement(mode: &str, disposition: Disposition) {
    let (mut peer, script) = Script::start(mode);
    let state = script.state();
    let prompt = prompt();
    let mut delivery = Delivery::open(&state, Target::New, &prompt, &mut peer).unwrap();
    delivery.submit(deadline()).unwrap();
    let pending = delivery.observe(deadline()).unwrap();
    assert_eq!(pending.prompt, disposition);
    assert_eq!(pending.settled, None);
    assert!(!pending.is_finished());
    script.wait("received");
    let error = delivery
        .observe(Instant::now() + Duration::from_millis(200))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    assert_eq!(delivery.status(), pending);

    script.release();
    let settled = delivery.observe(deadline()).unwrap();
    assert_eq!(settled.prompt, disposition);
    assert_eq!(settled.settled, Some(Settlement::Settled));
    assert!(settled.is_finished());
    drop(delivery);
    script.finish(peer);
}

#[test]
fn abort_acknowledgment_is_distinct_from_aborted_settlement() {
    let (mut peer, script) = Script::start("abort");
    let state = script.state();
    let prompt = prompt();
    let mut delivery = Delivery::open(&state, Target::New, &prompt, &mut peer).unwrap();
    delivery.submit(deadline()).unwrap();
    assert_eq!(
        delivery.observe(deadline()).unwrap().prompt,
        Disposition::Started
    );

    let pending = delivery.abort(deadline()).unwrap();
    assert_eq!(pending.cancel, Cancellation::Unknown);
    assert_eq!(pending.settled, None);
    let acknowledged = delivery.observe(deadline()).unwrap();
    assert_eq!(acknowledged.cancel, Cancellation::Acknowledged);
    assert_eq!(acknowledged.settled, None);
    assert!(!acknowledged.is_finished());

    assert_eq!(delivery.abort(deadline()).unwrap(), acknowledged);
    let settled = delivery.observe(deadline()).unwrap();
    assert_eq!(settled.cancel, Cancellation::Acknowledged);
    assert_eq!(settled.settled, Some(Settlement::Aborted));
    assert!(settled.is_finished());
    drop(delivery);
    script.finish(peer);
}

#[test]
fn lost_acknowledgment_reopens_on_the_same_peer_without_resubmission() {
    let (mut peer, script) = Script::start("lost");
    let state = script.state();
    let prompt = prompt();
    let mut delivery = Delivery::open(&state, Target::New, &prompt, &mut peer).unwrap();
    let unknown = delivery.submit(deadline()).unwrap();
    assert_eq!(unknown.prompt, Disposition::Unknown);
    script.wait("received");
    let error = delivery
        .observe(Instant::now() + Duration::from_millis(200))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::TimedOut);
    // The peer has sent the receipt, but this client detaches without observing it.
    script.release();
    script.wait("sent");
    let id = delivery.id();
    drop(delivery);

    let mut reopened = Delivery::open(&state, Target::Existing(id), &prompt, &mut peer).unwrap();
    assert_eq!(reopened.status(), unknown);
    assert_eq!(reopened.submit(deadline()).unwrap(), unknown);
    assert_eq!(
        reopened.observe(deadline()).unwrap().prompt,
        Disposition::Started
    );
    let settled = reopened.observe(deadline()).unwrap();
    assert_eq!(settled.settled, Some(Settlement::Settled));
    assert!(settled.is_finished());
    drop(reopened);

    let mut completed = Delivery::open(&state, Target::Existing(id), &prompt, &mut peer).unwrap();
    assert_eq!(completed.status(), settled);
    assert_eq!(completed.submit(deadline()).unwrap(), settled);
    drop(completed);
    script.finish(peer);
}

#[test]
fn exit_after_acceptance_leaves_the_turn_unsettled() {
    let (mut peer, script) = Script::start("exit");
    let state = script.state();
    let mut delivery = Delivery::open(&state, Target::New, &prompt(), &mut peer).unwrap();
    delivery.submit(deadline()).unwrap();
    let accepted = delivery.observe(deadline()).unwrap();
    assert_eq!(accepted.prompt, Disposition::Started);
    assert!(delivery.observe(deadline()).is_err());
    assert_eq!(delivery.status(), accepted);
    assert!(!accepted.is_finished());
    drop(delivery);
    script.finish(peer);
}
