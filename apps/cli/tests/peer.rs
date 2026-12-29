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

#[cfg(feature = "inspect")]
#[path = "mcp/client.rs"]
mod client;

struct Team {
    home: TempDir,
    dir: PathBuf,
    board: String,
}

fn create(dir: &Path, review: bool) -> String {
    let mut graph = json!({"id":"init","lead":"lee","peers":["ada","bob"],"attempts":4,
        "tasks":[{"id":"patch","requires":[]},{"id":"next","requires":["patch"]}]});
    if review {
        graph["tasks"][0]["reviewer"] = json!("bob");
        graph["peers"] = json!(["ada", "bob", "eve"]);
    }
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
        Self::setup(false)
    }

    fn setup(review: bool) -> Self {
        let home = tempfile::tempdir().unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let dir = home.path().join("team");
        let board = create(&dir, review);
        let team = Self { home, dir, board };
        for member in team::show(&team.dir).unwrap().peers {
            let root = team.home.path().join(&member);
            fs::create_dir(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            team.bind(&member, &root);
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
    assert_ne!(create(&t.dir, false), t.board);
    t.deny("ada", claim());
    t.deny("ada", json!({"op":"view"}));
    assert_eq!(team::show(&t.dir).unwrap().revision, 1);
}

#[test]
fn a_recipient_can_record_processing_and_one_reply_across_restarts() {
    let t = Team::setup(true);
    let message = json!({"type":"message","to":"bob","text":"status?"});
    t.ok("ada", command("ask", 1, message));
    let inbox = json!({"op":"inbox","after":0});
    let seen = json!({"type":"processed","message":2});
    let reply = json!({"type":"reply","message":2,"text":"approved"});
    t.deny("ada", command("self", 2, seen.clone()));
    t.deny("eve", command("snoop", 2, seen.clone()));
    t.deny("bob", command("early", 2, reply.clone()));
    assert_eq!(t.ok("ada", inbox.clone())["entries"], json!([]));
    let process = command("read", 2, seen.clone());
    let first = t.ok("bob", process.clone());
    t.deny("bob", command("again", 3, seen.clone()));
    t.deny("eve", command("pretend", 3, reply.clone()));
    let answer = command("answer", 3, reply.clone());
    let second = t.ok("bob", answer.clone());
    t.deny("bob", command("duplicate", 4, reply.clone()));
    t.deny(
        "ada",
        command("cycle", 4, json!({"type":"processed","message":4})),
    );
    assert_eq!(t.ok("bob", process), first);
    assert_eq!(t.ok("bob", answer), second);
    assert_eq!(t.ok("eve", inbox.clone())["entries"], json!([]));
    assert_eq!(
        t.ok("ada", inbox)["entries"],
        json!([
            {"revision":3,"from":"bob","action":seen},
            {"revision":4,"from":"bob","action":reply}
        ])
    );
    let board = team::show(&t.dir).unwrap();
    assert_eq!(board.revision, 4);
    assert!(board.tasks["patch"].plan.is_none());
    assert_eq!(board.inbox("ada", &t.board, 3).unwrap().entries.len(), 1);
    assert!(board.inbox("lee", &t.board, 0).unwrap().entries.is_empty());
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
    let owner_context = || {
        team::peer::Observer::open(&t.path("ada"))
            .unwrap()
            .context(None)
            .unwrap()
    };
    assert_eq!(owner_context()["assignments"]["patch"]["plan"], 5);
    // A narrower binding cannot reveal past decisions or recover an old plan.
    let fresh = t.home.path().join("fresh");
    fs::create_dir(&fresh).unwrap();
    fs::set_permissions(&fresh, fs::Permissions::from_mode(0o700)).unwrap();
    t.bind("ada", &fresh);
    assert!(
        owner_context()["assignments"]["patch"]
            .get("plan")
            .is_none()
    );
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

#[test]
fn only_the_assigned_peer_can_review_a_tested_fix_and_unblock_the_join() {
    let t = Team::setup(true);
    let owner = t.home.path().join("ada");
    let session = owner.join("f1");
    let alternate = owner.join("bad");
    let proposal = propose(&t, &session);
    let bad = fix::fork(
        &session,
        &proposal.digest,
        &alternate,
        proposal.proposal().patch.replace("+right", "+wrong-again"),
    )
    .unwrap();
    let plan = |label: &str, digest: &str| {
        json!({"type":"plan","task":"patch","epoch":1,
        "text":"private plan","fix":label,"digest":digest})
    };
    let approve = |plan| json!({"type":"approve","task":"patch","epoch":1,"plan":plan});
    let request = |plan, digest: &str| json!({"type":"request_review","task":"patch","epoch":1,"plan":plan,"digest":digest});
    let inbox = json!({"op":"inbox","after":0});
    let view = json!({"op":"view"});

    t.deny("bob", claim());
    t.ok("ada", claim());
    t.ok("ada", command("first", 2, plan("bad", &bad.digest)));
    t.lead(3, approve(3));
    fix::decide(&alternate, &bad.digest, Decision::Verify).unwrap_err();
    let failed = fix::Review::show(&alternate).unwrap();
    if std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none()
        && matches!(failed.steps().last(),Some(fix::Step::Failed {reason}) if reason=="sandbox unavailable")
    {
        return;
    }
    assert!(
        failed
            .steps()
            .iter()
            .any(|step| matches!(step,fix::Step::Candidate {report} if !report.success))
    );
    t.deny("ada", command("ask", 4, request(3, &failed.digest)));
    assert_eq!(t.ok("bob", inbox.clone())["entries"], json!([]));
    let reject = command(
        "revise",
        4,
        json!({"type":"reject","task":"patch","epoch":1,"plan":3,"reason":"fix failing test"}),
    );
    t.deny("eve", reject.clone());
    t.ok("bob", reject);
    assert_eq!(t.ok("ada", inbox.clone())["entries"][1]["from"], "bob");

    t.ok("ada", command("second", 5, plan("f1", &proposal.digest)));
    t.lead(6, approve(6));
    let tested = fix::decide(&session, &proposal.digest, Decision::Verify).unwrap();
    t.deny("ada", command("ask", 7, request(6, &tested.digest)));
    let accepted = fix::decide(&session, &tested.digest, Decision::Accept).unwrap();
    let ask = command("ask", 7, request(6, &accepted.digest));
    let done =
        json!({"type":"complete","task":"patch","epoch":1,"fix":"f1","digest":accepted.digest});
    let review =
        json!({"type":"review","task":"patch","epoch":1,"plan":6,"digest":accepted.digest});
    t.deny("bob", command("review", 7, review.clone()));
    t.deny("ada", command("done", 7, done.clone()));
    t.bind("ada", &t.home.path().join("eve"));
    t.deny("ada", ask.clone());
    t.bind("ada", &owner);
    let requested = t.ok("ada", ask.clone());
    t.deny("ada", command("done", 8, done.clone()));

    #[cfg(feature = "inspect")]
    let until = client::deadline();
    #[cfg(feature = "inspect")]
    let workflow = |member: &str, revision: u64, deadline: u64| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_kaji"));
        cmd.env_clear()
            .args(["mcp", "team"])
            .arg(t.path(member))
            .args([
                "--workflow",
                &revision.to_string(),
                "--until",
                &deadline.to_string(),
            ]);
        cmd
    };
    #[cfg(feature = "inspect")]
    let denied = |member, revision, deadline| {
        let out = workflow(member, revision, deadline).output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    };
    #[cfg(feature = "inspect")]
    let status = |state: &str, review: &str| {
        let mut c = client::Client::start(&mut workflow("ada", 8, until));
        c.ready();
        let listing = c.request("tools/list", json!({}));
        let tools = listing["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], "workflow_get");
        assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
        let data = client::call(&mut c, "workflow_get", json!({}));
        let id = data["id"].as_str().unwrap();
        assert!(id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(
            data,
            json!({"id":id,"state":state,"baseline":"failed",
            "candidate":"passed","review":review})
        );
        let reply = c.request("tools/call", json!({"name":"workflow_get"}));
        assert_eq!(reply["result"]["structuredContent"], data);
        assert_eq!(reply["result"]["isError"], false);
        for secret in [
            t.home.path().to_str().unwrap(),
            t.board.as_str(),
            proposal.session.as_str(),
            proposal.digest.as_str(),
            accepted.digest.as_str(),
            "private plan",
        ] {
            assert!(!listing.to_string().contains(secret));
            assert!(!reply.to_string().contains(secret));
        }
        for (name, args) in [
            ("workflow_get", json!({"id":"guess"})),
            ("assignment_get", json!({})),
        ] {
            let refused = c.request("tools/call", json!({"name":name,"arguments":args}));
            assert_eq!(refused["error"]["code"], -32602);
        }
        c.close();
        id.to_owned()
    };
    #[cfg(feature = "inspect")]
    let workflow_id = {
        assert_eq!(requested["revision"], 8);
        for (member, revision, deadline) in [
            ("bob", 8, until),
            ("eve", 8, until),
            ("ada", 0, until),
            ("ada", 2, until),
            ("ada", 6, until),
            ("ada", 7, until),
            ("ada", 9, until),
            ("ada", 8, 0),
        ] {
            denied(member, revision, deadline);
        }
        t.bind("bob", &owner);
        denied("bob", 8, until);
        t.bind("bob", &t.home.path().join("bob"));
        t.bind("ada", &t.home.path().join("eve"));
        denied("ada", 8, until);
        t.bind("ada", &owner);

        let mut c = client::Client::start(&mut workflow("ada", 8, until));
        c.ready();
        let first = client::call(&mut c, "workflow_get", json!({}));
        assert_eq!(first["state"], "awaiting_review");
        let binding = t.path("ada");
        let original = binding.with_extension("saved");
        fs::rename(&binding, &original).unwrap();
        fs::copy(t.path("bob"), &binding).unwrap();
        for restore in [false, true] {
            if restore {
                fs::remove_file(&binding).unwrap();
                fs::rename(&original, &binding).unwrap();
            }
            let revoked = client::call(&mut c, "workflow_get", json!({}));
            assert_eq!(revoked["error"], "scope_revoked");
            for field in ["id", "state", "baseline", "candidate", "review"] {
                assert!(revoked.get(field).is_none());
            }
        }
        assert_eq!(
            c.request("tools/list", json!({}))["result"]["tools"],
            json!([])
        );
        c.close();
        let id = status("awaiting_review", "pending");
        assert_eq!(status("awaiting_review", "pending"), id);
        id
    };

    let incoming = t.ok("bob", inbox.clone());
    let reviewer = team::peer::Observer::open(&t.path("bob")).unwrap();
    assert_eq!(
        reviewer.context(None).unwrap()["assignments"]["patch"]["plan"],
        6
    );
    assert_eq!(
        incoming["entries"],
        json!([{"revision":8,"from":"ada","action":ask["action"]}])
    );
    let assigned = t.ok("bob", view.clone());
    assert_eq!(
        assigned["tasks"]["patch"],
        json!({"mine":false,"review_required":true,"reviewer":true,"requires":[],
        "status":"awaiting_review","plan":6,"epoch":1,"digest":accepted.digest})
    );
    for secret in [&proposal.session, &proposal.digest, "private plan"] {
        assert!(!assigned.to_string().contains(secret));
        assert!(!incoming.to_string().contains(secret));
    }
    assert_eq!(t.ok("eve", inbox.clone())["entries"], json!([]));
    assert!(
        !t.ok("eve", view.clone())
            .to_string()
            .contains(&accepted.digest)
    );
    let decision = command("review", 8, review);
    for actor in ["ada", "eve"] {
        t.deny(actor, decision.clone());
    }
    for (key, value) in [
        ("actor", json!("bob")),
        ("fix", json!("f1")),
        ("fix_dir", json!(session)),
        ("digest", json!(proposal.digest)),
        ("plan", json!(3)),
    ] {
        let mut wrong = decision.clone();
        wrong["action"][key] = value;
        t.deny("bob", wrong);
    }

    // Peer review reads recorded evidence. Completion must open the journal again.
    let archive = owner.join("archive");
    fs::rename(&session, &archive).unwrap();
    #[cfg(feature = "inspect")]
    denied("ada", 8, until);
    assert_eq!(requested, t.ok("ada", ask));
    let reviewed = t.ok("bob", decision.clone());
    assert_eq!(
        t.ok("ada", inbox.clone())["entries"][3]["action"],
        decision["action"]
    );
    assert_eq!(t.ok("bob", inbox)["entries"], json!([]));
    let finish = command("done", 9, done);
    t.deny("ada", finish.clone());
    // Another accepted fix at the approved label still cannot replace it.
    let patch = accepted.proposal().patch.replace("+1 @@", "+1,2 @@") + "+extra\n";
    let other = fix::fork(&archive, &accepted.digest, &session, patch).unwrap();
    let passing = fix::decide(&session, &other.digest, Decision::Verify).unwrap();
    let replacement = fix::decide(&session, &passing.digest, Decision::Accept).unwrap();
    #[cfg(feature = "inspect")]
    denied("ada", 8, until);
    let mut swapped = finish.clone();
    swapped["action"]["digest"] = json!(replacement.digest);
    t.deny("ada", swapped);
    t.deny("ada", finish.clone());
    fs::rename(&session, owner.join("unrelated")).unwrap();
    assert_eq!(
        t.ok("bob", view.clone())["tasks"]["next"]["status"],
        "blocked"
    );
    fs::rename(&archive, &session).unwrap();
    #[cfg(feature = "inspect")]
    assert_eq!(status("reviewed", "recorded"), workflow_id);
    let ack = t.ok("ada", finish.clone());
    #[cfg(feature = "inspect")]
    assert_eq!(status("completed", "recorded"), workflow_id);
    fs::rename(&session, &archive).unwrap();
    #[cfg(feature = "inspect")]
    denied("ada", 8, until);
    assert_eq!(reviewed, t.ok("bob", decision));
    assert_eq!(ack, t.ok("ada", finish));
    assert_eq!(t.ok("bob", view)["tasks"]["next"]["status"], "ready");
    let board = team::show(&t.dir).unwrap();
    let completed = board.inbox("lee", &t.board, 6).unwrap();
    assert_eq!(completed.entries.len(), 1);
    assert_eq!(
        completed.entries[0].completion.as_ref().unwrap().digest,
        accepted.digest
    );
}

#[test]
fn only_the_current_assignment_reaches_a_peer_and_claims_still_require_readiness() {
    let t = Team::setup(true);
    let inbox = json!({"op":"inbox","after":0});
    let view = json!({"op":"view"});
    let offer = |task: &str, peer: &str| json!({"type":"assign","task":task,"peer":peer});
    let take = |task: &str, rev| command("take", rev, json!({"type":"claim","task":task}));
    t.deny("ada", command("assign", 1, offer("patch", "ada")));
    t.lead(1, offer("next", "eve"));
    let future = t.ok("eve", view.clone());
    assert_eq!(future["tasks"]["next"]["assigned_to_me"], true);
    assert_eq!(future["tasks"]["next"]["status"], "blocked");
    assert_eq!(future["tasks"]["next"]["mine"], false);
    assert_eq!(future["remaining"], 4);
    t.deny("eve", take("next", 2));

    t.lead(2, offer("patch", "eve"));
    let first = t.ok("eve", inbox.clone());
    assert_eq!(first["entries"].as_array().unwrap().len(), 2);
    t.lead(3, offer("patch", "ada"));
    assert_eq!(
        t.ok("eve", inbox.clone())["entries"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let current = t.ok("ada", inbox.clone());
    assert_eq!(
        current["entries"],
        json!([{"from":"lee","revision":4,"action":offer("patch","ada")}])
    );
    assert_eq!(t.ok("bob", inbox.clone())["entries"], json!([]));
    let other = t.ok("bob", view.clone());
    assert_eq!(other["tasks"]["patch"]["assigned_to_me"], false);
    assert!(!other.to_string().contains("ada"));
    t.deny("eve", take("patch", 3));
    t.deny("eve", take("patch", 4));
    t.deny("bob", take("patch", 4));
    let claim = t.ok("ada", take("patch", 4));
    assert_eq!(claim, t.ok("ada", take("patch", 4)));
    assert_eq!(t.ok("ada", inbox)["entries"], json!([]));
    let claimed = t.ok("ada", view);
    assert_eq!(claimed["remaining"], 3);
    assert_eq!(claimed["tasks"]["patch"]["mine"], true);
    assert!(claimed["tasks"]["patch"].get("assigned_to_me").is_none());
}

#[test]
fn withdrawn_messages_and_revoked_bindings_stay_unavailable_after_reopen() {
    let t = Team::new();
    t.ok("ada", claim());
    let msg = command(
        "note",
        2,
        json!({"type":"message","to":"bob","text":"private"}),
    );
    t.ok("ada", msg.clone());
    let withdraw = command("undo", 3, json!({"type":"withdraw_message","message":3}));
    t.deny("bob", withdraw.clone());
    t.ok("ada", withdraw.clone());
    t.ok("ada", withdraw);
    t.ok("ada", msg.clone());
    assert_eq!(
        t.ok("bob", json!({"op":"inbox","after":0}))["entries"],
        json!([])
    );
    t.deny(
        "bob",
        command("process", 4, json!({"type":"processed","message":3})),
    );
    t.lead(4, json!({"type":"assign","task":"next","peer":"ada"}));
    t.lead(5, json!({"type":"revoke","peer":"ada"}));
    t.deny("ada", msg);
    t.deny("ada", json!({"op":"view"}));
    let current = t.ok("bob", json!({"op":"view"}));
    assert_eq!(current["remaining"], 3);
    assert_eq!(current["tasks"]["patch"]["status"], "ready");
    assert!(current["tasks"]["next"].get("assigned_to_me").is_none());
    t.ok(
        "bob",
        command("take", 6, json!({"type":"claim","task":"patch"})),
    );
    assert_eq!(
        t.ok("bob", json!({"op":"view"}))["tasks"]["patch"]["epoch"],
        2
    );
}
