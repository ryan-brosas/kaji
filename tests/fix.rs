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
