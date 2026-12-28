use super::*;
use std::{
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::PathBuf,
};

fn private_parent() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn request(dialect: &str, file: &str) -> String {
    json!({"dialect": dialect, "executable": "/opt/kaji",
        "manifest": "/private/catalog.json", "files": [file]})
    .to_string()
}

fn sandbox(dir: &Path, root: &Path, args: &[&str], input: &str) -> Output {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_kaji"));
    cli.args(["profile", "sandbox", args[0]])
        .arg(root)
        .args(&args[1..]);
    invoke(dir, &mut cli, input.as_bytes())
}

fn check_report(value: &Value, dialect: &str, generation: u64, restored: Value) {
    assert_eq!(value.as_object().unwrap().len(), 5);
    assert_eq!(value["dialect"], dialect);
    assert_eq!(value["generation"], generation);
    assert_eq!(value["active"], Value::Null);
    assert_eq!(value["restored_from"], restored);
    let digest = value["digest"].as_str().unwrap();
    assert_eq!(digest.len(), 64);
    assert!(
        digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
}

fn refuse(out: Output) {
    assert!(!out.status.success(), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
}

#[derive(Debug, PartialEq, Eq)]
struct FileState {
    path: PathBuf,
    identity: (u64, u32),
    modified: (i64, i64),
    changed: (i64, i64),
    contents: Vec<u8>,
}

// Record the whole private parent without assuming the bookkeeping layout.
fn tree(root: &Path) -> Vec<FileState> {
    let mut pending = vec![root.to_path_buf()];
    let mut entries = Vec::new();
    while let Some(path) = pending.pop() {
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.is_dir() {
            pending.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
        }
        let contents = if meta.is_file() {
            fs::read(&path).unwrap()
        } else {
            Vec::new()
        };
        entries.push(FileState {
            path,
            identity: (meta.ino(), meta.mode()),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            contents,
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries
}

#[test]
fn apply_and_rollback_publish_immutable_generations_and_retry_without_writes() {
    let cwd = tempfile::tempdir().unwrap();
    let parent = private_parent();
    let root = parent.path().join("SECRET_MARKER-sandbox");
    let first = request("pi-v1", "src/lib.rs");
    let changed = request("pi-v1", "src/main.rs");
    let one = success(sandbox(cwd.path(), &root, &["apply", "0"], &first));
    check_report(&one, "pi-v1", 1, Value::Null);
    let config1 = root.join("1/project/.pi/mcp.json");
    let bytes1 = fs::read(&config1).unwrap();
    let unchanged = tree(parent.path());
    assert_eq!(success(sandbox(cwd.path(), &root, &["status"], "")), one);
    for expected in ["0", "1"] {
        assert_eq!(
            success(sandbox(cwd.path(), &root, &["apply", expected], &first)),
            one
        );
        assert_eq!(tree(parent.path()), unchanged);
    }

    let two = success(sandbox(cwd.path(), &root, &["apply", "1"], &changed));
    check_report(&two, "pi-v1", 2, Value::Null);
    let config2 = root.join("2/project/.pi/mcp.json");
    let bytes2 = fs::read(&config2).unwrap();
    assert_ne!(bytes1, bytes2);
    assert_eq!(fs::read(&config1).unwrap(), bytes1);
    let unchanged = tree(parent.path());
    for expected in ["1", "2"] {
        assert_eq!(
            success(sandbox(cwd.path(), &root, &["apply", expected], &changed)),
            two
        );
        assert_eq!(tree(parent.path()), unchanged);
    }
    for expected in ["0", "1"] {
        refuse(sandbox(cwd.path(), &root, &["apply", expected], &first));
        assert_eq!(tree(parent.path()), unchanged);
    }

    let three = success(sandbox(cwd.path(), &root, &["rollback", "2", "1"], ""));
    check_report(&three, "pi-v1", 3, json!(1));
    assert_eq!(
        fs::read(root.join("3/project/.pi/mcp.json")).unwrap(),
        bytes1
    );
    assert_eq!(fs::read(config1).unwrap(), bytes1);
    assert_eq!(fs::read(config2).unwrap(), bytes2);
    let unchanged = tree(parent.path());
    assert_eq!(
        success(sandbox(cwd.path(), &root, &["rollback", "2", "1"], "")),
        three
    );
    assert_eq!(success(sandbox(cwd.path(), &root, &["status"], "")), three);
    assert_eq!(
        success(sandbox(cwd.path(), &root, &["rollback", "3", "1"], "")),
        three
    );
    assert_eq!(tree(parent.path()), unchanged);
}

#[test]
fn changed_or_unowned_roots_are_refused_without_changing_them() {
    let cwd = tempfile::tempdir().unwrap();
    let parent = private_parent();
    let root = parent.path().join("SECRET_MARKER-sandbox");
    let first = request("pi-v1", "src/lib.rs");
    let changed = request("pi-v1", "src/main.rs");
    success(sandbox(cwd.path(), &root, &["apply", "0"], &first));
    success(sandbox(cwd.path(), &root, &["apply", "1"], &changed));
    fs::write(root.join("2/project/.pi/mcp.json"), PRIVATE).unwrap();
    let unchanged = tree(parent.path());
    refuse(sandbox(cwd.path(), &root, &["apply", "2"], &changed));
    refuse(sandbox(cwd.path(), &root, &["rollback", "2", "1"], ""));
    assert_eq!(tree(parent.path()), unchanged);

    let unowned = parent.path().join("SECRET_MARKER-unowned");
    fs::create_dir(&unowned).unwrap();
    fs::write(unowned.join("keep"), PRIVATE).unwrap();
    let unchanged = tree(parent.path());
    refuse(sandbox(cwd.path(), &unowned, &["apply", "0"], &first));
    refuse(sandbox(cwd.path(), &unowned, &["status"], ""));
    refuse(sandbox(cwd.path(), &unowned, &["rollback", "1", "1"], ""));
    assert_eq!(tree(parent.path()), unchanged);
}

#[test]
fn only_the_original_request_can_finish_an_interrupted_publication() {
    let cwd = tempfile::tempdir().unwrap();
    let parent = private_parent();
    let root = parent.path().join("sandbox");
    let first = request("codex-v1", "lib.rs");
    let second = request("codex-v1", "other.rs");
    let run = |args: &[&str], body: &str| sandbox(cwd.path(), &root, args, body);
    for (n, cmd, raw) in [
        (1, &["apply", "0"][..], first.as_str()),
        (2, &["apply", "1"][..], second.as_str()),
        (3, &["rollback", "2", "1"][..], ""),
    ] {
        let report = success(run(cmd, raw));
        // Recreate the state after publishing a slot but before moving its receipt.
        fs::rename(
            root.join(format!("{n}.json")),
            root.join(format!("{n}/pending.json")),
        )
        .unwrap();
        let pending = tree(parent.path());
        refuse(run(&["status"], ""));
        refuse(run(
            &["apply", cmd[1]],
            if n == 1 { &second } else { &first },
        ));
        refuse(run(&["apply", &n.to_string()], &second));
        assert_eq!(tree(parent.path()), pending);
        assert_eq!(success(run(cmd, raw)), report);
        assert_eq!(success(run(&["status"], "")), report);
    }
}

#[test]
fn unpublished_stages_do_not_count_toward_the_generation_limit() {
    let cwd = tempfile::tempdir().unwrap();
    let parent = private_parent();
    for i in 0..65 {
        let stage = parent.path().join(format!(".kaji-stage-{i:016x}"));
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("keep"), PRIVATE).unwrap();
    }
    let original = tree(parent.path());
    let root = parent.path().join("sandbox");
    let report = success(sandbox(
        cwd.path(),
        &root,
        &["apply", "0"],
        &request("pi-v1", "lib.rs"),
    ));
    assert_eq!(report["generation"], 1);
    let current = tree(parent.path());
    for file in original.iter().filter(|file| file.path != parent.path()) {
        assert!(current.contains(file));
    }
}

#[test]
fn a_new_sandbox_cannot_change_an_existing_generation_or_share_its_parent() {
    let cwd = tempfile::tempdir().unwrap();
    let parent = private_parent();
    let root = parent.path().join("sandbox");
    let apply = |path: &Path| {
        sandbox(
            cwd.path(),
            path,
            &["apply", "0"],
            &request("claude-code-v1", "lib.rs"),
        )
    };
    let report = success(apply(&root));
    let original = tree(parent.path());
    for dir in [
        parent.path().to_owned(),
        root.clone(),
        root.join("1"),
        root.join("1/project"),
    ] {
        refuse(apply(&dir.join("nested")));
        assert_eq!(tree(parent.path()), original);
    }
    assert_eq!(success(sandbox(cwd.path(), &root, &["status"], "")), report);
}

#[test]
fn private_parent_excludes_workspaces_and_client_settings() {
    let cwd = private_parent();
    let parent = private_parent();
    let input = request("pi-v1", "lib.rs");
    let refuse_at = |dir: &Path| {
        let root = dir.join("sandbox");
        refuse(sandbox(cwd.path(), &root, &["apply", "0"], &input));
        assert!(!root.exists());
    };
    refuse_at(cwd.path());
    let settings = parent.path().join(".codex");
    fs::create_dir(&settings).unwrap();
    fs::set_permissions(&settings, fs::Permissions::from_mode(0o700)).unwrap();
    refuse_at(&settings);
    fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o755)).unwrap();
    refuse_at(parent.path());
    fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(parent.path().join(".git"), "gitdir: elsewhere").unwrap();
    refuse_at(parent.path());
}

#[test]
fn moved_roots_links_and_missing_history_block_publication() {
    let cwd = tempfile::tempdir().unwrap();
    let parent = private_parent();
    let root = parent.path().join("sandbox");
    let input = request("claude-code-v1", "lib.rs");
    let run = |root: &Path, n: &str| sandbox(cwd.path(), root, &["apply", n], &input);
    let other = parent.path().join("other");
    symlink(&other, &root).unwrap();
    refuse(run(&root, "0"));
    assert!(!other.exists());
    fs::remove_file(&root).unwrap();
    success(run(&root, "0"));
    fs::rename(&root, &other).unwrap();
    refuse(run(&other, "1"));
    fs::rename(&other, &root).unwrap();
    let file = root.join("1/project/.mcp.json");
    fs::hard_link(&file, &other).unwrap();
    refuse(run(&root, "1"));
    fs::remove_file(&file).unwrap();
    symlink(&other, &file).unwrap();
    refuse(run(&root, "1"));
    fs::remove_dir_all(root.join("1")).unwrap();
    let unchanged = tree(parent.path());
    refuse(run(&root, "0"));
    assert_eq!(tree(parent.path()), unchanged);
}

#[test]
fn generation_arguments_must_be_canonical_decimal() {
    let cwd = tempfile::tempdir().unwrap();
    let parent = private_parent();
    let root = parent.path().join("SECRET_MARKER-sandbox");
    let input = request("pi-v1", "src/lib.rs");
    success(sandbox(cwd.path(), &root, &["apply", "0"], &input));
    let unchanged = tree(parent.path());
    for invalid in ["", "00", "01", "+1", "-1", " 1", "18446744073709551616"] {
        refuse(sandbox(cwd.path(), &root, &["apply", invalid], &input));
        refuse(sandbox(cwd.path(), &root, &["rollback", invalid, "1"], ""));
        refuse(sandbox(cwd.path(), &root, &["rollback", "1", invalid], ""));
        assert_eq!(tree(parent.path()), unchanged);
    }
}

#[test]
fn generated_config_scans_as_a_project_declaration_for_each_dialect() {
    for (dialect, config) in [
        ("claude-code-v1", ".mcp.json"),
        ("codex-v1", ".codex/config.toml"),
        ("opencode-v2", "opencode.jsonc"),
        ("pi-v1", ".pi/mcp.json"),
    ] {
        let cwd = tempfile::tempdir().unwrap();
        let parent = private_parent();
        let root = parent.path().join("SECRET_MARKER-sandbox");
        let report = success(sandbox(
            cwd.path(),
            &root,
            &["apply", "0"],
            &request(dialect, "src/lib.rs"),
        ));
        check_report(&report, dialect, 1, Value::Null);
        let project = root.join("1/project");
        assert!(project.join(config).is_file());
        let unchanged = tree(parent.path());
        let input = cwd.path().join("scan-request");
        fs::write(
            &input,
            json!({"dialect": dialect, "project_path": config}).to_string(),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .args(["profile", "scan"])
            .env_clear()
            .env("HOME", cwd.path())
            .current_dir(&project)
            .stdin(Stdio::from(fs::File::open(input).unwrap()))
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&out.stdout).contains(PRIVATE));
        assert!(!String::from_utf8_lossy(&out.stderr).contains(PRIVATE));
        let scan = success(out);
        assert_eq!(
            scan["project"],
            json!({"entries": 1, "disabled": 0, "kaji": "declared"})
        );
        assert_eq!(scan["source"], "incomplete");
        assert_eq!(tree(parent.path()), unchanged);
    }
}
