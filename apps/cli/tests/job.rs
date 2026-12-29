#![cfg(all(feature = "fix", target_os = "linux"))]

use kaji_runtime::fix::{self, Decision, Review};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

const PATCH: &str = "--- a/answer\n+++ b/answer\n@@ -1 +1 @@\n-wrong\n+right\n";

struct Job {
    _temp: tempfile::TempDir,
    dir: PathBuf,
    proposal: Review,
}

impl Job {
    fn new() -> Self {
        Self::with_script(
            r#"
import os, time
assert 'KAJI_PRIVATE_FIXTURE' not in os.environ
time.sleep(.4)
assert open('answer').read().strip() == 'right'
"#,
        )
    }

    fn with_script(script: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let dir = temp.path().join("state");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("answer"), "wrong\n").unwrap();
        fs::write(repo.join("test.py"), script).unwrap();
        for args in [
            &["init", "-q"][..],
            &["add", "."],
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&repo)
                    .env_clear()
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let argv = ["/usr/bin/python3", "-B", "test.py"]
            .map(String::from)
            .into();
        let proposal = fix::propose(&repo, &dir, PATCH.into(), argv).unwrap();
        Self {
            _temp: temp,
            dir,
            proposal,
        }
    }
    fn cmd(&self, op: &str, key: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kaji"));
        cmd.env_clear()
            .env("KAJI_PRIVATE_FIXTURE", "not inherited")
            .args(["job", op])
            .arg(&self.dir)
            .arg(key);
        cmd
    }
    fn ok(&self, op: &str, key: &str) -> Value {
        let output = self.cmd(op, key).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }
    fn show(&self) -> Value {
        self.ok("show", &self.proposal.session)
    }
    fn until(&self, predicate: impl Fn(&Value) -> bool) -> Value {
        let start = Instant::now();
        loop {
            let state = self.show();
            if predicate(&state) {
                return state;
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "job did not settle: {state}"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
    fn collect(&self) -> Output {
        self.cmd("collect", &self.proposal.session)
            .output()
            .unwrap()
    }
    fn reserve(&self) {
        let name = format!("job-{}-{}", self.proposal.session, self.proposal.digest);
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(self.dir.join(name))
            .unwrap()
            .sync_all()
            .unwrap();
    }
}

fn full() -> File {
    File::options().write(true).open("/dev/full").unwrap()
}

#[test]
fn lost_acknowledgement_rejoins_one_worker_and_export_is_repeatable() {
    let job = Job::new();
    let token = &job.proposal.digest;
    let id = &job.proposal.session;
    // A dedicated Linux subreaper adopts only these clients' detached workers.
    // Count even a duplicate that exits immediately without writing the journal.
    let observer = r#"
import ctypes, json, os, signal, subprocess, sys

signal.alarm(15)
PR_SET_CHILD_SUBREAPER = 36
assert ctypes.CDLL(None).prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0
start = sys.argv[1:]
with open("/dev/full", "wb") as full:
    lost = subprocess.run(start, stdout=full)
assert lost.returncode == 1, lost
# Require a child before retrying, without waiting for it to finish or reaping it.
os.waitid(os.P_ALL, 0, os.WEXITED | os.WNOHANG | os.WNOWAIT)
retry = subprocess.run(start, stdout=subprocess.PIPE, check=True)
workers = []
while True:
    try:
        pid, status = os.waitpid(-1, 0)
    except ChildProcessError:
        break
    workers.append((pid, os.waitstatus_to_exitcode(status)))
print(json.dumps([json.loads(retry.stdout), workers]))
"#;
    let start = job.cmd("start", token);
    let out = Command::new("/usr/bin/python3")
        .env_clear()
        .env("KAJI_PRIVATE_FIXTURE", "not inherited")
        .args(["-I", "-c", observer])
        .arg(start.get_program())
        .args(start.get_args())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let (duplicate, workers): (Value, Vec<(u32, i32)>) =
        serde_json::from_slice(&out.stdout).unwrap();
    let &[(_, worker_exit)] = workers.as_slice() else {
        panic!("expected one detached worker, got {workers:?}");
    };
    assert_eq!(duplicate["reused"], true);
    assert_eq!(duplicate["id"], *id);
    let result = job.show();
    if result["status"] == "failed" {
        assert_eq!(worker_exit, 1);
        assert_eq!(
            result["review"]["steps"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["reason"],
            "sandbox unavailable"
        );
        assert!(std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none());
        assert!(!job.collect().status.success());
        return;
    }
    assert_eq!(worker_exit, 0);
    assert_eq!(result["status"], "awaiting_acceptance");
    assert_eq!(result["review"]["revision"], 7);
    assert_eq!(result["review"]["steps"][3]["report"]["code"], 1);
    assert_eq!(result["review"]["steps"][6]["report"]["code"], 0);
    assert!(!job.collect().status.success());
    // The worker still owns this lock while the final transaction
    // is being read back. Acceptance must wait for the handoff.
    let lock = File::open(job.dir.join(format!("job-{id}-{}", job.proposal.digest))).unwrap();
    lock.lock().unwrap();
    assert_eq!(job.show()["status"], "running");
    lock.unlock().unwrap();
    assert_eq!(job.show()["status"], "awaiting_acceptance");
    let latest = result["review"]["digest"].as_str().unwrap();
    assert!(!job.cmd("start", latest).output().unwrap().status.success());
    let accepted = fix::decide(&job.dir, latest, Decision::Accept).unwrap();
    assert!(
        !job.cmd("collect", id)
            .stdout(full())
            .output()
            .unwrap()
            .status
            .success()
    );
    for _ in 0..2 {
        let collected = job.collect();
        assert!(collected.status.success());
        assert_eq!(collected.stdout, PATCH.as_bytes());
    }
    assert_eq!(job.ok("start", token)["status"], "accepted");
    assert_eq!(job.show()["review"]["digest"], accepted.digest);
    assert_eq!(job.ok("stop", id)["status"], "accepted");
    assert_eq!(
        fs::read(job.proposal.proposal().source.join("answer")).unwrap(),
        b"wrong\n"
    );
}

#[test]
fn stale_approvals_and_wrong_ids_do_not_launch_or_export() {
    let job = Job::new();
    let token = &job.proposal.digest;
    for (op, key) in [
        ("start", "old"),
        ("show", "other"),
        ("stop", "other"),
        ("stop", job.proposal.session.as_str()),
        ("collect", "other"),
        ("--worker", token.as_str()),
    ] {
        assert!(!job.cmd(op, key).output().unwrap().status.success());
    }
    assert_eq!(Review::show(&job.dir).unwrap().digest, *token);
    fix::decide(&job.dir, token, Decision::Discard).unwrap();
    assert!(!job.cmd("start", token).output().unwrap().status.success());
    assert!(
        !job.cmd("show", &job.proposal.session)
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn changed_source_stays_failed_and_a_blocked_cleanup_remains_visible() {
    let job = Job::new();
    fs::write(job.proposal.proposal().source.join("answer"), "changed\n").unwrap();
    let token = &job.proposal.digest;
    // Concurrent requests may observe an existing receipt before the worker
    // claims it. Exactly one client may create the reservation.
    let clients: Vec<_> = (0..6)
        .map(|_| {
            job.cmd("start", token)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut created = 0;
    for client in clients {
        let output = client.wait_with_output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(receipt["id"], job.proposal.session);
        if receipt["reused"] == false {
            created += 1;
        }
    }
    assert_eq!(created, 1);
    let failed = job.until(|s| s["status"] == "start_failed");
    assert!(
        failed["error"].as_str().unwrap().contains("source changed"),
        "{failed}"
    );
    assert_eq!(job.ok("start", token)["status"], "start_failed");
    fs::write(job.dir.join("test-copy-interrupted"), "keep").unwrap();
    assert!(fix::decide(&job.dir, token, Decision::Discard).is_err());
    let cleanup = job.show();
    assert_eq!(cleanup["cleanup_pending"], true);
    assert_eq!(cleanup["status"], "cleanup_pending");
    assert_eq!(cleanup["test_copies"][0], "test-copy-interrupted");
}

#[test]
fn interrupted_worker_is_uncertain_and_cannot_be_relaunched() {
    let job = Job::new();
    let token = &job.proposal.digest;
    job.reserve();
    let mut worker = job
        .cmd("--worker", token)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let active = job.until(|s| s["review"]["revision"] == 3 || s["status"] == "failed");
    if active["status"] == "failed" {
        worker.wait().unwrap();
        assert_eq!(
            active["review"]["steps"][3]["reason"],
            "sandbox unavailable"
        );
        assert!(std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none());
        return;
    }
    worker.kill().unwrap();
    worker.wait().unwrap();
    // A helper between fork and exec can still hold the receipt after
    // the worker exits. Wait for the handoff, then check the exact outcome.
    let interrupted = job.until(|s| s["status"] != "running");
    assert_eq!(interrupted["status"], "uncertain");
    let retry = job.ok("start", token);
    assert_eq!(retry["reused"], true);
    assert_eq!(retry["status"], "uncertain");
    assert!(
        !job.cmd("--worker", token)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(job.show()["review"], interrupted["review"]);
}

#[test]
fn a_stop_before_claim_prevents_test_dispatch_and_survives_a_lost_reply() {
    let job = Job::new();
    job.reserve();
    let id = &job.proposal.session;
    let token = &job.proposal.digest;
    let lost = job.cmd("stop", id).stdout(full()).output().unwrap();
    assert!(!lost.status.success());
    let pending = job.show();
    assert_eq!(pending["stop_requested"], true);
    assert_eq!(pending["status"], "uncertain");
    assert!(
        job.cmd("--worker", token)
            .output()
            .unwrap()
            .status
            .success()
    );
    let stopped = job.show();
    assert_eq!(stopped["status"], "stopped");
    assert_eq!(stopped["review"]["revision"], 3);
    assert_eq!(job.ok("stop", id), stopped);
    assert_eq!(job.ok("start", token)["reused"], true);
    assert_eq!(job.show(), stopped);
}

#[test]
fn stopping_a_job_reaps_detached_descendants_before_handoff() {
    for phase in ["wrong", "right"] {
        let job = Job::with_script(&format!(
            r#"
import fcntl, os, time
value = open("answer").read().strip()
if value == "{phase}":
    if os.fork() == 0:
        os.setsid()
        lock = open("answer")
        fcntl.flock(lock, fcntl.LOCK_EX)
    time.sleep(30)
assert value == "right"
"#
        ));
        let id = &job.proposal.session;
        let token = &job.proposal.digest;
        job.ok("start", token);
        let start = Instant::now();
        // Hold a descriptor to the actual staged inode across cleanup.
        let lock = loop {
            let view = job.show();
            if view["status"] == "failed" {
                assert_eq!(view["review"]["steps"][3]["reason"], "sandbox unavailable");
                assert!(std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none());
                return;
            }
            if let Some(copy) = view["test_copies"][0].as_str()
                && let Ok(file) = File::open(job.dir.join(copy).join("answer"))
                && matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock))
            {
                break file;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{view}");
            thread::sleep(Duration::from_millis(10));
        };
        let wrong = job.cmd("stop", "wrong-id").output().unwrap();
        assert!(!wrong.status.success());
        assert_eq!(job.show()["stop_requested"], false);
        job.ok("stop", id);
        let done = job.until(|state| state["status"] == "stopped");
        lock.try_lock().unwrap();
        assert_eq!(done["cleanup_pending"], false);
        let expected = if phase == "wrong" { 4 } else { 7 };
        assert_eq!(done["review"]["revision"], expected);
        let digest = done["review"]["digest"].as_str().unwrap();
        for action in [Decision::Resume, Decision::Accept] {
            assert!(fix::decide(&job.dir, digest, action).is_err());
        }
        assert_eq!(job.ok("stop", id), done);
        assert_eq!(job.ok("start", token)["status"], "stopped");
        assert!(!job.collect().status.success());
        fix::decide(&job.dir, digest, Decision::Discard).unwrap();
        assert_eq!(job.show()["status"], "cleaned");
    }
}

#[test]
fn supervisor_can_read_lease_holds_without_restarting_a_worker() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let controller = fix::lease::Controller::create(dir.path(), "fixture", 100).unwrap();
    let id = controller.ledger().id.clone();
    drop(controller);
    let path = dir.path().to_str().unwrap();
    let job = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .arg("job")
            .args(args)
            .output()
            .unwrap()
    };
    let out = job(&["leases", path]);
    assert!(out.status.success(), "{out:?}");
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["ledger"]["id"], id);
    assert_eq!(result["committed_microusd"], "0");
    assert_eq!(result["inventory_conflicts"], serde_json::json!({}));
    assert_eq!(result["ledger"]["budget_microusd"], 100);
    assert_eq!(
        result["recovery"],
        serde_json::json!({
            "unconfirmed_resources": [], "awaiting_invoice": [], "incomplete_exports": []
        })
    );

    let out = job(&["leases", path, "--availability"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout.as_slice(), b"{}\n");
    for args in [
        &["leases"][..],
        &["leases", path, "--unknown"],
        &["leases", "--availability", path],
        &["leases", path, "--availability", "--availability"],
        &["leases", path, "--availability", "extra"],
    ] {
        let out = job(args);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    }
    let help = job(&["--help"]);
    assert!(help.status.success(), "{help:?}");
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("kaji job leases DIR [--availability]")
    );
}
