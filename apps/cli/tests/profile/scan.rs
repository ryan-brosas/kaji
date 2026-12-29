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
fn opencode_layers_match_inline_resolution_without_writes_or_launches() {
    let enabled = r#"{/* SECRET_MARKER */"mcp":{"servers":{"kaji":{"type":"local","command":["/bin/sh","-c","touch SECRET_MARKER",],},},},}"#;
    let disabled = r#"{"mcp":{"servers":{"kaji":{"type":"remote","url":"https://example.invalid/SECRET_MARKER","disabled":true}}}}"#;
    let other = r#"{"mcp":{"servers":{"other":{"type":"local","command":["SECRET_MARKER"]}}}}"#;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("nested")).unwrap();
    let files = [
        ("SECRET_MARKER-user.jsonc", disabled),
        ("direct.jsonc", enabled),
        ("nested/directory.jsonc", disabled),
        ("managed-first.jsonc", enabled),
        ("managed-last.jsonc", disabled),
        ("managed-other.jsonc", other),
    ];
    for (path, text) in files {
        fs::write(dir.join(path), text).unwrap();
    }
    let paths = json!({"user":["SECRET_MARKER-user.jsonc"],"direct":["direct.jsonc"],
        "directories":["nested/directory.jsonc"],
        "managed":["managed-first.jsonc","managed-last.jsonc","managed-other.jsonc"]});
    let layers = json!({"user":[disabled],"direct":[enabled],"directories":[disabled],
        "managed":[enabled,disabled,other]});
    let request = json!({"dialect":"opencode-v2","layer_paths":paths});
    let actual = success(scan(dir, &request.to_string()));
    let inline = json!({"dialect":"opencode-v2","layers":layers});
    assert_eq!(actual, report("resolve", inline));
    assert_eq!(actual["source"], "managed");
    assert_eq!(actual["index"], 1);
    assert_eq!(actual["declaration"], "disabled");
    for (path, text) in files {
        assert_eq!(fs::read_to_string(dir.join(path)).unwrap(), text);
    }
    assert_eq!(fs::read_dir(dir).unwrap().count(), 7);
    assert_eq!(fs::read_dir(dir.join("nested")).unwrap().count(), 1);
}

#[test]
fn opencode_layer_paths_require_all_groups_and_one_to_32_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let groups = ["user", "direct", "directories", "managed"];
    let mut paths = json!({"user":[],"direct":[],"directories":[],"managed":[]});
    for i in 0..32 {
        let path = format!("layer-{i}.jsonc");
        fs::write(dir.join(&path), "{}").unwrap();
        paths[groups[i / 8]]
            .as_array_mut()
            .unwrap()
            .push(json!(path));
    }
    let request = json!({"dialect":"opencode-v2","layer_paths":paths.clone()});
    let out = success(scan(dir, &request.to_string()));
    assert_eq!(out["source"], "absent");
    for bad in [
        json!({"dialect":"pi-v1","layer_paths":paths}),
        json!({"dialect":"opencode-v2","layer_paths":paths,"user_path":"layer-0.jsonc"}),
    ] {
        rejected(scan(dir, &bad.to_string()));
    }
    for group in groups {
        assert_eq!(out["layers"][group].as_array().unwrap().len(), 8);
        let mut missing = paths.clone();
        missing.as_object_mut().unwrap().remove(group);
        let request = json!({"dialect":"opencode-v2","layer_paths":missing});
        rejected(scan(dir, &request.to_string()));
    }
    let one = json!({"dialect":"opencode-v2","layer_paths":{
        "user":["layer-0.jsonc"],"direct":[],"directories":[],"managed":[]}});
    assert_eq!(success(scan(dir, &one.to_string()))["source"], "absent");
    let zero = json!({"dialect":"opencode-v2","layer_paths":{
        "user":[],"direct":[],"directories":[],"managed":[]}});
    rejected(scan(dir, &zero.to_string()));
    fs::write(dir.join("layer-32.jsonc"), "{}").unwrap();
    paths["managed"]
        .as_array_mut()
        .unwrap()
        .push(json!("layer-32.jsonc"));
    let request = json!({"dialect":"opencode-v2","layer_paths":paths});
    rejected(scan(dir, &request.to_string()));
}

#[test]
fn opencode_layer_paths_reject_cross_layer_aliases_and_non_staged_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir(&root).unwrap();
    fs::write(tmp.path().join("outside"), "{}").unwrap();
    for name in ["a", "b", "c"] {
        fs::write(root.join(name), "{}").unwrap();
    }
    let mut request = json!({"dialect":"opencode-v2","layer_paths":{
        "user":["a"],"direct":["b"],"directories":["c"],"managed":["a"]}});
    rejected(scan(&root, &request.to_string()));
    fs::hard_link(root.join("a"), root.join("alias")).unwrap();
    request["layer_paths"]["managed"] = json!(["alias"]);
    rejected(scan(&root, &request.to_string()));

    let absolute = root.join("b");
    for path in ["../outside", "./b", absolute.to_str().unwrap()] {
        let request = json!({"dialect":"opencode-v2","layer_paths":{
            "user":[path],"direct":[],"directories":[],"managed":[]}});
        rejected(scan(&root, &request.to_string()));
    }
}

#[test]
fn opencode_layer_paths_share_one_raw_byte_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut doc = r#"{"unused":"é"}"#.as_bytes().to_vec();
    doc.resize(64 * 1024, b' ');
    for name in ["a", "b", "c", "d"] {
        fs::write(dir.join(name), &doc).unwrap();
    }
    let request = json!({"dialect":"opencode-v2","layer_paths":{
        "user":["a"],"direct":["b"],"directories":["c"],"managed":["d"]}});
    let raw = request.to_string();
    assert_eq!(success(scan(dir, &raw))["source"], "absent");
    doc.push(b' ');
    fs::write(dir.join("d"), &doc).unwrap();
    rejected(scan(dir, &raw));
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
