#![cfg(all(feature = "fix", feature = "remote", target_os = "linux"))]

use kaji_runtime::fix::{self, Decision, team};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use tempfile::TempDir;

struct Team {
    home: TempDir,
    dir: PathBuf,
    board: String,
}

fn create(dir: &Path) -> String {
    let graph = json!({"id":"init","lead":"lee","peers":["ada","bob"],"attempts":4,
        "tasks":[{"id":"patch","requires":[]},{"id":"next","requires":["patch"]}]});
    team::create(dir, serde_json::from_value(graph).unwrap())
        .unwrap()
        .board
}

fn command(id: &str, expected: u64, action: Value) -> Value {
    json!({"op":"send","id":id,"expected":expected,"action":action})
}

fn claim() -> Value {
    command("claim", 1, json!({"type":"claim","task":"patch"}))
}

fn invoke(path: &Path, input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .args(["team", "peer-helper"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    if !output.status.success() {
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"Team request unconfirmed\n");
    }
    output
}

impl Team {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let dir = home.path().join("team");
        let board = create(&dir);
        let team = Self { home, dir, board };
        for member in ["ada", "bob"] {
            let root = team.home.path().join(member);
            fs::create_dir(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            team.bind(member, &root);
        }
        team
    }

    fn path(&self, member: &str) -> PathBuf {
        self.home.path().join(format!("{member}.json"))
    }

    fn bind(&self, member: &str, root: &Path) {
        let path = self.path(member);
        let config = json!({"dir":self.dir,"board":self.board,"member":member,"fix_root":root});
        fs::write(&path, config.to_string()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn request(&self, member: &str, body: Value) -> Value {
        json!({"protocol":"kaji-team/1","runtime":kaji_runtime::VERSION,"os":"linux","arch":std::env::consts::ARCH,"board":self.board,"member":member,"body":body})
    }

    fn ok(&self, member: &str, body: Value) -> Value {
        let req = self.request(member, body);
        let out = invoke(&self.path(member), req.to_string().as_bytes());
        assert!(out.status.success(), "{req} {out:?}");
        assert!(out.stderr.is_empty());
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["request"], req);
        let result = &reply["result"];
        assert_eq!(result["member"], member);
        assert_eq!(result["board"], self.board);
        assert!(
            !result
                .to_string()
                .contains(self.home.path().to_str().unwrap())
        );
        result.clone()
    }

    fn deny(&self, member: &str, body: Value) {
        let req = self.request(member, body);
        assert!(
            !invoke(&self.path(member), req.to_string().as_bytes())
                .status
                .success(),
            "{req}"
        );
    }

    fn lead(&self, expected: u64, action: Value) {
        let req = json!({"id":format!("op-{expected}"),"board":self.board,
            "actor":"lee","expected":expected,"action":action});
        team::send(&self.dir, serde_json::from_value(req).unwrap()).unwrap();
    }
}

#[test]
fn a_peer_cannot_select_an_actor_or_recover_another_peers_receipt() {
    let t = Team::new();
    let view = json!({"op":"view"});
    let inbox = json!({"op":"inbox","after":0});
    let first = t.ok("ada", claim());
    assert_eq!(
        first,
        json!({"id":"claim","member":"ada","board":t.board,"revision":2})
    );
    t.deny("bob", claim());
    let msg = json!({"type":"message","to":"lee","text":"private"});
    t.deny("ada", command("claim", 2, msg.clone()));
    t.ok("bob", command("claim", 2, msg));
    assert_eq!(t.ok("ada", inbox.clone())["entries"], json!([]));
    let other = t.ok("bob", view.clone());
    assert_eq!(
        other["tasks"]["patch"],
        json!({"status":"claimed","mine":false,"requires":[]})
    );
    assert!(!other.to_string().contains("private"));
    assert_eq!(t.ok("ada", view.clone())["tasks"]["patch"]["epoch"], 1);
    let release = json!({"type":"release","task":"patch","epoch":1});
    t.deny("bob", command("release", 3, release.clone()));
    t.lead(3, release.clone());
    t.ok(
        "bob",
        command("reclaim", 4, json!({"type":"claim","task":"patch"})),
    );
    t.deny("ada", command("late", 5, release.clone()));
    t.deny("bob", command("late", 5, release));
    assert_eq!(first, t.ok("ada", claim()));
    let current = t.ok("bob", view);
    assert_eq!(current["tasks"]["patch"]["epoch"], 2);
    assert_eq!(current["remaining"], 2);
    assert_eq!(current["revision"], 5);
    t.ok(
        "ada",
        command("hello", 5, json!({"type":"message","to":"bob","text":"hi"})),
    );
    let b = t.ok("bob", inbox);
    assert_eq!(
        b["entries"],
        json!([{"revision":6,"from":"ada",
        "action":{"type":"message","to":"bob","text":"hi"}}])
    );
    t.deny("bob", json!({"op":"inbox","after":7}));
    t.ok(
        "bob",
        command(
            "release",
            6,
            json!({"type":"release","task":"patch","epoch":2}),
        ),
    );
}

#[test]
fn binding_and_envelope_fail_closed_before_writing() {
    let t = Team::new();
    let file = t.path("ada");
    let req = t.request("ada", claim());
    let deny = |bytes: &[u8]| assert!(!invoke(&file, bytes).status.success());
    deny(&vec![b' '; 20 * 1024 + 1]);
    deny(t.request("bob", claim()).to_string().as_bytes());
    for key in ["actor", "protocol", "board"] {
        let mut bad = req.clone();
        bad[key] = json!("unexpected");
        deny(bad.to_string().as_bytes());
    }
    deny(
        req.to_string()
            .replace("\"member\":", "\"member\":\"ada\",\"member\":")
            .as_bytes(),
    );
    t.deny("ada", json!({"op":"view","actor":"lee"}));
    t.deny("ada", json!({"op":"inbox","after":0,"member":"bob"}));
    t.deny(
        "ada",
        command(
            "claim",
            1,
            json!({"type":"claim","task":"patch","actor":"lee"}),
        ),
    );
    let root = t.home.path().join("ada");
    t.bind("lee", &root);
    t.deny("lee", claim());
    t.deny("lee", json!({"op":"view"}));
    t.bind("ada", &t.dir);
    t.deny("ada", claim());
    let alias = t.home.path().join("alias");
    symlink(&root, &alias).unwrap();
    t.bind("ada", &alias);
    t.deny("ada", claim());
    t.bind("ada", &root);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    t.deny("ada", claim());
    let original = file.with_extension("backup");
    fs::rename(&file, &original).unwrap();
    fs::set_permissions(&original, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&original, &file).unwrap();
    t.deny("ada", claim());
    fs::remove_file(&file).unwrap();
    fs::hard_link(&original, &file).unwrap();
    t.deny("ada", claim());
    fs::remove_file(original).unwrap();
    assert_eq!(team::show(&t.dir).unwrap().revision, 1);
    t.ok("ada", claim());
    fs::rename(&t.dir, t.home.path().join("old")).unwrap();
    assert_ne!(create(&t.dir), t.board);
    t.deny("ada", claim());
    t.deny("ada", json!({"op":"view"}));
    assert_eq!(team::show(&t.dir).unwrap().revision, 1);
}

#[test]
fn inbox_cursor_advances_only_through_delivered_pages() {
    let t = Team::new();
    for i in 1..=65 {
        t.lead(
            i,
            json!({"type":"message","to":"ada","text":format!("message {i}")}),
        );
    }
    let page = |after: u64| t.ok("ada", json!({"op":"inbox","after":after}));
    let first = page(0);
    assert_eq!(first["through"], 65);
    assert_eq!(first["more"], true);
    assert_eq!(first["entries"].as_array().unwrap().len(), 64);
    let last = page(65);
    assert_eq!(last["entries"][0]["revision"], 66);
    assert_eq!(last["more"], false);
    assert_eq!(page(66)["entries"], json!([]));
}

fn propose(t: &Team, session: &Path) -> fix::Review {
    let root = t.home.path().join("repo");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("answer"), "wrong\n").unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .env_clear()
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    git(&["init", "-q", "--template="]);
    git(&["add", "answer"]);
    git(&[
        "-c",
        "user.name=fixture",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "base",
    ]);
    fix::propose(
        &root,
        session,
        "diff --git a/answer b/answer\n--- a/answer\n+++ b/answer\n@@ -1 +1 @@\n-wrong\n+right\n"
            .into(),
        ["/usr/bin/grep", "-qx", "right", "answer"]
            .map(String::from)
            .into(),
    )
    .unwrap()
}

#[test]
fn plans_are_scoped_to_one_root_and_completion_requires_operator_verification() {
    let t = Team::new();
    let session = t.home.path().join("ada/f1");
    let proposal = propose(&t, &session);
    t.ok("ada", claim());
    let plan = |label: &str| {
        json!({"type":"plan","task":"patch","epoch":1,
        "fix":label,"text":"private plan","digest":proposal.digest})
    };
    symlink(&session, t.home.path().join("ada/alias")).unwrap();
    for label in [
        "alias",
        "../ada/f1",
        "./f1",
        "f1/sub",
        session.to_str().unwrap(),
    ] {
        t.deny("ada", command("plan", 2, plan(label)));
    }
    let mut forged = plan("f1");
    forged["fix_dir"] = json!(session);
    t.deny("ada", command("plan", 2, forged));
    let mut stale = plan("f1");
    stale["digest"] = json!("0".repeat(64));
    t.deny("ada", command("plan", 2, stale));
    let submit = command("plan", 2, plan("f1"));
    t.deny("bob", submit.clone());
    let ack = t.ok("ada", submit.clone());
    assert_eq!(t.ok("ada", submit.clone()), ack);
    let approve = |plan: u64| json!({"type":"approve","task":"patch","epoch":1,"plan":plan});
    t.deny("ada", command("decide", 3, approve(3)));
    let view = json!({"op":"view"});
    let inbox = json!({"op":"inbox","after":0});
    assert_eq!(t.ok("ada", view.clone())["tasks"]["patch"]["plan"], 3);
    for public in [ack, t.ok("bob", view.clone()), t.ok("bob", inbox.clone())] {
        assert!(public["tasks"]["patch"].get("plan").is_none());
        for secret in [&proposal.session, &proposal.digest, "private plan"] {
            assert!(!public.to_string().contains(secret));
        }
    }
    t.lead(
        3,
        json!({"type":"reject","task":"patch","epoch":1,"plan":3,"reason":"explain"}),
    );
    assert_eq!(
        t.ok("ada", inbox.clone())["entries"][0]["action"]["reason"],
        "explain"
    );
    t.ok("ada", command("second", 4, plan("f1")));
    t.lead(5, approve(5));
    assert_eq!(t.ok("bob", inbox.clone())["entries"], json!([]));
    assert_eq!(
        t.ok("ada", inbox.clone())["entries"][1]["action"],
        approve(5)
    );
    let complete = |digest: &str| {
        command(
            "done",
            6,
            json!({"type":"complete",
        "task":"patch","epoch":1,"fix":"f1","digest":digest}),
        )
    };
    t.deny("ada", complete(&proposal.digest));
    // A narrower binding cannot reveal past decisions or recover an old plan.
    let fresh = t.home.path().join("fresh");
    fs::create_dir(&fresh).unwrap();
    fs::set_permissions(&fresh, fs::Permissions::from_mode(0o700)).unwrap();
    t.bind("ada", &fresh);
    t.deny("ada", submit);
    assert_eq!(t.ok("ada", inbox)["entries"], json!([]));
    assert!(
        t.ok("ada", view.clone())["tasks"]["patch"]
            .get("plan")
            .is_none()
    );
    let verified = fix::decide(&session, &proposal.digest, Decision::Verify);
    if verified.is_err() && std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none() {
        let review = fix::Review::show(&session).unwrap();
        assert!(
            matches!(review.steps().last(),Some(fix::Step::Failed {reason}) if reason=="sandbox unavailable")
        );
        return;
    }
    let accepted = fix::decide(&session, &verified.unwrap().digest, Decision::Accept).unwrap();
    let done = complete(&accepted.digest);
    t.deny("ada", done.clone());
    t.deny("bob", done.clone());
    t.bind("ada", session.parent().unwrap());
    let ack = t.ok("ada", done.clone());
    fs::rename(&session, session.with_file_name("archive")).unwrap();
    assert_eq!(t.ok("ada", done), ack);
    let board = t.ok("bob", view);
    assert_eq!(board["revision"], 7);
    assert_eq!(board["tasks"]["next"]["status"], "ready");
    assert_eq!(
        team::show(&t.dir).unwrap().tasks["patch"]
            .completion
            .as_ref()
            .unwrap()
            .digest,
        accepted.digest
    );
}

#[test]
fn compatibility_is_checked_before_committing_a_claim() {
    let t = Team::new();
    for field in ["protocol", "runtime", "os", "arch"] {
        let mut request = t.request("ada", claim());
        request[field] = json!("unsupported");
        let reply = invoke(&t.path("ada"), request.to_string().as_bytes());
        assert!(!reply.status.success(), "accepted the wrong {field}");
        assert_eq!(team::show(&t.dir).unwrap().revision, 1);
    }
    assert_eq!(t.ok("ada", claim())["revision"], 2);
}
