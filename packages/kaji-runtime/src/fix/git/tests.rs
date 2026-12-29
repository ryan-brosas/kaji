use super::*;
use std::os::unix::fs::symlink;
use tempfile::{TempDir, tempdir};

const PATCH: &[u8] =
    b"diff --git a/src/file b/src/file\n--- a/src/file\n+++ b/src/file\n@@ -1 +1 @@\n-bug\n+fix\n";

#[test]
fn replacements_use_original_byte_ranges_and_preserve_untouched_bytes() {
    let edit = |before: &str, after: &str| Replacement {
        before: before.into(),
        after: after.into(),
    };
    let original = "\u{feff}αβ\r\nend";
    for edits in [
        [edit("α", "ββ"), edit("β", "x"), edit("end", "done")],
        [edit("end", "done"), edit("β", "x"), edit("α", "ββ")],
    ] {
        assert_eq!(
            edited_text(original, &edits).unwrap(),
            "\u{feff}ββx\r\ndone"
        );
    }
    for edits in [
        vec![],
        vec![edit("aa", "x")],
        vec![edit("ab", "x"), edit("bc", "y")],
        vec![edit("b", "x"), edit("x", "y")],
        vec![edit("b", "bc"), edit("c", "")],
        vec![edit("c", "x"), edit("", "y")],
    ] {
        assert!(edited_text("aaabc", &edits).is_err());
    }
    let edits: Vec<_> = "abcdefghijklmnopq"
        .chars()
        .map(|c| edit(&c.to_string(), "x"))
        .collect();
    assert!(edited_text("abcdefghijklmnopq", &edits[..16]).is_ok());
    assert!(edited_text("abcdefghijklmnopq", &edits).is_err());
}

fn commit(repo: &Repo) {
    repo.run(&["add", "."], &[]).unwrap();
    repo.run(
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-qm",
            "fixture",
        ],
        &[],
    )
    .unwrap();
}

fn source(format: &str) -> (TempDir, Repo) {
    let dir = tempdir().unwrap();
    let repo = Repo::at(dir.path()).unwrap();
    repo.run(&["init", "-q", "--template=", format], &[])
        .unwrap();
    fs::create_dir(repo.root.join("src")).unwrap();
    fs::write(repo.root.join("src/file"), "bug\n").unwrap();
    fs::write(repo.root.join(".gitignore"), "ignored\n").unwrap();
    commit(&repo);
    (dir, repo)
}

fn fixture() -> (TempDir, String) {
    let (_dir, repo) = source("--object-format=sha1");
    let dir = tempdir().unwrap();
    let head = snapshot(&repo.root).unwrap().head;
    create(&repo.root, &head, dir.path()).unwrap();
    (dir, head)
}

#[test]
fn records_both_dirty_layers_without_content_and_never_mutates_the_source() {
    let (_src, repo) = source("--object-format=sha1");
    let file = repo.root.join("src/file");
    fs::write(&file, "staged secret\n").unwrap();
    repo.run(&["add", "."], &[]).unwrap();
    fs::write(&file, "unstaged secret\n").unwrap();
    fs::write(repo.root.join("private notes\n"), "untracked secret").unwrap();
    let index = fs::read(repo.admin.join("index")).unwrap();
    let head = fs::read(repo.admin.join("HEAD")).unwrap();
    let base = snapshot(&repo.root).unwrap();
    assert_eq!(
        base.dirty,
        [
            r#"staged M "src/file""#,
            r#"unstaged M "src/file""#,
            r#"untracked "private notes\n""#
        ]
    );
    assert!(!serde_json::to_string(&base).unwrap().contains("secret"));
    fs::write(repo.root.join("private notes\n"), "changed").unwrap();
    assert_eq!(snapshot(&repo.root).unwrap(), base);
    fs::write(&file, "changed secret\n").unwrap();
    assert_ne!(snapshot(&repo.root).unwrap().fingerprint, base.fingerprint);
    let dir = tempdir().unwrap();
    create(&repo.root, &base.head, dir.path()).unwrap();
    assert_eq!(
        fs::read(dir.path().join("tree/src/file")).unwrap(),
        b"bug\n"
    );
    assert!(!dir.path().join("tree/private notes\n").exists());
    assert_eq!(fs::read(repo.admin.join("HEAD")).unwrap(), head);
    assert_eq!(fs::read(repo.admin.join("index")).unwrap(), index);
    assert_eq!(fs::read(&file).unwrap(), b"changed secret\n");
    assert!(!repo.admin.join("worktrees").exists());
}

#[test]
fn uses_only_one_commit_and_never_imports_repo_config_or_executes_filters() {
    let (_src, repo) = source("--object-format=sha256");
    let parent = repo.source_head().unwrap();
    fs::write(
        repo.root.join(".gitattributes"),
        "src/file filter=fixture\n",
    )
    .unwrap();
    commit(&repo);
    repo.run(&["config", "filter.fixture.clean", "touch marker"], &[])
        .unwrap();
    repo.run(&["config", "filter.fixture.smudge", "touch marker"], &[])
        .unwrap();
    repo.run(&["config", "remote.origin.url", "private"], &[])
        .unwrap();
    fs::write(repo.root.join("src/file"), "dirty\n").unwrap();
    let base = snapshot(&repo.root).unwrap();
    assert_eq!(base.head.len(), 64);
    let dir = tempdir().unwrap();
    create(&repo.root, &base.head, dir.path()).unwrap();
    let tree = Repo::at(&dir.path().join("tree")).unwrap();
    assert!(!repo.root.join("marker").exists());
    assert!(!tree.root.join("marker").exists());
    assert!(tree.run(&["cat-file", "-e", &parent], &[]).is_err());
    assert_eq!(tree.run(&["remote"], &[]).unwrap(), b"");
    assert_eq!(tree.oid(&["rev-parse", "HEAD"]).unwrap(), base.head);
    assert!(tree.run(&["symbolic-ref", "HEAD"], &[]).is_err());
}

#[test]
fn preview_is_private_and_apply_adopts_only_the_exact_result() {
    let (dir, base) = fixture();
    let tree = dir.path().join("tree");
    let file = tree.join("src/file");
    let expected = preview(dir.path(), &base, PATCH).unwrap();
    verify_base(dir.path(), &base).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"bug\n");
    let changed = utf8(PATCH).unwrap().replace("+fix", "+other");
    assert!(apply(dir.path(), &base, changed.as_bytes(), &expected).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"bug\n");
    apply(dir.path(), &base, PATCH, &expected).unwrap();
    apply(dir.path(), &base, PATCH, &expected).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"fix\n");
    verify_candidate(dir.path(), &base, &expected).unwrap();
    assert!(verify_base(dir.path(), &base).is_err());
    let copied = tempdir().unwrap();
    copy_inputs(&tree, copied.path()).unwrap();
    verify_copy(&tree, copied.path(), &expected).unwrap();
    assert!(!copied.path().join(".git").exists());
    fs::write(copied.path().join("src/file"), "bad\n").unwrap();
    assert!(verify_copy(&tree, copied.path(), &expected).is_err());
    fs::write(&file, "bad\n").unwrap();
    assert!(apply(dir.path(), &base, PATCH, &expected).is_err());
    assert!(verify_candidate(dir.path(), &base, &expected).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"bad\n");
}

#[test]
fn checkout_verification_rejects_a_missing_base_with_a_complete_staged_tree() {
    let src = tempdir().unwrap();
    let repo = Repo::at(src.path()).unwrap();
    repo.run(&["init", "-q", "--template=", "--object-format=sha1"], &[])
        .unwrap();
    fs::create_dir(repo.root.join("src")).unwrap();
    fs::write(repo.root.join("src/file"), "bug\n").unwrap();
    commit(&repo);
    let base = repo.source_head().unwrap();
    let preview_dir = tempdir().unwrap();
    create(src.path(), &base, preview_dir.path()).unwrap();
    let tree = preview(preview_dir.path(), &base, PATCH).unwrap();
    let digest = "a".repeat(64);
    let receipt = crate::fix::Checkout {
        branch: format!("kaji-review-{digest}"),
        digest,
        base,
        tree,
    };
    let staged = tempdir().unwrap();
    stage_checkout(src.path(), staged.path(), PATCH, &receipt).unwrap();
    let root = staged.path().join("tree");
    verify_checkout(&root, &receipt).unwrap();
    let checkout = Repo::at(&root).unwrap();
    let packs: Vec<_> = fs::read_dir(checkout.admin.join("objects/pack"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(
        packs
            .iter()
            .any(|path| path.extension().is_some_and(|ext| ext == "pack"))
    );
    for pack in packs {
        fs::remove_file(pack).unwrap();
    }
    assert!(
        checkout
            .run(&["cat-file", "-e", &receipt.base], &[])
            .is_err()
    );
    checkout
        .run(&["cat-file", "-e", &receipt.tree], &[])
        .unwrap();
    checkout
        .run(
            &["diff-index", "--quiet", "--cached", &receipt.tree, "--"],
            &[],
        )
        .unwrap();
    assert_eq!(
        checkout.run(&["cat-file", "-p", ":src/file"], &[]).unwrap(),
        b"fix\n"
    );
    assert_eq!(fs::read(root.join("src/file")).unwrap(), b"fix\n");
    assert!(verify_checkout(&root, &receipt).is_err());
}

#[test]
fn rejects_ignored_files_links_and_modified_administration_before_dispatch() {
    let (dir, base) = fixture();
    let tree = dir.path().join("tree");
    let copied = tempdir().unwrap();
    copy_inputs(&tree, copied.path()).unwrap();
    verify_copy(&tree, copied.path(), &base).unwrap();
    let expected = preview(dir.path(), &base, PATCH).unwrap();
    let hidden = tree.join("ignored");
    fs::write(&hidden, "keep").unwrap();
    assert!(apply(dir.path(), &base, PATCH, &expected).is_err());
    fs::remove_file(&hidden).unwrap();
    let outside = dir.path().join("outside");
    fs::write(&outside, "bug\n").unwrap();
    let path = tree.join("src/file");
    fs::remove_file(&path).unwrap();
    symlink(&outside, &path).unwrap();
    assert!(apply(dir.path(), &base, PATCH, &expected).is_err());
    assert!(copy_inputs(&tree, tempdir().unwrap().path()).is_err());
    assert_eq!(fs::read(&outside).unwrap(), b"bug\n");
    fs::remove_file(&path).unwrap();
    fs::hard_link(&outside, &path).unwrap();
    assert!(verify_base(dir.path(), &base).is_err());
    fs::remove_file(&path).unwrap();
    fs::write(&path, "bug\n").unwrap();
    fs::write(tree.join(".git/config"), "[core]\nworktree = /tmp\n").unwrap();
    assert!(verify_base(dir.path(), &base).is_err());
}

#[test]
fn rejects_symlink_entries_and_unsafe_patch_headers() {
    let (_src, repo) = source("--object-format=sha1");
    symlink("/tmp", repo.root.join("link")).unwrap();
    commit(&repo);
    let dir = tempdir().unwrap();
    assert!(create(&repo.root, &repo.source_head().unwrap(), dir.path()).is_err());
    assert!(!dir.path().join("tree/link").is_symlink());
    let (dir, base) = fixture();
    for patch in [
        "--- /dev/null\n+++ b/../outside\n@@ -0,0 +1 @@\n+bad\n",
        "--- /dev/null\n+++ b/.git/config\n@@ -0,0 +1 @@\n+bad\n",
        "diff --git a/link b/link\nnew file mode 120000\n--- /dev/null\n+++ b/link\n@@ -0,0 +1 @@\n+/tmp\n",
        "diff --git a/a b/a\nGIT binary patch\nliteral 12\n",
    ] {
        assert!(
            preview(dir.path(), &base, patch.as_bytes()).is_err(),
            "{patch}"
        );
    }
    verify_base(dir.path(), &base).unwrap();
    assert!(!dir.path().join("outside").exists());
}

#[test]
fn admits_regular_additions_and_deletions_but_detects_a_different_staged_result() {
    let (dir, base) = fixture();
    let repo = Repo::at(&dir.path().join("tree")).unwrap();
    let patch = b"diff --git a/src/file b/src/file
deleted file mode 100644
--- a/src/file
+++ /dev/null
@@ -1 +0,0 @@
-bug
diff --git a/test case b/test case
new file mode 100644
--- /dev/null
+++ b/test case
@@ -0,0 +1 @@
+added
";
    let expected = preview(dir.path(), &base, patch).unwrap();
    apply(dir.path(), &base, patch, &expected).unwrap();
    assert!(!repo.root.join("src/file").exists());
    assert_eq!(fs::read(repo.root.join("test case")).unwrap(), b"added\n");
    fs::write(repo.root.join("test case"), "other\n").unwrap();
    repo.run(&["add", "."], &[]).unwrap();
    assert!(verify_candidate(dir.path(), &base, &expected).is_err());
    assert!(apply(dir.path(), &base, patch, &expected).is_err());
    assert_eq!(fs::read(repo.root.join("test case")).unwrap(), b"other\n");
}

#[test]
fn hunk_contents_are_not_paths_and_later_file_headers_still_are() {
    let (_src, repo) = source("--object-format=sha1");
    fs::write(repo.root.join("src/file"), "-- old comment\n").unwrap();
    commit(&repo);
    let head = repo.source_head().unwrap();
    let dir = tempdir().unwrap();
    create(&repo.root, &head, dir.path()).unwrap();
    let patch = "--- a/src/file\n+++ b/src/file\n@@ -1 +1 @@\n--- old comment\n+++ new comment\n";
    let tree = preview(dir.path(), &head, patch.as_bytes()).unwrap();
    let invalid = format!("{patch}--- /dev/null\n+++ b/../other\n@@ -0,0 +1 @@\n+x\n");
    assert!(preview(dir.path(), &head, invalid.as_bytes()).is_err());
    apply(dir.path(), &head, patch.as_bytes(), &tree).unwrap();
    assert_eq!(
        fs::read(dir.path().join("tree/src/file")).unwrap(),
        b"++ new comment\n"
    );
}

#[test]
fn private_checkout_and_patch_compare_raw_committed_bytes() {
    let (_src, repo) = source("--object-format=sha1");
    fs::write(repo.root.join(".gitattributes"), "src/file text eol=crlf\n").unwrap();
    commit(&repo);
    let head = repo.source_head().unwrap();
    let dir = tempdir().unwrap();
    create(&repo.root, &head, dir.path()).unwrap();
    let tree = preview(dir.path(), &head, PATCH).unwrap();
    apply(dir.path(), &head, PATCH, &tree).unwrap();
    assert_eq!(
        fs::read(dir.path().join("tree/src/file")).unwrap(),
        b"fix\n"
    );
}

#[test]
fn copied_index_rechecks_matching_stats_before_reporting_clean() {
    let (_dir, repo) = source("--object-format=sha1");
    let path = repo.root.join("src/file");
    let timestamp = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let rewrite = |text| {
        fs::write(&path, text).unwrap();
        File::open(&path).unwrap().set_modified(timestamp).unwrap();
    };
    rewrite("old\n");
    commit(&repo);
    let index = fs::read(repo.admin.join("index")).unwrap();
    rewrite("new\n");
    let (_tmp, copied, head) = source_index(&repo.root).unwrap();
    // Model a filesystem where the edit and the index entry share a clock tick.
    fs::write(copied.admin.join("config"), "[core]\ntrustctime = false\n").unwrap();
    let snapshot = status(&copied, head, None).unwrap();
    assert_eq!(snapshot.dirty, [r#"unstaged M "src/file""#]);
    assert_eq!(fs::read(repo.admin.join("index")).unwrap(), index);
}

#[test]
fn split_index_keeps_staged_and_unstaged_changes_private() {
    for hash in ["--object-format=sha1", "--object-format=sha256"] {
        let (_src, repo) = source(hash);
        repo.run(&["update-index", "--split-index"], &[]).unwrap();
        assert!(
            !repo
                .run(&["rev-parse", "--shared-index-path"], &[])
                .unwrap()
                .is_empty()
        );
        let index = fs::read(repo.admin.join("index")).unwrap();
        assert!(snapshot(&repo.root).unwrap().dirty.is_empty());
        assert_eq!(fs::read(repo.admin.join("index")).unwrap(), index);
        fs::write(repo.root.join("src/file"), "staged\n").unwrap();
        repo.run(&["add", "src/file"], &[]).unwrap();
        fs::write(repo.root.join("src/file"), "more\n").unwrap();
        assert_eq!(snapshot(&repo.root).unwrap().dirty.len(), 2);
        assert_eq!(repo.run(&["show", ":src/file"], &[]).unwrap(), b"staged\n");
    }
}

fn snippets(dir: &TempDir, old: &str, new: &str) -> (PathBuf, PathBuf) {
    let before = dir.path().join("before");
    let after = dir.path().join("after");
    fs::write(&before, old).unwrap();
    fs::write(&after, new).unwrap();
    (before, after)
}

#[test]
fn create_only_adds_the_named_regular_file_in_the_private_tree() {
    let (src, repo) = source("--object-format=sha256");
    let index = fs::read(repo.admin.join("index")).unwrap();
    for (name, content) in [
        ("new", "one line\n"),
        (
            "src/π file",
            "\u{feff}first\r\n--- /dev/null\n+++ b/other\nlast",
        ),
    ] {
        let target = create_target(src.path(), name).unwrap();
        assert!(target.text.is_empty());
        let (base, patch) = target.create(name, content).unwrap();
        assert_eq!(base, snapshot(src.path()).unwrap());
        let dir = tempdir().unwrap();
        create(src.path(), &base.head, dir.path()).unwrap();
        let tree = preview(dir.path(), &base.head, patch.as_bytes()).unwrap();
        apply(dir.path(), &base.head, patch.as_bytes(), &tree).unwrap();
        let copy = dir.path().join("tree").join(name);
        assert_eq!(fs::read_to_string(&copy).unwrap(), content);
        assert_eq!(copy.metadata().unwrap().mode() & 0o111, 0);
        assert!(!dir.path().join("tree/other").exists());
        assert!(!src.path().join(name).exists());
    }
    assert_eq!(fs::read(repo.admin.join("index")).unwrap(), index);
}

#[test]
fn creation_requires_the_original_name_and_bounded_nonempty_text() {
    let (src, _) = source("--object-format=sha1");
    let draft = || create_target(src.path(), "new").unwrap();
    assert!(draft().create("other", "text").is_err());
    for invalid in ["", "a\0b", &"\n".repeat(crate::fix::MAX_PATCH)] {
        assert!(draft().create("new", invalid).is_err());
    }
}

#[test]
fn creation_rejects_ignored_and_dangling_entries_and_requires_a_committed_parent() {
    let (src, _) = source("--object-format=sha1");
    let root = src.path();
    let base = snapshot(root).unwrap();
    fs::write(root.join("ignored"), "private").unwrap();
    symlink("missing", root.join("src/ignored")).unwrap();
    assert_eq!(snapshot(root).unwrap(), base);
    fs::create_dir(root.join("untracked")).unwrap();
    for name in [
        "ignored",
        "src/ignored",
        "untracked/new",
        "../new",
        ".Git/new",
    ] {
        assert!(create_target(root, name).is_err(), "{name}");
    }
    fs::rename(root.join("src"), root.join("moved")).unwrap();
    assert!(create_target(root, "src/new").is_err());
    symlink("moved", root.join("src")).unwrap();
    assert!(create_target(root, "src/new").is_err());
}

#[test]
fn creation_rejects_head_and_index_collisions_even_when_the_path_is_missing() {
    let (src, repo) = source("--object-format=sha1");
    let root = src.path();
    fs::create_dir(root.join("staged")).unwrap();
    fs::write(root.join("staged/new"), "staged").unwrap();
    fs::write(root.join("src/added"), "staged").unwrap();
    fs::remove_file(root.join("src/file")).unwrap();
    repo.run(&["add", "."], &[]).unwrap();
    fs::remove_dir_all(root.join("staged")).unwrap();
    fs::remove_file(root.join("src/added")).unwrap();
    for name in ["src/file", "staged", "src/added"] {
        assert!(create_target(root, name).is_err(), "{name}");
    }
    fs::remove_dir(root.join("src")).unwrap();
    assert!(create_target(root, "src").is_err());
}

#[test]
fn literal_replacement_preserves_bytes_outside_the_match_and_executable_mode() {
    let (src, repo) = source("--object-format=sha256");
    let name = "src/π file";
    let file = src.path().join(name);
    let original = "\u{feff}keep\r\nremove [.*]\r\n界final";
    fs::write(&file, original).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    commit(&repo);
    let dir = tempdir().unwrap();
    let (before, after) = snippets(&dir, "remove [.*]\r\n界", "");
    let (base, patch) = replacement(src.path(), name, &before, &after).unwrap();
    assert_eq!(base, snapshot(src.path()).unwrap());
    assert!(patch.starts_with("diff --git a/src/π file b/src/π file\n"));
    create(src.path(), &base.head, dir.path()).unwrap();
    let tree = preview(dir.path(), &base.head, patch.as_bytes()).unwrap();
    apply(dir.path(), &base.head, patch.as_bytes(), &tree).unwrap();
    let copy = dir.path().join("tree").join(name);
    assert_eq!(fs::read_to_string(&copy).unwrap(), "\u{feff}keep\r\nfinal");
    assert_ne!(copy.metadata().unwrap().mode() & 0o100, 0);
    assert_eq!(fs::read_to_string(file).unwrap(), original);
}

#[test]
fn replacement_refuses_ambiguous_preimages_and_unsupported_files() {
    let (src, repo) = source("--object-format=sha1");
    let dir = tempdir().unwrap();
    let (before, after) = snippets(&dir, "aa", "b");
    let file = src.path().join("src/file");
    for bytes in [b"aaa".as_slice(), b"aa aa", b"none", b"aa\0", b"aa\xff"] {
        fs::write(&file, bytes).unwrap();
        commit(&repo);
        assert!(replacement(src.path(), "src/file", &before, &after).is_err());
    }
}

#[test]
fn replacement_refuses_staged_edits_even_if_working_bytes_match_head() {
    let (src, repo) = source("--object-format=sha1");
    let dir = tempdir().unwrap();
    let (before, after) = snippets(&dir, "bug", "fix");
    let file = src.path().join("src/file");
    fs::write(&file, "staged").unwrap();
    repo.run(&["add", "src/file"], &[]).unwrap();
    fs::write(&file, "bug\n").unwrap();
    assert!(replacement(src.path(), "src/file", &before, &after).is_err());
    assert_eq!(repo.run(&["show", ":src/file"], &[]).unwrap(), b"staged");
}

#[test]
fn moving_head_before_materialization_invalidates_an_otherwise_applicable_edit() {
    let (src, repo) = source("--object-format=sha1");
    let dir = tempdir().unwrap();
    let (before, after) = snippets(&dir, "bug", "fix");
    let (snapshot, _) = replacement(src.path(), "src/file", &before, &after).unwrap();
    fs::write(src.path().join("unrelated"), "new commit").unwrap();
    commit(&repo);
    assert!(create(src.path(), &snapshot.head, dir.path()).is_err());
    assert!(!dir.path().join("tree").exists());
}
