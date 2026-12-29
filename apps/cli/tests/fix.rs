#![cfg(all(feature = "fix", target_os = "linux"))]

use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
use tempfile::TempDir;

const PATCH: &str = "diff --git a/answer b/answer
--- a/answer
+++ b/answer
@@ -1 +1 @@
-wrong
+right
";

struct Fixture {
    _home: TempDir,
    root: PathBuf,
    state: String,
    patch: String,
}

impl Fixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("repo");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("answer"), "wrong\n").unwrap();
        fs::write(root.join("other"), "base\n").unwrap();
        fs::write(root.join("test.py"),"from pathlib import Path\nassert not Path('private').exists()\nassert not Path('.git/config').exists()\nassert Path('answer').read_text().strip() == 'right'\n").unwrap();
        let patch = home.path().join("change.patch");
        fs::write(&patch, PATCH).unwrap();
        let state = home.path().join("state");
        let f = Self {
            _home: home,
            root,
            state: state.to_str().unwrap().into(),
            patch: patch.to_str().unwrap().into(),
        };
        f.git(&["init", "-q"]);
        f.git(&["add", "."]);
        f.git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "base",
        ]);
        fs::write(f.root.join("other"), "staged\n").unwrap();
        f.git(&["add", "other"]);
        fs::write(f.root.join("other"), "unstaged\n").unwrap();
        fs::write(f.root.join("private"), "excluded\n").unwrap();
        f
    }
    fn git(&self, args: &[&str]) -> Vec<u8> {
        let out = Command::new("git")
            .env_clear()
            .current_dir(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    }
    fn call(&self, op: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .current_dir(&self.root)
            .args(["fix", op, &self.state])
            .args(args)
            .output()
            .unwrap()
    }
    fn ok(&self, op: &str, args: &[&str]) -> Value {
        let out = self.call(op, args);
        assert!(out.status.success(), "{op}: {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn propose(&self) -> Value {
        self.ok(
            "propose",
            &[&self.patch, "--", "/usr/bin/python3", "-B", "test.py"],
        )
    }
    fn original(&self) {
        assert_eq!(self.git(&["show", ":other"]), b"staged\n");
        assert_eq!(fs::read(self.root.join("other")).unwrap(), b"unstaged\n");
        assert_eq!(fs::read(self.root.join("answer")).unwrap(), b"wrong\n");
        assert_eq!(fs::read(self.root.join("private")).unwrap(), b"excluded\n");
    }
}

#[test]
fn alternatives_pin_the_parent_revision_without_sharing_authority_or_test_output() {
    let f = Fixture::new();
    let base = f.propose();
    let token = base["digest"].as_str().unwrap();
    let other = f.root.with_file_name("alternative");
    let child = other.to_str().unwrap();
    let patch = PATCH.replace("+right", "+other");
    fs::write(&f.patch, &patch).unwrap();
    assert!(!f.call("fork", &["stale", child, &f.patch]).status.success());
    assert!(!other.exists());
    let branch = f.ok("fork", &[token, child, &f.patch]);
    assert_ne!(branch["session"], base["session"]);
    assert_eq!(branch["steps"][0]["proposal"]["parent"]["digest"], token);
    assert_eq!(branch["steps"][0]["proposal"]["patch"], patch);
    assert_eq!(base, f.ok("show", &[]));
    let compare = f.ok("compare", &[child]);
    assert_eq!(compare[0]["session"], base["session"]);
    assert_eq!(compare[1]["session"], branch["session"]);
    assert_ne!(compare[0]["patch_digest"], compare[1]["patch_digest"]);
    assert!(!compare.to_string().contains("wrong"));
    f.ok("discard", &[token]);
    assert!(other.join("tree").is_dir());
    let child_fixture = Fixture {
        state: child.into(),
        ..f
    };
    assert!(!child_fixture.call("verify", &[token]).status.success());
    assert!(!child_fixture.call("patch", &[]).status.success());
    assert_eq!(child_fixture.ok("show", &[]), branch);
    child_fixture.original();
}

#[test]
fn review_requires_current_approval_and_preserves_the_callers_workspace() {
    let f = Fixture::new();
    let before = f.git(&["status", "--porcelain=v2", "-z"]);
    let plan = f.propose();
    assert_eq!(plan["steps"][0]["proposal"]["patch"], PATCH);
    assert_eq!(plan, f.ok("show", &[]));
    assert!(!f.call("patch", &[]).status.success());
    assert!(!f.call("verify", &["stale"]).status.success());
    assert_eq!(plan, f.ok("show", &[]));
    let digest = plan["digest"].as_str().unwrap();
    assert!(!f.call("accept", &[digest]).status.success());
    let discarded = f.ok("discard", &[digest]);
    assert_eq!(discarded["steps"][3]["step"], "cleaned");
    assert!(!PathBuf::from(&f.state).join("tree").exists());
    assert!(!f.call("verify", &[digest]).status.success());
    assert_eq!(before, f.git(&["status", "--porcelain=v2", "-z"]));
    f.original();
}

#[test]
fn dirty_source_or_tampered_candidate_invalidates_approval() {
    for source in [true, false] {
        let f = Fixture::new();
        let plan = f.propose();
        let target = if source {
            f.root.join("other")
        } else {
            PathBuf::from(&f.state).join("tree/answer")
        };
        fs::write(&target, "modified after preview\n").unwrap();
        assert!(
            !f.call("verify", &[plan["digest"].as_str().unwrap()])
                .status
                .success()
        );
        assert_eq!(plan, f.ok("show", &[]));
        assert_eq!(fs::read(target).unwrap(), b"modified after preview\n");
    }
}

#[test]
fn verified_fix_exports_only_the_reviewed_patch() {
    let f = Fixture::new();
    let plan = f.propose();
    let token = plan["digest"].as_str().unwrap();
    let out = f.call("verify", &[token]);
    let review = f.ok("show", &[]);
    let steps = review["steps"].as_array().unwrap();
    if !out.status.success() {
        assert_eq!(steps.last().unwrap()["step"], "failed", "{review}");
        assert_eq!(
            steps.last().unwrap()["reason"],
            "sandbox unavailable",
            "{review}"
        );
        assert!(
            !f.call("accept", &[review["digest"].as_str().unwrap()])
                .status
                .success()
        );
        assert!(!f.call("patch", &[]).status.success());
        assert!(
            std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none(),
            "sandbox required: {review}"
        );
        f.original();
        return;
    }
    assert_eq!(steps[3]["report"]["code"], 1);
    assert_eq!(steps[6]["report"]["code"], 0);
    assert!(!f.call("verify", &[token]).status.success());
    assert_eq!(review, f.ok("show", &[]));
    assert!(!f.call("patch", &[]).status.success());
    let accepted = f.ok("accept", &[review["digest"].as_str().unwrap()]);
    assert_eq!(accepted["steps"][7]["step"], "accepted");
    assert_eq!(f.call("patch", &[]).stdout, PATCH.as_bytes());
    f.original();
}

#[test]
fn accepted_fix_creates_an_independent_staged_checkout_for_review() {
    use std::os::unix::fs::PermissionsExt;

    let f = Fixture::new();
    let head = f.git(&["rev-parse", "HEAD"]);
    let base_tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let symbolic = f.git(&["symbolic-ref", "HEAD"]);
    let refs = f.git(&["for-each-ref", "--format=%(refname) %(objectname)"]);
    let dirty = f.git(&["status", "--porcelain=v2", "-z"]);
    let index_path = f.root.join(".git/index");
    let index = fs::read(&index_path).unwrap();
    let original = || {
        assert_eq!(fs::read(&index_path).unwrap(), index);
        assert_eq!(f.git(&["rev-parse", "HEAD"]), head);
        assert_eq!(f.git(&["symbolic-ref", "HEAD"]), symbolic);
        assert_eq!(
            f.git(&["for-each-ref", "--format=%(refname) %(objectname)"]),
            refs
        );
        assert_eq!(f.git(&["status", "--porcelain=v2", "-z"]), dirty);
        f.original();
    };
    let parent = tempfile::tempdir().unwrap();
    fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let destination = parent.path().join("review");
    let path = destination.to_str().unwrap();
    let plan = f.propose();
    let proposed = plan["digest"].as_str().unwrap();
    let tree = plan["steps"][1]["tree"].as_str().unwrap();
    let before = f.call("checkout", &[proposed, path]);
    assert!(!before.status.success() && before.stdout.is_empty());
    assert!(!destination.exists());

    let verified = f.call("verify", &[proposed]);
    let review = f.ok("show", &[]);
    if !verified.status.success() {
        let last = review["steps"].as_array().unwrap().last().unwrap();
        assert_eq!(last["step"], "failed", "{review}");
        assert_eq!(last["reason"], "sandbox unavailable", "{review}");
        assert!(
            std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none(),
            "sandbox required: {review}"
        );
        original();
        return;
    }
    let verified_digest = review["digest"].as_str().unwrap();
    let before = f.call("checkout", &[verified_digest, path]);
    assert!(!before.status.success() && before.stdout.is_empty());
    assert!(!destination.exists());
    let accepted = f.ok("accept", &[verified_digest]);
    let digest = accepted["digest"].as_str().unwrap();
    assert_ne!(digest, proposed);
    let stale = f.call("checkout", &[proposed, path]);
    assert!(!stale.status.success() && stale.stdout.is_empty());
    assert!(!destination.exists());

    let branch = format!("kaji-review-{digest}");
    let forbidden = parent.path().join(".git");
    assert!(
        !f.call("checkout", &[digest, forbidden.to_str().unwrap()])
            .status
            .success()
    );
    assert!(!forbidden.exists());
    let bare = parent.path().join("archive");
    f.git(&["init", "--bare", "-q", bare.to_str().unwrap()]);
    fs::set_permissions(&bare, fs::Permissions::from_mode(0o700)).unwrap();
    let nested = bare.join("review");
    let inside = f.call("checkout", &[digest, nested.to_str().unwrap()]);
    assert!(!inside.status.success() && inside.stdout.is_empty());
    assert!(!nested.exists());
    let receipt = std::thread::scope(|scope| {
        let create = || f.call("checkout", &[digest, path]);
        let other = scope.spawn(create);
        let attempts = [create(), other.join().unwrap()];
        let (wins, losses): (Vec<_>, Vec<_>) =
            attempts.into_iter().partition(|out| out.status.success());
        assert_eq!(wins.len(), 1, "{losses:?}");
        assert!(losses[0].stdout.is_empty());
        serde_json::from_slice::<Value>(&wins[0].stdout).unwrap()
    });
    assert_eq!(
        receipt,
        serde_json::json!({"digest":digest, "branch":&branch,
            "base":std::str::from_utf8(&head).unwrap().trim(), "tree":tree})
    );
    assert_eq!(f.ok("verify-checkout", &[digest, path]), receipt);
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .current_dir(&destination)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        output.stdout
    };
    assert!(
        fs::symlink_metadata(destination.join(".git"))
            .unwrap()
            .is_dir()
    );
    assert!(!destination.join(".git/objects/info/alternates").exists());
    assert_eq!(git(&["remote"]), b"");
    assert_eq!(
        git(&["symbolic-ref", "--short", "HEAD"]),
        format!("{branch}\n").as_bytes()
    );
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["rev-parse", "HEAD^{tree}"]), base_tree);
    assert_eq!(git(&["write-tree"]), format!("{tree}\n").as_bytes());
    assert_eq!(git(&["status", "--porcelain=v1"]), b"M  answer\n");
    assert_eq!(git(&["show", "HEAD:answer"]), b"wrong\n");
    assert_eq!(git(&["show", ":answer"]), b"right\n");
    assert_eq!(git(&["show", ":other"]), b"base\n");
    assert_eq!(fs::read(destination.join("answer")).unwrap(), b"right\n");
    assert_eq!(fs::read(destination.join("other")).unwrap(), b"base\n");
    assert!(!destination.join("private").exists());

    fs::write(destination.join("extra"), "untracked").unwrap();
    assert!(!f.call("verify-checkout", &[digest, path]).status.success());
    fs::remove_file(destination.join("extra")).unwrap();
    let staged = fs::read(destination.join(".git/index")).unwrap();
    git(&["reset", "-q", "HEAD", "--", "answer"]);
    assert!(!f.call("verify-checkout", &[digest, path]).status.success());
    fs::write(destination.join(".git/index"), staged).unwrap();
    assert_eq!(f.ok("verify-checkout", &[digest, path]), receipt);
    fs::write(destination.join("answer"), "operator edit\n").unwrap();
    let checkout_index = fs::read(destination.join(".git/index")).unwrap();
    let changed = f.call("verify-checkout", &[digest, path]);
    assert!(!changed.status.success() && changed.stdout.is_empty());
    let occupied = f.call("checkout", &[digest, path]);
    assert!(!occupied.status.success() && occupied.stdout.is_empty());
    assert_eq!(
        fs::read(destination.join("answer")).unwrap(),
        b"operator edit\n"
    );
    assert_eq!(
        fs::read(destination.join(".git/index")).unwrap(),
        checkout_index
    );
    original();
}

#[test]
fn replace_only_previews_the_committed_file_and_requires_fresh_approval() {
    let f = Fixture::new();
    fs::write(f._home.path().join("before"), "wrong").unwrap();
    fs::write(f._home.path().join("after"), "right").unwrap();
    let plan = f.ok(
        "replace",
        &[
            "answer",
            "../before",
            "../after",
            "--",
            "/usr/bin/touch",
            "would-run",
        ],
    );
    let proposal = &plan["steps"][0]["proposal"];
    let patch = proposal["patch"].as_str().unwrap();
    assert!(patch.starts_with("diff --git a/answer b/answer\n"));
    assert!(patch.ends_with("@@ -1 +1 @@\n-wrong\n+right\n"));
    assert_eq!(proposal["argv"][1], "would-run");
    let tree = PathBuf::from(&f.state).join("tree");
    assert_eq!(fs::read(tree.join("answer")).unwrap(), b"wrong\n");
    assert!(!tree.join("would-run").exists());
    assert!(!f.root.join("would-run").exists());
    assert!(!f.call("patch", &[]).status.success());
    f.original();
    fs::write(f._home.path().join("after"), "changed snippet").unwrap();
    fs::write(f.root.join("answer"), "changed concurrently\n").unwrap();
    assert!(
        !f.call("verify", &[plan["digest"].as_str().unwrap()])
            .status
            .success()
    );
    assert_eq!(plan, f.ok("show", &[]));
    assert_eq!(
        fs::read(f.root.join("answer")).unwrap(),
        b"changed concurrently\n"
    );
}

#[test]
fn replace_rejects_unsafe_paths_commands_and_snippets_before_creating_state() {
    let f = Fixture::new();
    let before = f._home.path().join("before");
    let after = f._home.path().join("after");
    fs::write(&before, "wrong").unwrap();
    fs::write(&after, "right").unwrap();
    std::os::unix::fs::symlink("answer", f.root.join("alias")).unwrap();
    let rejected = |args: &[&str]| {
        let output = f.call("replace", args);
        assert!(
            !output.status.success() && output.stdout.is_empty(),
            "{args:?}"
        );
        assert!(!PathBuf::from(&f.state).exists());
    };
    for target in [
        "../repo/answer",
        "/answer",
        ".git/config",
        "alias",
        "private",
        "other",
        "answer\nx",
    ] {
        rejected(&[target, "../before", "../after", "--", "/usr/bin/true"]);
    }
    rejected(&["answer", "../before", "../after", "--", "relative"]);
    rejected(&["answer", "../before", "../after", "--"]);
    rejected(&["answer", "../before", "../after", "/usr/bin/true"]);
    rejected(&["answer", "alias", "../after", "--", "/usr/bin/true"]);
    for bytes in [&b""[..], b"wrong\0", b"right", b"\xff", &vec![b'x'; 262145]] {
        fs::write(&before, bytes).unwrap();
        rejected(&["answer", "../before", "../after", "--", "/usr/bin/true"]);
    }
    f.original();
}

#[test]
fn discard_preserves_dirty_or_replaced_workspaces_and_interrupted_copies() {
    for scenario in ["edit", "replacement", "copy"] {
        let f = Fixture::new();
        let plan = f.propose();
        let state = PathBuf::from(&f.state);
        let tree = state.join("tree");
        let extra = match scenario {
            "replacement" => {
                fs::rename(&tree, state.join("original")).unwrap();
                fs::create_dir(&tree).unwrap();
                tree.join("mine")
            }
            "copy" => state.join("test-copy-interrupted"),
            _ => tree.join("mine"),
        };
        fs::write(&extra, "preserve").unwrap();
        assert!(
            !f.call("discard", &[plan["digest"].as_str().unwrap()])
                .status
                .success()
        );
        let pending = f.ok("show", &[]);
        assert_eq!(pending["steps"][2]["step"], "discarded");
        assert!(
            !f.call("discard", &[pending["digest"].as_str().unwrap()])
                .status
                .success()
        );
        assert_eq!(fs::read(extra).unwrap(), b"preserve");
        f.original();
    }
}

#[path = "fix/integration.rs"]
mod integration;

#[path = "fix/team.rs"]
mod team;

#[cfg(feature = "author")]
#[path = "fix/author.rs"]
mod author;
