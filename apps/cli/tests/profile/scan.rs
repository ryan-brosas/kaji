use super::*;

fn scan(dir: &Path, request: &str) -> Output {
    // A blocking FIFO open must fail the test without hanging the suite.
    let mut cli = Command::new("timeout");
    cli.args([
        "-s",
        "KILL",
        "5",
        env!("CARGO_BIN_EXE_kaji"),
        "profile",
        "scan",
    ]);
    invoke(dir, &mut cli, request.as_bytes())
}

#[test]
fn both_scopes_match_inventory_and_resolution_without_writes_or_launches() {
    let local =
        r#"{"mcpServers":{"kaji":{"command":"/bin/sh","args":["-c","touch SECRET_MARKER"]}}}"#;
    for (dialect, user, project) in [
        (
            "pi-v1",
            local,
            r#"{"mcpServers":{"kaji":{"enabled":false}}}"#,
        ),
        ("claude-code-v1", "{}", local),
        (
            "codex-v1",
            "[mcp_servers.kaji]\ncommand='SECRET_MARKER'\nenabled=false",
            "",
        ),
        (
            "opencode-v2",
            "{}",
            r#"{/* SECRET_MARKER */"mcp":{"servers":{"kaji":{"type":"local","command":["kaji"],}}}}"#,
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir(dir.join("project")).unwrap();
        let name = "SECRET_MARKER.conf";
        fs::write(dir.join(name), user).unwrap();
        fs::write(dir.join("project/config"), project).unwrap();
        let request = json!({"dialect":dialect,"user_path":name,"project_path":"project/config"});
        let actual = success(scan(dir, &request.to_string()));
        let inline = json!({"dialect":dialect,"user":user,"project":project});
        let mut expected = report("inventory", inline.clone());
        let resolution = report("resolve", inline);
        expected["source"] = resolution["source"].clone();
        expected["declaration"] = resolution["declaration"].clone();
        assert_eq!(actual, expected);
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), user);
        assert_eq!(
            fs::read_to_string(dir.join("project/config")).unwrap(),
            project
        );
        assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
        assert_eq!(fs::read_dir(dir.join("project")).unwrap().count(), 1);
    }
}

#[test]
fn omitted_scope_is_incomplete_but_unreadable_or_invalid_files_fail_the_whole_scan() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(
        dir.join("user"),
        r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER"}}}"#,
    )
    .unwrap();
    let mut request = json!({"dialect":"pi-v1","user_path":"user"});
    assert_eq!(
        success(scan(dir, &request.to_string())),
        json!({
            "dialect":"pi-v1","user":{"entries":1,"disabled":0,"kaji":"declared"},
            "project":null,"source":"incomplete","declaration":null,"name_conflict":false
        })
    );
    request["project_path"] = json!(PRIVATE);
    let raw = request.to_string();
    rejected(scan(dir, &raw));
    for invalid in [
        br#"{"SECRET_MARKER":"#.as_slice(),
        b"{\"SECRET_MARKER\":\"\xff\"}",
    ] {
        fs::write(dir.join(PRIVATE), invalid).unwrap();
        rejected(scan(dir, &raw));
        assert_eq!(fs::read(dir.join(PRIVATE)).unwrap(), invalid);
    }
}

#[test]
fn request_requires_paths_and_rejects_mixed_or_duplicate_fields() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("config"), "{}").unwrap();
    for raw in [
        r#"{"dialect":"pi-v1"}"#,
        r#"{"dialect":"pi-v1","user_path":"config","project":"{}"}"#,
        r#"{"dialect":"pi-v1","user_path":"config","project_path":null}"#,
        r#"{"dialect":"pi-v1","user_path":"config","user\u005fpath":"config"}"#,
        r#"{"dialect":"pi-v1","user_path":"config","extra":"SECRET_MARKER"}"#,
    ] {
        rejected(scan(tmp.path(), raw));
    }
}

#[test]
fn byte_limit_counts_both_raw_documents_before_json_escaping() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let request = r#"{"dialect":"pi-v1","user_path":"a","project_path":"b"}"#;
    let mut doc = r#"{"secret":"é"}"#.as_bytes().to_vec();
    doc.resize(128 * 1024, b' ');
    fs::write(dir.join("a"), &doc).unwrap();
    fs::write(dir.join("b"), &doc).unwrap();
    assert_eq!(success(scan(dir, request))["source"], "absent");
    doc.push(b' ');
    fs::write(dir.join("b"), &doc).unwrap();
    rejected(scan(dir, request));
}

#[test]
fn paths_cannot_traverse_parents_follow_links_alias_scopes_or_open_special_files() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("root");
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(tmp.path().join("outside"), "{}").unwrap();
    fs::write(dir.join("sub/config"), "{}").unwrap();
    symlink("sub/config", dir.join("file_link")).unwrap();
    symlink("sub", dir.join("dir_link")).unwrap();
    fs::write(dir.join("other"), "{}").unwrap();
    fs::hard_link(dir.join("other"), dir.join("hard_link")).unwrap();
    assert!(
        Command::new("mkfifo")
            .env_clear()
            .arg(dir.join("pipe"))
            .status()
            .unwrap()
            .success()
    );
    let absolute = dir.join("sub/config");
    let project = r#"{"dialect":"pi-v1","project_path":"sub/config"}"#;
    assert_eq!(success(scan(&dir, project))["source"], "incomplete");
    for path in [
        "",
        "./sub/config",
        "sub//config",
        "sub/./config",
        "sub/config/",
        "sub/config\n",
        "../outside",
        "sub/../sub/config",
        absolute.to_str().unwrap(),
        "sub",
        "file_link",
        "dir_link/config",
        "hard_link",
        "pipe",
    ] {
        let request = json!({"dialect":"pi-v1","project_path":path});
        rejected(scan(&dir, &request.to_string()));
    }
    for alias in ["sub/config", "./sub/config"] {
        let request = json!({"dialect":"pi-v1","user_path":"sub/config","project_path":alias});
        rejected(scan(&dir, &request.to_string()));
    }
}
