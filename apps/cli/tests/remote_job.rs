#![cfg(all(feature = "remote", feature = "fix", target_os = "linux"))]

#[path = "support/lost_start.rs"]
mod lost_start;

// Exercise the real helper and detached process through pipes, entirely offline.
use kaji_runtime::fix::{self, Decision, Review};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

const PATCH: &str = "--- a/answer\n+++ b/answer\n@@ -1 +1 @@\n-wrong\n+right\n";

struct Job {
    login: tempfile::TempDir,
    dir: PathBuf,
    request: Value,
    from_draft: bool,
}

impl Job {
    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let login = tempfile::tempdir().unwrap();
        let repo = login.path().join("project");
        let dir = login.path().join(".kaji-remote-job");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join("answer"), "wrong\n").unwrap();
        for args in [
            &["init", "-q"][..],
            &["add", "answer"],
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
                    .env_clear()
                    .current_dir(&repo)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        (login, repo, dir)
    }

    fn new() -> Self {
        let (login, repo, dir) = Self::fixture();
        let argv = ["/usr/bin/grep", "-qx", "right", "answer"]
            .map(String::from)
            .into();
        let proposal = fix::propose(&repo, &dir, PATCH.into(), argv).unwrap();
        Self::bind(login, dir, proposal, false)
    }

    fn bind(login: tempfile::TempDir, dir: PathBuf, proposal: Review, from_draft: bool) -> Self {
        let request = json!({
            "protocol":"kaji-ssh-job/1","runtime":kaji_runtime::VERSION,"os":"linux","arch":std::env::consts::ARCH,
            "action":"start","id":proposal.session,"digest":proposal.digest,
        });
        Self {
            login,
            dir,
            request,
            from_draft,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kaji"));
        command
            .args(["remote", "job-helper"])
            .args(self.from_draft.then_some("--draft"))
            .env_clear()
            .current_dir(self.login.path());
        command
    }

    fn send(&self, request: &Value, stdout: Stdio) -> Output {
        let mut child = self
            .command()
            .stdin(Stdio::piped())
            .stdout(stdout)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, action: &str) -> Value {
        let mut req = self.request.clone();
        req["action"] = json!(action);
        let out = self.send(&req, Stdio::piped());
        assert!(out.status.success(), "{out:?}");
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["request"], req);
        assert_eq!(reply["id"], self.request["id"]);
        if action != "collect" {
            assert!(reply.get("patch").is_none());
            assert!(!reply.to_string().contains("/usr/bin/grep"));
        }
        reply
    }

    fn reject(&self, key: &str, value: Value) {
        let mut req = self.request.clone();
        req[key] = value;
        let out = self.send(&req, Stdio::piped());
        assert!(!out.status.success() && out.stdout.is_empty(), "{key}");
    }
}

#[test]
fn lost_start_rejoins_one_verification_and_only_the_host_can_accept() {
    verify(&Job::new(), PATCH);
}

#[cfg(feature = "author")]
#[tokio::test]
async fn only_the_forced_draft_helper_can_verify_the_preview_without_a_model_key() {
    use fix::author::{self, Provider};
    let (login, repo, dir) = Job::fixture();
    let argv = ["/usr/bin/grep", "-qx", "right", "answer"]
        .map(String::from)
        .into();
    let plan = author::draft(
        &repo,
        &dir,
        "answer",
        "Make it right",
        argv,
        Provider::Recorded,
    )
    .unwrap();
    let proposal = author::generate(
        &dir,
        &plan.digest,
        Provider::Recorded,
        Some(r#"{"before":"wrong","after":"right"}"#),
    )
    .await
    .unwrap();
    let patch = proposal.proposal().patch.clone();
    assert!(patch.ends_with("-wrong\n+right\n"));
    let mut job = Job::bind(login, dir.join("fix"), proposal, false);
    job.reject("action", json!("start"));
    job.from_draft = true;
    job.reject("digest", json!(plan.digest));
    job.reject("draft", json!(true));
    verify(&job, &patch);
    assert_eq!(author::show(&dir).unwrap().digest, plan.digest);
}

fn verify(job: &Job, patch: &str) {
    assert_eq!(job.ok("show")["status"], "not_submitted");
    job.reject("action", json!("collect"));
    let request = job.request.to_string();
    let (retry, worker_exit) = lost_start::retry(job.command(), request.as_bytes());
    assert_eq!(retry["request"], job.request);
    assert_eq!(retry["id"], job.request["id"]);
    assert_eq!(retry["reused"], true);
    // The observer has already reaped the worker.
    let result = job.ok("show");
    assert_eq!(job.ok("start")["reused"], true);
    assert_eq!(job.ok("show"), result);
    job.reject("action", json!("accept"));
    job.reject("action", json!("collect"));
    if result["status"] == "failed" {
        assert_eq!(worker_exit, Some(1));
        let review = Review::show(&job.dir).unwrap();
        assert!(
            matches!(review.steps().last(),Some(fix::Step::Failed{reason}) if reason=="sandbox unavailable")
        );
        assert!(std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none());
        return;
    }
    assert_eq!(worker_exit, Some(0));
    assert_eq!(result["status"], "awaiting_acceptance");
    assert_eq!(result["revision"], 7);
    assert_eq!(result["baseline"]["code"], 1);
    assert_eq!(result["candidate"]["code"], 0);
    assert_eq!(result["cleanup_pending"], false);
    job.reject("digest", result["digest"].clone());
    let accepted = fix::decide(
        &job.dir,
        result["digest"].as_str().unwrap(),
        Decision::Accept,
    )
    .unwrap();
    let mut request = job.request.clone();
    for action in ["show", "collect"] {
        request["action"] = json!(action);
        request["digest"] = json!(accepted.digest);
        let stale = job.send(&request, Stdio::piped());
        assert!(!stale.status.success() && stale.stdout.is_empty());
    }
    request["digest"] = job.request["digest"].clone();
    let full = File::options().write(true).open("/dev/full").unwrap();
    assert!(!job.send(&request, full.into()).status.success());
    let collected = job.ok("collect");
    assert_eq!(collected["digest"], accepted.digest);
    assert_eq!(collected["patch"], patch);
    assert_eq!(job.ok("collect"), collected);
    assert_eq!(job.ok("start")["status"], "accepted");
    assert_eq!(job.ok("show")["revision"], 8);
    assert_eq!(
        fs::read(job.login.path().join("project/answer")).unwrap(),
        b"wrong\n"
    );
}

#[test]
fn an_unconfirmed_reservation_stays_uncertain_across_reconnects() {
    let job = Job::new();
    let id = job.request["id"].as_str().unwrap();
    let digest = job.request["digest"].as_str().unwrap();
    // Crash after the durable reservation, before a worker claims it.
    File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(job.dir.join(format!("job-{id}-{digest}")))
        .unwrap()
        .sync_all()
        .unwrap();
    let before = job.ok("show");
    assert_eq!(before["status"], "uncertain");
    assert_eq!(before["digest"], digest);
    let (retry, worker_exit) = lost_start::retry(job.command(), job.request.to_string().as_bytes());
    assert_eq!(worker_exit, None);
    assert_eq!(retry["reused"], true);
    assert_eq!(retry["status"], "uncertain");
    assert_eq!(job.ok("show"), before);
    job.reject("action", json!("collect"));
}

#[test]
fn mismatched_approvals_and_injected_authority_cannot_reserve_the_job() {
    let job = Job::new();
    for (key, value) in [
        ("action", json!("accept")),
        ("action", json!("--worker")),
        ("protocol", json!("kaji-ssh-review/1")),
        ("arch", json!("other")),
        ("root", json!("/tmp")),
        ("argv", json!(["/usr/bin/true"])),
        ("patch", json!(PATCH)),
        ("id", json!("1")),
        ("digest", json!("f".repeat(64))),
    ] {
        job.reject(key, value);
    }
    assert_eq!(job.ok("show")["status"], "not_submitted");
    fix::decide(
        &job.dir,
        job.request["digest"].as_str().unwrap(),
        Decision::Discard,
    )
    .unwrap();
    job.reject("action", json!("start"));
    assert!(job.dir.read_dir().unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"job-")
    }));
}
