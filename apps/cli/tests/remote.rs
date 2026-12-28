#![cfg(all(feature = "remote", target_os = "linux"))]

// The real stdio helper runs against a pre-provisioned temporary review.
// No client transport, accounts, credentials or live hosts are involved.
use kaji_runtime::review;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

struct Fixture {
    login: tempfile::TempDir,
    assignment: PathBuf,
    req: Value,
}

impl Fixture {
    fn new() -> Self {
        let login = tempfile::tempdir().unwrap();
        let root = login.path().join("project");
        let catalog = login.path().join("catalog");
        let assignment = login.path().join(".kaji-remote-review");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&catalog).unwrap();
        fs::write(root.join("lib.rs"), "pub fn load() {}\n").unwrap();
        fs::write(root.join("other.rs"), "fn load() {} // private marker\n").unwrap();
        fs::write(
            catalog.join("coverage.kaji"),
            r#"{let h=kaji.grep("fn load(").await?;Ok(kaji.read(h,1).await?)}"#,
        )
        .unwrap();
        let info = review::start(
            &assignment,
            &root,
            &catalog,
            "coverage",
            vec!["lib.rs".into()],
        )
        .unwrap();
        let req = json!({"action":"review","protocol":"kaji-ssh-review/1","runtime":kaji_runtime::VERSION,
            "arch":std::env::consts::ARCH,"os":"linux","digest":info.digest,"reviewer":"coverage"});
        Self {
            login,
            assignment,
            req,
        }
    }

    fn send(&self, request: &Value, stdout: Stdio) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .args(["remote", "helper"])
            .env_clear()
            .current_dir(self.login.path())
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
        let mut req = self.req.clone();
        req["action"] = json!(action);
        let output = self.send(&req, Stdio::piped());
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

#[test]
fn helper_never_runs_or_exports_a_locally_queued_review() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let f = Fixture::new();
    let until = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 300;
    let grant =
        review::RunGrant::open(&f.assignment, f.req["digest"].as_str().unwrap(), until).unwrap();
    let queued = grant.queue().unwrap();
    for revision in [2, 3] {
        for action in ["show", "review"] {
            for digest in [f.req["digest"].as_str().unwrap(), &queued.digest] {
                let mut req = f.req.clone();
                req["action"] = json!(action);
                req["digest"] = json!(digest);
                let out = f.send(&req, Stdio::piped());
                assert!(!out.status.success() && out.stdout.is_empty());
            }
        }
        assert_eq!(review::show(&f.assignment).unwrap().view.revision, revision);
        let done = review::decide(&f.assignment, &queued.digest, review::Action::Run).unwrap();
        assert_eq!(done.view.revision, 3);
    }
}

#[test]
fn lost_response_recovers_the_same_journaled_report_without_fresh_reads() {
    let f = Fixture::new();
    let ready = f.ok("show");
    assert_eq!(ready["outcome"]["status"], "ready");
    assert_eq!(review::show(&f.assignment).unwrap().view.revision, 1);
    let closed = File::options().write(true).open("/dev/full").unwrap();
    assert!(!f.send(&f.req, closed.into()).status.success());
    fs::remove_file(f.login.path().join("project/lib.rs")).unwrap();
    let recovered = f.ok("show");
    assert_eq!(recovered["session"], ready["session"]);
    assert_eq!(recovered["outcome"]["request"], f.req["digest"]);
    assert_eq!(recovered["outcome"]["calls"], 2);
    assert_eq!(
        recovered["outcome"]["result"]["Ok"]["text"],
        "pub fn load() {}\n"
    );
    assert!(!recovered.to_string().contains("private marker"));
    let repeated = f.ok("review");
    assert_eq!(repeated["receipt"], recovered["receipt"]);
    assert_eq!(repeated["outcome"], recovered["outcome"]);
    assert_eq!(review::show(&f.assignment).unwrap().view.revision, 2);
}

#[test]
fn helper_refuses_overrides_wrong_identity_and_changed_inputs_before_reporting() {
    let f = Fixture::new();
    for (field, value) in [
        ("root", "/"),
        ("files", "other.rs"),
        ("command", "unexpected"),
        ("reviewer", "../outside"),
        ("digest", "wrong"),
        ("protocol", "other"),
        ("runtime", "old"),
        ("arch", "different"),
        ("action", "shell"),
        ("extra", &"x".repeat(512)),
    ] {
        let mut req = f.req.clone();
        req[field] = json!(value);
        let out = f.send(&req, Stdio::piped());
        assert!(!out.status.success() && out.stdout.is_empty(), "{field}");
    }
    fs::write(f.login.path().join("project/lib.rs"), "fn load() {}\n").unwrap();
    assert!(!f.send(&f.req, Stdio::piped()).status.success());
    assert_eq!(review::show(&f.assignment).unwrap().view.revision, 1);
    let f = Fixture::new();
    fs::write(f.login.path().join("catalog/coverage.kaji"), "{ Ok(true) }").unwrap();
    assert!(!f.send(&f.req, Stdio::piped()).status.success());
    assert_eq!(review::show(&f.assignment).unwrap().view.revision, 1);
}
