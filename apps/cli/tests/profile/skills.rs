use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
};

const SECRET: &str = "SECRET_MARKER";
const BODY: &str = "Keep these SECRET_MARKER instructions.\n";

fn package(root: &Path, name: &str, extra: &str, body: &str) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: Test skill.\ndisable-model-invocation: true\n{extra}---\n{body}"
        ),
    )
    .unwrap();
    dir
}

fn run(dir: &Path, args: &[&str], roots: &[(&str, &Path)]) -> Output {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_kaji"));
    cli.arg("skills").args(args);
    for (label, root) in roots {
        cli.args(["--root", label]).arg(root);
    }
    cli.env_clear()
        .env("HOME", dir)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[test]
fn list_qualifies_collisions_sorts_metadata_and_expand_preserves_body() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let z = tmp.path().join("z");
    let a_pkg = package(&a, "check-replay", "", BODY);
    let z_pkg = package(&z, "check-replay", "", BODY);
    let roots = [("zeta", z.as_path()), ("alpha", a.as_path())];
    let catalog = super::success(run(tmp.path(), &["list"], &roots));
    assert!(!catalog.to_string().contains(SECRET));
    let rows = catalog["skills"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (row, id, dir) in [
        (&rows[0], "alpha/check-replay", a_pkg),
        (&rows[1], "zeta/check-replay", z_pkg),
    ] {
        assert_eq!(row["id"], id);
        assert!(dir.is_absolute());
        assert_eq!(row["directory"], dir.to_str().unwrap());
        assert_eq!(row["description"], "Test skill.");
        assert_eq!(row["user_only"], true);
        assert_eq!(row["supported"], true);
        let digest = row["digest"].as_str().unwrap();
        assert_eq!(digest.len(), 64);
        assert!(
            digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        let expanded = super::success(run(tmp.path(), &["expand", id, digest], &roots));
        assert_eq!(expanded["id"], id);
        assert_eq!(expanded["digest"], digest);
        assert_eq!(expanded["instructions"], BODY);
    }
    let digest = rows[0]["digest"].as_str().unwrap();
    let out = run(tmp.path(), &["expand", "check-replay", digest], &roots);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains(SECRET),
        "{out:?}"
    );
}

#[test]
fn user_only_selection_keeps_arguments_and_resources_out_of_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("private");
    let skill = package(&root, "guide", "", BODY);
    fs::write(skill.join("notes"), SECRET).unwrap();
    let roots = [("here", root.as_path())];
    let info = super::success(run(dir.path(), &["list"], &roots));
    assert!(!info.to_string().contains(SECRET));
    let digest = info["skills"][0]["digest"].as_str().unwrap();
    let call = |args: &[&str]| run(dir.path(), args, &roots);
    let empty = call(&["prompt", "--budget", "0"]);
    assert!(empty.status.success() && empty.stdout.is_empty());
    let id = "here/guide";
    let args = ["expand", id, digest, "--argument", "--root"];
    let expanded = call(&args);
    let bytes = expanded.stdout.len();
    assert_eq!(super::success(expanded)["argument"], "--root");
    let short = call(&[args.as_slice(), &["--budget", &(bytes - 1).to_string()]].concat());
    assert!(String::from_utf8_lossy(&short.stderr).contains(&format!("{bytes} bytes")));
    let note = super::success(call(&["resource", id, digest, "notes"]));
    assert_eq!(note["text"], SECRET);
    let denied = [
        ("short budget", short),
        ("parent", call(&["resource", id, digest, "../notes"])),
        ("invoker", call(&["list", "--invoker", "operator"])),
    ];
    for (case, out) in denied {
        assert_eq!(out.status.code(), Some(1), "{case} {out:?}");
        assert!(out.stdout.is_empty(), "{case} {out:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains(SECRET),
            "{case} {out:?}"
        );
    }
}

#[test]
fn duplicate_labels_and_roots_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    package(&a, "one", "", BODY);
    package(&b, "two", "", BODY);
    let alias = tmp.path().join("alias");
    symlink(&a, &alias).unwrap();
    for roots in [
        [("same", a.as_path()), ("same", b.as_path())],
        [("first", &a), ("second", &a)],
        [("first", &a), ("second", &alias)],
    ] {
        let out = run(tmp.path(), &["list"], &roots);
        assert_eq!(out.status.code(), Some(1), "{roots:?} {out:?}");
        assert!(out.stdout.is_empty(), "{roots:?} {out:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains(SECRET),
            "{roots:?} {out:?}"
        );
    }
}

#[test]
fn digest_pins_inert_scripts_and_instruction_content() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dir = package(&root, "check-replay", "", BODY);
    let marker = tmp.path().join("executed");
    let script = dir.join("run.sh");
    fs::write(&script, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let roots = [("local", root.as_path())];
    let original = super::success(run(tmp.path(), &["list"], &roots))["skills"][0]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let expand = |digest: &str| {
        run(
            tmp.path(),
            &["expand", "local/check-replay", digest],
            &roots,
        )
    };
    let unknown = expand(&"0".repeat(64));
    fs::write(
        &script,
        format!("#!/bin/sh\ntouch {}\n# changed\n", marker.display()),
    )
    .unwrap();
    let updated = super::success(run(tmp.path(), &["list"], &roots))["skills"][0]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(original, updated);
    let script_change = expand(&original);
    let expanded = super::success(expand(&updated));
    assert_eq!(expanded["instructions"], BODY);
    package(
        &root,
        "check-replay",
        "",
        "Changed SECRET_MARKER instructions.\n",
    );
    let denied = [
        ("unknown", unknown),
        ("changed script", script_change),
        ("changed instructions", expand(&updated)),
    ];
    for (case, out) in denied {
        assert_eq!(out.status.code(), Some(1), "{case} {out:?}");
        assert!(out.stdout.is_empty(), "{case} {out:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains(SECRET),
            "{case} {out:?}"
        );
    }
    assert!(!marker.exists());
}

#[test]
fn unsupported_kernel_is_listed_but_cannot_expand() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    package(&root, "python-guide", "kernel: python\n", BODY);
    let roots = [("local", root.as_path())];
    let catalog = super::success(run(tmp.path(), &["list"], &roots));
    let row = &catalog["skills"][0];
    assert_eq!(row["id"], "local/python-guide");
    assert_eq!(row["supported"], false);
    let digest = row["digest"].as_str().unwrap();
    let out = run(
        tmp.path(),
        &["expand", "local/python-guide", digest],
        &roots,
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains(SECRET),
        "{out:?}"
    );
}

#[test]
fn invalid_paths_links_and_oversized_content_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let dir = package(&root, "check-replay", "", BODY);
    let roots = [("local", root.as_path())];
    let mut denied = Vec::new();
    for id in [
        "../SECRET_MARKER",
        "local/../SECRET_MARKER",
        "local//SECRET_MARKER",
    ] {
        denied.push((
            id,
            run(tmp.path(), &["expand", id, &"0".repeat(64)], &roots),
        ));
    }
    denied.push((
        "relative root",
        run(tmp.path(), &["list"], &[("local", Path::new("root"))]),
    ));
    let list = || run(tmp.path(), &["list"], &roots);

    let outside = tmp.path().join("outside");
    fs::write(&outside, SECRET).unwrap();
    fs::write(dir.join(".hidden"), SECRET).unwrap();
    denied.push(("hidden file", list()));
    fs::remove_file(dir.join(".hidden")).unwrap();
    symlink(&outside, dir.join("resource-link")).unwrap();
    denied.push(("resource symlink", list()));
    fs::remove_file(dir.join("resource-link")).unwrap();
    fs::hard_link(&outside, dir.join("resource-hard-link")).unwrap();
    denied.push(("resource hard link", list()));
    fs::remove_file(dir.join("resource-hard-link")).unwrap();
    fs::remove_file(dir.join("SKILL.md")).unwrap();
    symlink(&outside, dir.join("SKILL.md")).unwrap();
    denied.push(("guide symlink", list()));
    fs::remove_file(dir.join("SKILL.md")).unwrap();
    fs::remove_dir(&dir).unwrap();
    let outside_pkg = package(&tmp.path().join("elsewhere"), "check-replay", "", BODY);
    symlink(&outside_pkg, &dir).unwrap();
    denied.push(("package symlink", list()));
    fs::remove_file(&dir).unwrap();

    let dir = package(&root, "check-replay", "", &"x".repeat(8193));
    denied.push(("oversized body", list()));
    package(&root, "check-replay", "", BODY);
    fs::write(dir.join("oversized-resource"), vec![b'x'; 64 * 1024 + 1]).unwrap();
    denied.push(("oversized resource", list()));
    for (case, out) in denied {
        assert_eq!(out.status.code(), Some(1), "{case} {out:?}");
        assert!(out.stdout.is_empty(), "{case} {out:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains(SECRET),
            "{case} {out:?}"
        );
    }
}

fn preview(dir: &Path, input: &Value) -> Output {
    let mut cli = Command::new(env!("CARGO_BIN_EXE_kaji"));
    super::invoke(
        dir,
        cli.args(["profile", "skill-preview"]),
        input.to_string().as_bytes(),
    )
}

#[test]
fn skill_preview_protects_local_copies_and_releases_the_last_claim() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    package(&root.join("old"), "check", "", BODY);
    package(&root.join("new"), "check", "", "New copy.");
    let old = Some("old/check");
    let new = Some("new/check");
    for (base, project, pi, action) in [
        (None, old, old, "unowned"),
        (old, new, new, "local_change"),
        (old, None, old, "local_change"),
        (old, old, new, "replace"),
        (old, old, None, "remove"),
        (None, None, None, "keep"),
    ] {
        let input = json!({"name":"check","base":base,"project":project,
            "desired":{"codex-v1":null,"pi-v1":pi}});
        let consumers = if pi.is_some() {
            json!(["pi-v1"])
        } else {
            json!([])
        };
        assert_eq!(
            super::success(preview(root, &input)),
            json!({"action":action,"consumers":consumers})
        );
    }
}

#[test]
fn skill_preview_rejects_unsupported_packages_paths_and_claims() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let valid = package(&root.join("stage"), "check", "", BODY);
    package(&root.join("other"), "check", "kernel: unknown\n", BODY);
    symlink(root.join("stage"), root.join("alias")).unwrap();
    let mut input = json!({"name":"check","base":null,"project":null,
        "desired":{"codex-v1":null,"pi-v1":null}});
    for path in [
        "other/check",
        "stage/../stage/check",
        "stage//check",
        "alias/check",
        valid.to_str().unwrap(),
    ] {
        input["desired"]["pi-v1"] = json!(path);
        super::rejected(preview(root, &input));
    }
    input["desired"]["pi-v1"] = json!({"hidden":false});
    super::rejected(preview(root, &input));
    input["desired"] = json!({"codex-v1":"stage/check","pi-v1":null,"other":null});
    super::rejected(preview(root, &input));
    input["desired"].as_object_mut().unwrap().remove("other");
    fs::hard_link(valid.join("SKILL.md"), root.join("link")).unwrap();
    super::rejected(preview(root, &input));
}

#[test]
fn skill_preview_compares_consumer_packages_without_disclosure_or_execution() {
    let tmp = tempfile::tempdir().unwrap();
    let first = package(&tmp.path().join("SECRET_MARKER-a"), "kaji-review", "", BODY);
    let second = package(&tmp.path().join("SECRET_MARKER-b"), "kaji-review", "", BODY);
    let guide = fs::read(first.join("SKILL.md")).unwrap();
    let marker = tmp.path().join("executed");
    let script = format!("#!/bin/sh\ntouch '{}'\n# {SECRET}\n", marker.display());
    for dir in [&first, &second] {
        let path = dir.join("run.sh");
        fs::write(&path, &script).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let call = |input: &Value| preview(tmp.path(), input);
    let report = |input: &Value| super::success(call(input));
    let paths = ["SECRET_MARKER-a/kaji-review", "SECRET_MARKER-b/kaji-review"];
    let mut request = json!({"name":"kaji-review","base":null,"project":null,
        "desired":{"codex-v1":paths[0],"pi-v1":paths[1]}});
    let both = json!(["codex-v1", "pi-v1"]);
    assert_eq!(
        report(&request),
        json!({"action":"install","consumers":both})
    );
    request["base"] = json!(paths[0]);
    request["project"] = json!(paths[1]);
    request["desired"]["pi-v1"] = Value::Null;
    assert_eq!(
        report(&request),
        json!({"action":"keep","consumers":["codex-v1"]})
    );
    request["base"] = Value::Null;
    request["project"] = Value::Null;
    request["desired"]["pi-v1"] = json!({"hidden":true});
    assert_eq!(
        report(&request),
        json!({"action":"consumer_conflict","consumers":["codex-v1"]})
    );
    request["desired"]["pi-v1"] = json!(paths[1]);
    for file in ["SKILL.md", "run.sh"] {
        let path = second.join(file);
        let bytes = fs::read(&path).unwrap();
        fs::write(
            &path,
            [bytes.as_slice(), b"# changed SECRET_MARKER\n"].concat(),
        )
        .unwrap();
        assert_eq!(
            report(&request),
            json!({"action":"consumer_conflict","consumers":both})
        );
        fs::write(path, bytes).unwrap();
    }

    let mut missing = request.clone();
    missing["desired"].as_object_mut().unwrap().remove("pi-v1");
    super::rejected(call(&missing));
    fs::remove_file(second.join("run.sh")).unwrap();
    symlink(first.join("run.sh"), second.join("run.sh")).unwrap();
    super::rejected(call(&request));
    assert!(
        fs::symlink_metadata(second.join("run.sh"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        fs::read_link(second.join("run.sh")).unwrap(),
        first.join("run.sh")
    );
    fs::remove_file(second.join("run.sh")).unwrap();
    fs::write(second.join("run.sh"), &script).unwrap();
    fs::set_permissions(second.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    let stale = String::from_utf8(guide.clone())
        .unwrap()
        .replace("name: kaji-review", "name: stale-review");
    fs::write(second.join("SKILL.md"), &stale).unwrap();
    super::rejected(call(&request));
    assert_eq!(fs::read_to_string(second.join("SKILL.md")).unwrap(), stale);
    fs::write(second.join("SKILL.md"), &guide).unwrap();
    for dir in [&first, &second] {
        assert_eq!(fs::read(dir.join("SKILL.md")).unwrap(), guide);
        assert_eq!(fs::read_to_string(dir.join("run.sh")).unwrap(), script);
        assert_eq!(
            fs::metadata(dir.join("run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    }
    assert!(!marker.exists());
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 3);
}
