use super::*;

fn skill(root: &Path, name: &str, user_only: bool, body: &str) {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: Test skill.\ndisable-model-invocation: {user_only}\n---\n{body}"
        ),
    )
    .unwrap();
}

fn client(root: &Path) -> Client {
    Client::start(
        Command::new(env!("CARGO_BIN_EXE_kaji"))
            .env_clear()
            .current_dir(root)
            .args(["mcp", "skills", "--root", "local"])
            .arg(root),
    )
}

#[test]
fn prompts_expose_only_public_pinned_content_without_tools_or_authority_spoofing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("skills");
    let original = "Original public instructions.\n";
    let changed = "Changed public instructions.\n";
    skill(&root, "public", false, original);
    skill(&root, "private", true, "UNGRANTED private instructions.\n");

    let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .current_dir(dir.path())
        .args(["skills", "list", "--root", "local"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert!(!String::from_utf8_lossy(&output.stdout).contains("UNGRANTED"));
    let catalog: Value = serde_json::from_slice(&output.stdout).unwrap();
    let rows = catalog["skills"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let name = |id: &str| {
        let row = rows.iter().find(|row| row["id"] == id).unwrap();
        format!("{id}@{}", row["digest"].as_str().unwrap())
    };
    let public = name("local/public");
    let private = name("local/private");

    let mut c = client(&root);
    let hello = c.request(
        "initialize",
        json!({
            "protocolVersion":"2025-06-18", "capabilities":{},
            "clientInfo":{"name":"operator","version":"1","user_only":true}
        }),
    );
    assert_eq!(hello["result"]["capabilities"], json!({"prompts":{}}));
    c.send("{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n");
    let list = c.request("prompts/list", json!({}));
    let prompts = list["result"]["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["name"], public);
    assert_eq!(prompts[0]["description"], "Test skill.");
    assert_eq!(prompts[0]["arguments"], json!([]));
    let get = |c: &mut Client, name: &str| c.request("prompts/get", json!({"name":name}));
    assert_eq!(
        get(&mut c, &public)["result"]["messages"],
        json!([{"role":"user","content":{"type":"text","text":original}}])
    );
    for params in [
        json!({"name":private}),
        json!({"name":private,"arguments":{"user_only":true,"operator":true}}),
        json!({"name":public,"arguments":{"operator":true}}),
        json!({"name":format!("local/public@{}", "0".repeat(64))}),
    ] {
        assert_eq!(c.request("prompts/get", params)["error"]["code"], -32602);
    }
    for (method, params) in [
        ("tools/list", json!({})),
        ("tools/call", json!({"name":public,"arguments":{}})),
    ] {
        assert_eq!(c.request(method, params)["error"]["code"], -32601);
    }

    skill(&root, "public", false, changed);
    assert_eq!(
        get(&mut c, &public)["result"]["messages"][0]["content"]["text"],
        original
    );
    c.close();
    let mut fresh = client(&root);
    fresh.ready();
    assert_eq!(get(&mut fresh, &public)["error"]["code"], -32602);
    let listing = fresh.request("prompts/list", json!({}));
    let fresh_name = listing["result"]["prompts"][0]["name"].as_str().unwrap();
    assert_ne!(fresh_name, public);
    assert_eq!(
        get(&mut fresh, fresh_name)["result"]["messages"][0]["content"]["text"],
        changed
    );
    fresh.close();
}
