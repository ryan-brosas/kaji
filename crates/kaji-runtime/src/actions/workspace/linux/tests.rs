use super::*;
use std::{
    fs,
    os::unix::{fs::symlink, net::UnixListener},
};

fn workspace() -> (tempfile::TempDir, Local) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    let local = Local::open(dir.path(), vec!["src".into()]).unwrap();
    (dir, local)
}

#[test]
fn rejects_unsupported_filesystems_and_missing_confinement() {
    assert!(matches!(
        Local::open(Path::new("/proc"), vec!["version".into()]),
        Err(Fault::Unsupported)
    ));
    assert_eq!(resolve_error(Errno::NOSYS), Fault::Unsupported);
    assert_eq!(resolve_error(Errno::INVAL), Fault::Unsupported);
}

#[test]
fn discovery_and_explicit_reads_share_scopes_and_policy() {
    let (dir, local) = workspace();
    let cancel = CancellationToken::new();
    let mut remaining = 100;
    let denied = [
        "src/.env",
        "src/target/out",
        "src/state.sqlite3-wal",
        "src/private/name",
        "src/id_rsa",
        "src/secret.json",
        "src-other/readme",
    ];
    for name in denied {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "sentinel").unwrap();
        assert_eq!(
            local.source(name, &mut remaining, &cancel),
            Err(Fault::Denied)
        );
    }
    for name in ["src/z", "src/a"] {
        fs::write(dir.path().join(name), "ok").unwrap();
    }
    for name in ["src/../src/a", "/src/a", "src//a", "src/./a", "src/a/"] {
        assert_eq!(
            local.source(name, &mut remaining, &cancel),
            Err(Fault::Denied)
        );
    }
    assert_eq!(remaining, 100);
    assert_eq!(
        local.files(&cancel).unwrap(),
        (vec!["src/a".into(), "src/z".into()], true)
    );
    let single = Local::open(dir.path(), vec!["src/a".into()]).unwrap();
    assert_eq!(single.files(&cancel).unwrap(), (vec!["src/a".into()], true));
    assert_eq!(
        single.source("src/z", &mut remaining, &cancel),
        Err(Fault::Denied)
    );
}

#[test]
fn existing_and_missing_file_grants_never_expand_to_directories() {
    let (dir, _) = workspace();
    let cancel = CancellationToken::new();
    let file = dir.path().join("src/file");
    let later = dir.path().join("src/later");
    fs::write(&file, "ok").unwrap();
    let local = Local::open(dir.path(), vec!["src/file".into(), "src/later".into()]).unwrap();
    fs::write(&later, "ok").unwrap();
    let mut remaining = 4;
    for name in ["src/file", "src/later"] {
        assert_eq!(
            local.source(name, &mut remaining, &cancel).unwrap().text,
            "ok"
        );
        let path = dir.path().join(name);
        fs::rename(&path, path.with_extension("old")).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("other"), "unrelated").unwrap();
        assert_eq!(
            local.source(&format!("{name}/other"), &mut 64, &cancel),
            Err(Fault::Denied)
        );
    }
    assert_eq!(local.files(&cancel).unwrap(), (Vec::new(), true));
}

#[test]
fn directory_grant_cannot_be_reused_for_a_replacement_file() {
    let (dir, local) = workspace();
    let cancel = CancellationToken::new();
    let path = dir.path().join("src");
    fs::rename(&path, dir.path().join("old")).unwrap();
    fs::write(path, "unrelated").unwrap();
    assert_eq!(local.files(&cancel).unwrap(), (Vec::new(), true));
    assert_eq!(local.source("src", &mut 64, &cancel), Err(Fault::Denied));
}

#[test]
fn binary_file_with_valid_utf8_is_charged_and_withheld() {
    let (dir, local) = workspace();
    let cancel = CancellationToken::new();
    let binary = b"valid utf8\0binary";
    fs::write(dir.path().join("src/data"), binary).unwrap();
    let mut remaining = binary.len();
    assert_eq!(
        local.source("src/data", &mut remaining, &cancel),
        Err(Fault::Unsupported)
    );
    assert_eq!(remaining, 0);
}

#[test]
fn special_files_and_both_hard_link_names_are_withheld() {
    let (dir, local) = workspace();
    let cancel = CancellationToken::new();
    let src = dir.path().join("src");
    rustix::fs::mkfifoat(CWD, src.join("pipe"), Mode::RUSR).unwrap();
    let _socket = UnixListener::bind(src.join("socket")).unwrap();
    fs::write(src.join("original"), "text").unwrap();
    fs::hard_link(src.join("original"), src.join("alias")).unwrap();
    symlink("original", src.join("link")).unwrap();
    for name in ["pipe", "socket", "original", "alias", "link"] {
        assert_eq!(
            local.source(&format!("src/{name}"), &mut 100, &cancel),
            Err(Fault::Denied)
        );
    }
    assert_eq!(local.files(&cancel).unwrap(), (Vec::new(), true));
}

#[test]
fn rechecking_a_held_file_rejects_a_swapped_ancestor() {
    let (dir, local) = workspace();
    let src = dir.path().join("src");
    let moved = dir.path().join("moved");
    fs::write(src.join("a"), "ok").unwrap();
    let held = local.resolve("src/a", OFlags::PATH).unwrap();
    let original = identity(&held.metadata().unwrap());
    fs::rename(&src, &moved).unwrap();
    symlink(&moved, &src).unwrap();
    assert_eq!(local.recheck("src/a", &held, original), Err(Fault::Stale));
    assert_eq!(
        local.source("src/a", &mut 100, &CancellationToken::new()),
        Err(Fault::Denied)
    );
}

#[test]
fn revisions_bind_content_and_identity_and_charge_the_entire_file() {
    let (dir, local) = workspace();
    let cancel = CancellationToken::new();
    let path = dir.path().join("src/a");
    let temp = dir.path().join("replacement");
    let mut remaining = 12;
    fs::write(&path, "abcd").unwrap();
    let first = local.source("src/a", &mut remaining, &cancel).unwrap();
    assert_eq!(first.text, "abcd");
    fs::write(&temp, "abcd").unwrap();
    fs::rename(temp, &path).unwrap();
    let second = local.source("src/a", &mut remaining, &cancel).unwrap();
    assert_ne!(first.revision, second.revision);
    fs::write(&path, "abcE").unwrap();
    let third = local.source("src/a", &mut remaining, &cancel).unwrap();
    assert_ne!(second.revision, third.revision);
    assert_eq!(remaining, 0);
    assert_eq!(
        local.source("src/a", &mut remaining, &cancel),
        Err(Fault::Limit)
    );
}

#[test]
fn cancelled_and_oversized_requests_do_not_read_and_invalid_utf8_is_charged() {
    let (dir, local) = workspace();
    let cancel = CancellationToken::new();
    let path = dir.path().join("src/a");
    let mut remaining = MAX_FILE + 1;
    File::create(&path)
        .unwrap()
        .set_len(remaining as u64)
        .unwrap();
    assert_eq!(
        local.source("src/a", &mut remaining, &cancel),
        Err(Fault::Limit)
    );
    fs::write(path, [0xff]).unwrap();
    assert_eq!(
        local.source("src/a", &mut remaining, &cancel),
        Err(Fault::Unsupported)
    );
    cancel.cancel();
    assert_eq!(local.files(&cancel), Err(Fault::Cancelled));
    assert_eq!(
        local.source("src/a", &mut remaining, &cancel),
        Err(Fault::Cancelled)
    );
    assert_eq!(remaining, MAX_FILE);
}

#[test]
fn depth_and_rejected_entries_can_make_an_empty_walk_partial() {
    let (dir, local) = workspace();
    let cancel = CancellationToken::new();
    fs::write(dir.path().join("src/.hidden"), "").unwrap();
    assert_eq!(local.scan(&cancel, 1).unwrap(), (Vec::new(), false));
    fs::create_dir_all(
        dir.path()
            .join("src/a/".to_owned() + &"b/".repeat(MAX_DEPTH)),
    )
    .unwrap();
    assert_eq!(local.files(&cancel).unwrap(), (Vec::new(), false));
}

#[test]
fn refuses_the_proc_mount_at_resolution() {
    // Only resolve the mountpoint. No proc contents are opened for reading.
    let mut local = workspace().1;
    local.root = File::open("/").unwrap();
    assert_eq!(
        local.resolve_fd("proc", OFlags::PATH).unwrap_err(),
        Errno::XDEV
    );
}

#[test]
fn exact_grants_match_confined_walk_across_replacements() {
    let (root, _) = workspace();
    let local = Local::open(
        root.path(),
        vec!["src/b".into(), "src/a".into(), "src/b".into()],
    )
    .unwrap();
    let cancel = CancellationToken::new();
    let compare = || assert_eq!(local.files(&cancel), local.scan(&cancel, MAX_ENTRIES));
    compare();
    let a = root.path().join("src/a");
    let b = root.path().join("src/b");
    fs::write(&a, "one").unwrap();
    fs::write(&b, "two").unwrap();
    compare();
    fs::rename(&a, root.path().join("old")).unwrap();
    symlink("../old", &a).unwrap();
    fs::hard_link(&b, root.path().join("alias")).unwrap();
    compare();
    assert_eq!(local.files(&cancel).unwrap(), (Vec::new(), true));
    cancel.cancel();
    assert_eq!(local.files(&cancel), Err(Fault::Cancelled));
}
