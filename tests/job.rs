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
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let dir = temp.path().join("state");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("answer"), "wrong\n").unwrap();
        fs::write(
            repo.join("test.py"),
            r#"
import os, time
assert 'KAJI_PRIVATE_FIXTURE' not in os.environ
time.sleep(.4)
assert open('answer').read().strip() == 'right'
"#,
        )
        .unwrap();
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
    // Lose the response after the background process was launched.
    let lost = job.cmd("start", token).stdout(full()).output().unwrap();
    assert!(!lost.status.success());
    let duplicate = job.ok("start", token);
    assert_eq!(duplicate["reused"], true);
    assert_eq!(duplicate["id"], *id);
    let first = job.until(|s| {
        matches!(
            s["status"].as_str(),
            Some("running" | "failed" | "awaiting_acceptance")
        )
    });
    let result =
        job.until(|s| matches!(s["status"].as_str(), Some("failed" | "awaiting_acceptance")));
    if result["status"] == "failed" {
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
    assert_eq!(first["status"], "running");
    assert_eq!(result["review"]["revision"], 7);
    assert_eq!(result["review"]["steps"][3]["report"]["code"], 1);
    assert_eq!(result["review"]["steps"][6]["report"]["code"], 0);
    assert!(!job.collect().status.success());
    // The worker still owns this lock while the final transaction
    // is being read back. Acceptance must wait for the handoff.
    let lock = File::open(job.dir.join(format!("job-{id}-{}", job.proposal.digest))).unwrap();
    lock.lock().unwrap();
    assert_eq!(job.show()["status"], "running");
    drop(lock);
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
    let interrupted = job.show();
    assert_eq!(interrupted["status"], "uncertain");
    assert_eq!(job.ok("start", token)["status"], "uncertain");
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
fn supervisor_can_read_lease_holds_without_restarting_a_worker() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let controller = fix::lease::Controller::create(dir.path(), "fixture", 100).unwrap();
    let id = controller.ledger().id.clone();
    drop(controller);
    let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .args(["job", "leases"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["ledger"]["id"], id);
    assert_eq!(result["committed_microusd"], "0");
    assert_eq!(result["ledger"]["budget_microusd"], 100);
}
