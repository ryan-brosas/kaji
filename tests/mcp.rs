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
        let mut child = command(root)
            .args(["--file", file])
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
