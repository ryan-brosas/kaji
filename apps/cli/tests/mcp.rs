#![cfg(all(feature = "inspect", target_os = "linux"))]

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::fs::symlink,
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};
use tempfile::TempDir;

#[cfg(feature = "profiles")]
#[path = "mcp/skills.rs"]
mod skills;

#[cfg(feature = "profiles")]
#[path = "mcp/registration.rs"]
mod registration;

const SOURCE: &str = r#"{
    let hit = kaji.grep("target").await?;
    Ok(kaji.read(hit, 1).await?)
}"#;

fn fixture() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (file, text) in [
        ("review.kaji", SOURCE),
        ("one", "target first"),
        ("two", "target second"),
        ("other", "target UNGRANTED"),
    ] {
        fs::write(dir.path().join(file), text).unwrap();
    }
    dir
}

fn command(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kaji"));
    cmd.env_clear()
        .current_dir(root)
        .args(["mcp", "serve", "review.kaji"]);
    cmd
}

struct Client {
    child: Child,
    output: BufReader<ChildStdout>,
    id: usize,
}

impl Client {
    fn open(root: &Path, file: &str) -> Self {
        Self::start(command(root).args(["--file", file]))
    }

    fn start(cmd: &mut Command) -> Self {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            output,
            id: 0,
        }
    }

    fn send(&mut self, frame: &str) {
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(frame.as_bytes())
            .unwrap();
    }

    fn read(&mut self) -> Value {
        let mut line = String::new();
        let len = self.output.read_line(&mut line).unwrap();
        assert!((1..=65536).contains(&len) && line.ends_with('\n'));
        assert!(!line.contains("UNGRANTED"));
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["jsonrpc"], "2.0");
        reply
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let request = json!({"jsonrpc":"2.0", "id":self.id, "method":method, "params":params});
        self.send(&format!("{request}\n"));
        let reply = self.read();
        assert_eq!(reply["id"], self.id);
        reply
    }

    fn initialize(&mut self, version: &str) -> Value {
        self.request("initialize", json!({
            "protocolVersion":version, "clientInfo":{"name":"test","version":"1"}, "capabilities":{}
        }))
    }

    fn ready(&mut self) {
        let hello = self.initialize("2025-06-18");
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
        self.send("{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n");
    }

    fn call(&mut self) -> Value {
        let reply = self.request("tools/call", json!({"name":"evidence_read","arguments":{}}));
        let result = &reply["result"];
        let fallback: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(fallback, result["structuredContent"]);
        assert_eq!(result["isError"], fallback.get("error").is_some());
        fallback
    }

    fn close(mut self) {
        drop(self.child.stdin.take());
        assert!(self.output.fill_buf().unwrap().is_empty());
        let output = self.child.wait_with_output().unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{output:?}"
        );
    }
}

#[test]
fn negotiates_before_discovery_and_ignores_notifications() {
    let dir = fixture();
    let mut client = Client::open(dir.path(), "one");
    client.send(
        r#"{"jsonrpc":"2.0","id":1,"method":"ping","method":"initialize"}
"#,
    );
    assert_eq!(client.read()["error"]["code"], -32600);
    client.send("broken\n[]\n");
    assert_eq!(client.read()["error"]["code"], -32700);
    assert_eq!(client.read()["error"]["code"], -32600);
    assert_eq!(
        client.request("initialize", json!({}))["error"]["code"],
        -32602
    );
    assert_eq!(
        client.request("tools/list", json!({}))["error"]["code"],
        -32002
    );
    let hello = client.initialize("unsupported");
    assert_eq!(hello["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(hello["result"]["capabilities"], json!({"tools":{}}));
    assert_eq!(
        client.request("tools/call", json!({"name":"evidence_read"}))["error"]["code"],
        -32002
    );
    client.send(
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","method":"tools/call","params":{"name":"evidence_read"}}
{"jsonrpc":"2.0","method":"ping","id":"ping"}
"#,
    );
    assert_eq!(
        client.read(),
        json!({"jsonrpc":"2.0","id":"ping","result":{}})
    );
    assert_eq!(client.initialize("2025-11-25")["error"]["code"], -32600);
    assert_eq!(
        client.request("resources/read", json!({}))["error"]["code"],
        -32601
    );
    let list = client.request("tools/list", json!({}));
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "evidence_read");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(tools[0]["inputSchema"]["additionalProperties"], false);
    client.close();
}

#[test]
fn simultaneous_bindings_isolate_evidence_even_with_a_guessed_or_replayed_handle() {
    let dir = fixture();
    let mut a = Client::open(dir.path(), "one");
    let mut b = Client::open(dir.path(), "two");
    a.ready();
    b.ready();
    let first = a.call();
    assert_eq!(first["result"]["text"], "target first");
    assert_eq!(first["calls"], 2);
    assert!(first.get("evidence").is_none());
    let handle = &first["result"]["items"][0]["handle"];
    assert!(handle.is_string());
    for params in [
        json!({"name":"evidence_read", "arguments":{"handle":handle}}),
        json!({"name":"evidence_read", "arguments":{"grant":"one"}}),
        json!({"name":"evidence_read", "files":["one"]}),
        json!({"name":"evidence_read", "arguments":{"source":"{ Ok(123) }"}}),
        json!({"name":"evidence_read", "_meta":{"workspace":"one"}}),
        json!({"name":"workflow_start"}),
    ] {
        assert_eq!(b.request("tools/call", params)["error"]["code"], -32602);
    }
    let second = b.call();
    assert_eq!(second["result"]["text"], "target second");
    assert_eq!(second["result"]["items"][0]["path"], "two");
    a.close();
    b.close();
}

#[test]
fn changed_grants_or_replaced_program_revoke_all_future_reads() {
    for path in ["one", "review.kaji"] {
        let dir = fixture();
        let mut client = Client::open(dir.path(), "one");
        client.ready();
        assert_eq!(client.call()["result"]["text"], "target first");
        let file = dir.path().join(path);
        let original = fs::read(&file).unwrap();
        if path == "one" {
            fs::remove_file(&file).unwrap();
        } else {
            let next = dir.path().join("next");
            fs::write(&next, &original).unwrap();
            fs::rename(next, &file).unwrap();
        }
        assert_eq!(client.call()["error"], "scope_revoked");
        fs::write(&file, original).unwrap();
        assert_eq!(client.call()["error"], "scope_revoked");
        assert_eq!(
            client.request("tools/list", json!({}))["result"]["tools"],
            json!([])
        );
        client.close();
    }
}

#[test]
fn listing_a_single_tool_observes_revocation_before_the_first_call() {
    for path in ["one", "review.kaji"] {
        let dir = fixture();
        let mut client = Client::open(dir.path(), "one");
        client.ready();
        let list = |c: &mut Client| c.request("tools/list", json!({}))["result"]["tools"].clone();
        assert_eq!(list(&mut client)[0]["name"], "evidence_read");
        let bound = dir.path().join(path);
        let moved = dir.path().join("hidden");
        fs::rename(&bound, &moved).unwrap();
        assert_eq!(list(&mut client), json!([]));
        fs::rename(&moved, &bound).unwrap();
        assert_eq!(list(&mut client), json!([]));
        assert_eq!(client.call()["error"], "scope_revoked");
        client.close();

        let mut fresh = Client::open(dir.path(), "one");
        fresh.ready();
        assert_eq!(fresh.call()["result"]["text"], "target first");
        fresh.close();
    }
}

#[test]
fn rejects_bad_bindings_before_protocol_startup() {
    let dir = fixture();
    let root = dir.path();
    symlink("other", root.join("alias")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    for (args, code) in [
        (vec![], 2),
        (vec!["--file", "../one"], 2),
        (vec!["--file", "one", "--file", "one"], 2),
        (vec!["--file", "alias"], 1),
        (vec!["--file", "absent"], 1),
        (vec!["--file", "src"], 1),
    ] {
        let out = command(root).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(code));
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("UNGRANTED"));
    }
    fs::write(root.join("review.kaji"), "invalid UNGRANTED").unwrap();
    let out = command(root).args(["--file", "one"]).output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&out.stderr).contains("UNGRANTED"));
}

#[test]
fn bounds_frame_response_and_per_connection_calls() {
    let dir = fixture();
    let mut client = Client::open(dir.path(), "one");
    client.send(&"x".repeat(16385));
    assert_eq!(client.read()["error"]["code"], -32600);
    client.close();

    fs::write(
        dir.path().join("one"),
        format!("target{}", "\u{1}".repeat(7000)),
    )
    .unwrap();
    let mut client = Client::open(dir.path(), "one");
    client.ready();
    assert_eq!(client.call()["error"], "response_too_large");
    client.close();

    fs::write(dir.path().join("review.kaji"), "{ Ok(42) }").unwrap();
    let mut client = Client::open(dir.path(), "two");
    client.ready();
    for _ in 0..16 {
        assert_eq!(client.call()["result"], 42);
    }
    assert_eq!(client.call()["error"], "budget_exhausted");
    client.close();
}

fn profile(root: &Path, manifest: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kaji"));
    cmd.env_clear()
        .current_dir(root)
        .args(["mcp", "profile"])
        .arg(manifest)
        .args(["--file", "one"]);
    cmd
}

fn publish(path: &Path, generation: u64, tools: Value) {
    use std::os::unix::fs::PermissionsExt;
    let next = path.with_extension("next");
    fs::set_permissions(path.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        &next,
        json!({"generation":generation,"tools":tools}).to_string(),
    )
    .unwrap();
    fs::set_permissions(&next, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(next, path).unwrap();
}

fn entry() -> Value {
    json!({"name":"check","description":"Look for a test","prompt":"Find the test","source":SOURCE})
}

#[test]
fn codex_thread_metadata_is_ignored_only_for_tool_calls() {
    let work = fixture();
    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("profile.json");
    let mut tool = entry();
    tool["source"] = json!("{ Ok(42) }");
    publish(&path, 1, json!([tool]));
    let mut c = Client::start(&mut profile(work.path(), &path));
    c.ready();

    let list = c.request("tools/list", json!({"_meta":{"progressToken":0}}));
    assert_eq!(list["result"]["tools"][0]["name"], "check_v1");
    let baseline = c.request("tools/call", json!({"name":"check_v1","arguments":{}}));
    let expected = &baseline["result"];
    assert_eq!(expected["structuredContent"]["result"], 42);
    assert_eq!(expected["isError"], false);
    let thread = "THREAD_PRIVATE-83:AZaz09._";
    let max_thread = "Z".repeat(128);
    for meta in [
        json!({"threadId":thread,"progressToken":1}),
        json!({"threadId":"a"}),
        json!({"threadId":max_thread,"progressToken":""}),
        json!({"threadId":thread,"progressToken":-1}),
        json!({"progressToken":"token with space"}),
        json!({}),
    ] {
        let reply = c.request(
            "tools/call",
            json!({"name":"check_v1","arguments":{},"_meta":meta}),
        );
        assert_eq!(&reply["result"], expected);
        assert_eq!(reply.as_object().unwrap().len(), 3);
        assert!(!reply.to_string().contains(thread));
        assert!(!reply.to_string().contains(&max_thread));
    }

    for bad in [
        json!(""),
        json!("Z".repeat(129)),
        json!(null),
        json!(42),
        json!(true),
        json!([]),
        json!("bad/thread"),
        json!("bad thread"),
        json!("bad\nthread"),
        json!("é"),
    ] {
        let reply = c.request(
            "tools/call",
            json!({"name":"check_v1","arguments":{},"_meta":{"threadId":bad}}),
        );
        assert_eq!(
            reply["error"],
            json!({"code":-32602,"message":"Invalid params"})
        );
        assert_eq!(reply.as_object().unwrap().len(), 3);
    }

    for (method, params) in [
        (
            "tools/call",
            json!({"name":"check_v1","arguments":{"path":"two"},
            "_meta":{"threadId":thread,"progressToken":2}}),
        ),
        ("tools/call", json!({"name":"check_v1","threadId":thread})),
        (
            "tools/call",
            json!({"name":"check_v1","_meta":{"threadId":thread,"other":"private"}}),
        ),
        (
            "tools/call",
            json!({"name":"check_v1","_meta":{"threadId":thread,"progressToken":null}}),
        ),
        ("tools/list", json!({"_meta":{"threadId":thread}})),
        ("prompts/list", json!({"_meta":{"threadId":thread}})),
        ("ping", json!({"_meta":{"threadId":thread}})),
    ] {
        let reply = c.request(method, params);
        assert_eq!(
            reply["error"],
            json!({"code":-32602,"message":"Invalid params"})
        );
        assert!(!reply.to_string().contains(thread));
    }
    c.close();
}

#[test]
fn replacement_publishes_prompts_and_tools_as_one_generation() {
    let work = fixture();
    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("profile.json");
    publish(&path, 1, json!([entry()]));
    let mut c = Client::start(&mut profile(work.path(), &path));
    assert_eq!(
        c.request("prompts/list", json!({}))["error"]["code"],
        -32002
    );
    c.ready();
    assert_eq!(
        c.request("tools/list", json!({}))["result"]["tools"][0]["name"],
        "check_v1"
    );
    assert_eq!(
        c.request("prompts/list", json!({}))["result"]["prompts"][0]["name"],
        "check_v1"
    );
    let first = json!({"name":"check_v1"});
    assert_eq!(
        c.request("prompts/get", first.clone())["result"]["messages"][0]["content"]["text"],
        "Find the test"
    );
    assert!(
        c.request("tools/call", first.clone())["result"]
            .to_string()
            .contains("target first")
    );
    publish(&path, 2, json!([]));
    assert_eq!(
        c.request("tools/list", json!({}))["result"]["tools"],
        json!([])
    );
    assert_eq!(
        c.request("prompts/list", json!({}))["result"]["prompts"],
        json!([])
    );
    let mut next = entry();
    next["prompt"] = json!("Read only the approved file");
    publish(&path, 3, json!([next]));
    for method in ["tools/call", "prompts/get"] {
        assert_eq!(c.request(method, first.clone())["error"]["code"], -32602);
        assert_eq!(
            c.request(
                method,
                json!({"name":"check_v3","arguments":{"file":"two"}})
            )["error"]["code"],
            -32602
        );
    }
    let last = json!({"name":"check_v3","arguments":{}});
    assert_eq!(
        c.request("prompts/get", last.clone())["result"]["messages"][0]["content"]["text"],
        "Read only the approved file"
    );
    assert_eq!(c.request("tools/call", last)["result"]["isError"], false);
    c.close();
}

#[test]
fn rollback_deletion_malformed_publication_and_file_drift_revoke_the_pair() {
    let work = fixture();
    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("profile.json");
    for case in 0..5 {
        publish(&path, 2, json!([entry()]));
        let mut c = Client::start(&mut profile(work.path(), &path));
        c.ready();
        match case {
            0 => publish(&path, 1, json!([entry()])),
            1 => publish(&path, 2, json!([entry()])),
            2 => fs::remove_file(&path).unwrap(),
            3 => publish(&path, 3, json!([entry(),{"name":"bad"}])),
            _ => fs::write(work.path().join("one"), "drift").unwrap(),
        }
        assert_eq!(
            c.request("prompts/list", json!({}))["result"]["prompts"],
            json!([])
        );
        fs::write(work.path().join("one"), "target first").unwrap();
        publish(&path, 4, json!([entry()]));
        assert_eq!(
            c.request("tools/list", json!({}))["result"]["tools"],
            json!([])
        );
        assert_eq!(
            c.request("tools/call", json!({"name":"check_v4"}))["result"]["structuredContent"]["error"],
            "scope_revoked"
        );
        c.close();
    }
}

#[test]
fn registration_requires_private_valid_manifests_and_never_resets_the_budget() {
    use std::os::unix::fs::PermissionsExt;
    let work = fixture();
    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("profile.json");
    let mut bad = entry();
    bad["source"] = json!("{ broken }");
    let mut extra = entry();
    extra["files"] = json!(["two"]);
    for tools in [json!([entry(), entry()]), json!([bad]), json!([extra])] {
        publish(&path, 1, tools);
        assert!(
            !profile(work.path(), &path)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let internal = work.path().join("catalog.json");
    publish(&internal, 1, json!([entry()]));
    assert!(
        !profile(work.path(), &internal)
            .output()
            .unwrap()
            .status
            .success()
    );
    publish(&path, 1, json!([entry()]));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        !profile(work.path(), &path)
            .output()
            .unwrap()
            .status
            .success()
    );
    publish(&path, 1, json!([entry()]));
    let mut c = Client::start(&mut profile(work.path(), &path));
    c.ready();
    for _ in 0..16 {
        assert_eq!(
            c.request("tools/call", json!({"name":"unknown"}))["error"]["code"],
            -32602
        );
    }
    publish(&path, 2, json!([entry()]));
    assert_eq!(
        c.request("prompts/list", json!({}))["result"]["prompts"],
        json!([])
    );
    assert_eq!(
        c.request("tools/call", json!({"name":"check_v2"}))["result"]["structuredContent"]["error"],
        "budget_exhausted"
    );
    c.close();
}

#[test]
fn oversized_guest_output_costs_one_call_without_revoking_current_tools() {
    let work = fixture();
    let root = work.path();
    let source = r#"{
        let mut pages=kaji.collector(8)?;
        for n in [1,2,3,4,5,6,7,8] {
            let file=kaji.file("one").await?;
            pages.push(kaji.read_at(file,1,1).await?)?;
        }
        Ok(pages)
    }"#;
    let body = format!("target{}", "\u{1}".repeat(7000));
    fs::write(root.join("one"), &body).unwrap();
    fs::write(root.join("review.kaji"), source).unwrap();
    assert!(matches!(
        kaji_runtime::program::run(root, vec!["one".into()], source),
        Err(kaji_runtime::program::Error::Runtime("output_limit"))
    ));
    let mut single = Client::open(root, "one");
    single.ready();
    let result = single.call();
    assert_eq!(result["error"], "response_too_large");
    assert!(!result.to_string().contains("target"));
    assert_eq!(
        single.request("tools/list", json!({}))["result"]["tools"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    single.close();

    let private = tempfile::tempdir().unwrap();
    let path = private.path().join("catalog.json");
    let mut large = entry();
    large["source"] = json!(source);
    let mut small = entry();
    small["name"] = json!("small");
    small["source"] = json!("{ Ok(42) }");
    publish(&path, 1, json!([large, small]));
    let mut catalog = Client::start(&mut profile(root, &path));
    catalog.ready();
    let error = catalog.request("tools/call", json!({"name":"check_v1"}));
    assert_eq!(
        error["result"]["structuredContent"]["error"],
        "response_too_large"
    );
    assert!(!error.to_string().contains("target"));
    for (method, key) in [("prompts/list", "prompts"), ("tools/list", "tools")] {
        assert_eq!(
            catalog.request(method, json!({}))["result"][key]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
    let call = |client: &mut Client, name| {
        client.request("tools/call", json!({"name":name}))["result"]["structuredContent"].clone()
    };
    assert_eq!(call(&mut catalog, "small_v1")["result"], 42);
    publish(&path, 2, json!([small]));
    for _ in 0..14 {
        assert_eq!(call(&mut catalog, "small_v2")["result"], 42);
    }
    assert_eq!(call(&mut catalog, "small_v2")["error"], "budget_exhausted");
    catalog.close();

    let mut catalog = Client::start(&mut profile(root, &path));
    catalog.ready();
    fs::remove_file(root.join("one")).unwrap();
    assert_eq!(call(&mut catalog, "small_v2")["error"], "scope_revoked");
    fs::write(root.join("one"), body).unwrap();
    assert_eq!(
        catalog.request("tools/list", json!({}))["result"]["tools"],
        json!([])
    );
    catalog.close();
}

#[cfg(feature = "fix")]
#[path = "mcp/team_reader.rs"]
mod team_reader;

#[path = "mcp/workflow.rs"]
mod workflow;

fn call(c: &mut Client, tool: &str, args: Value) -> Value {
    let reply = c.request("tools/call", json!({"name":tool,"arguments":args}));
    let result = &reply["result"];
    let data: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["structuredContent"], data);
    data
}

fn deadline() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 300
}
