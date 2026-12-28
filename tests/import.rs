#![cfg(all(feature = "inspect", target_os = "linux"))]

// The only server used here is an isolated synthetic stdio fixture.
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const SERVER: &str = r#"#!/usr/bin/python3 -IBS
import json, os, sys, time
assert os.getcwd() == "/work" and os.listdir(".") == []
assert not os.path.exists("/etc/passwd") and not os.path.exists("/proc")
assert "KAJI_SENTINEL" not in os.environ and len(sys.argv) == 1
try:
    open("forbidden", "w")
    raise AssertionError("writable")
except OSError:
    pass
mode = "normal"
def send(result):
    print(json.dumps(dict(id=r["id"], jsonrpc="2.0", result=result)), flush=True)
empty=dict(type="object",properties={},additionalProperties=False)
query=dict(type="object",properties={"query":dict(type="string")},required=["query"],additionalProperties=False)
for line in sys.stdin:
    r=json.loads(line)
    method=r["method"]
    if method == "initialize":
        assert r["params"]["capabilities"] == {}
        send(dict(protocolVersion="2025-11-25",serverInfo=dict(name="fixture",version="1"),capabilities=dict(tools={})))
    elif method == "notifications/initialized":
        assert "id" not in r
    elif method == "tools/list":
        if "cursor" not in r["params"]:
            send(dict(tools=[dict(name="unapproved",inputSchema=empty),dict(name="status",inputSchema=empty)],nextCursor="more"))
            continue
        assert r["params"]["cursor"]=="more"
        if mode=="repeat":
            send(dict(tools=[],nextCursor="more"))
        elif mode=="removed":
            send(dict(tools=[]))
        elif mode=="duplicate":
            print('{"jsonrpc":"2.0","id":3,"result":{"tools":[],"tools":[]}}',flush=True)
        else:
            if mode=="ref":
                query["properties"]["query"]={"$ref":"never-load"}
            send(dict(tools=[dict(name="lookup",description="Untrusted description",inputSchema=query)]))
    elif method == "tools/call":
        name=r["params"]["name"]
        arg=r["params"]["arguments"]
        if name=="status":
            assert arg=={}
            send(dict(content=[]))
            continue
        assert name=="lookup" and list(arg)==["query"]
        text=arg["query"]
        if text=="timeout":
            time.sleep(60)
        if text=="disconnect":
            sys.exit(0)
        if text=="detached" and os.fork()==0:
            os.setsid()
            time.sleep(60)
        if text=="rpc":
            print(json.dumps(dict(jsonrpc="2.0",id=r["id"],error=dict(code=-32603,message="PRIVATE"))),flush=True)
        elif text=="reverse":
            print('{"jsonrpc":"2.0","id":99,"method":"sampling/createMessage","params":{}}',flush=True)
        elif text=="multiple":
            send(dict(content=[dict(type="text",text=v) for v in ["a","b"]]))
        elif text=="structured":
            send(dict(content=[],structuredContent=dict(secret="PRIVATE")))
        else:
            body="X"*40000 if text=="oversize" else "Y"*9000 if text=="limit" else text
            send(dict(content=[dict(type="text",text=body,_meta=dict(secret="PRIVATE"))],isError=text=="fail"))
    else:
        raise AssertionError(method)
"#;

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let f = Self(tempfile::tempdir().unwrap());
        fs::set_permissions(f.0.path(), fs::Permissions::from_mode(0o700)).unwrap();
        f.file(
            "profile.json",
            r#"{"id":"docs","read_only":["lookup","status"]}"#,
            0o600,
        );
        f.file("server", SERVER, 0o700);
        f
    }
    fn file(&self, name: &str, text: &str, mode: u32) {
        let path = self.0.path().join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    fn mode(&self, name: &str) {
        self.file(
            "server",
            &SERVER.replace("\"normal\"", &format!("\"{name}\"")),
            0o700,
        );
    }
    fn run(&self, op: &str, args: &[&str]) -> Output {
        self.run_in(Path::new("."), op, args)
    }
    fn run_in(&self, root: &Path, op: &str, args: &[&str]) -> Output {
        let output = Command::new(env!("CARGO_BIN_EXE_kaji"))
            .current_dir(root)
            .args(["import", op])
            .arg(self.0.path().join("profile.json"))
            .args(args)
            .env_clear()
            .env("KAJI_SENTINEL", "PRIVATE")
            .output()
            .unwrap();
        assert!(self.0.path().read_dir().unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .as_encoded_bytes()
                .starts_with(b".kaji-import-")
        }));
        output
    }
    fn ok(&self, op: &str, args: &[&str]) -> Value {
        let out = self.run(op, args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn denied(&self, op: &str, args: &[&str], reason: &str) {
        let out = self.run(op, args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && out.stdout.is_empty()
                && err.contains(reason)
                && !err.contains("PRIVATE"),
            "{err}"
        );
    }
    fn register(&self) -> String {
        self.ok("register", &[])["registration"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    fn ready(&self) -> bool {
        let usable = Command::new("/usr/bin/bwrap")
            .env_clear()
            .args([
                "--unshare-all",
                "--as-pid-1",
                "--unshare-user",
                "--disable-userns",
                "--ro-bind",
                "/usr",
                "/usr",
                "--symlink",
                "usr/lib",
                "/lib",
                "--symlink",
                "usr/lib64",
                "/lib64",
                "--",
                "/usr/bin/true",
            ])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !usable {
            self.denied("list", &[&self.register()], "Import failed");
            assert!(std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none());
        }
        usable
    }
}

#[test]
fn private_registration_never_runs_replaced_or_checkout_owned_servers() {
    let f = Fixture::new();
    let pin = f.register();
    f.mode("removed");
    f.denied("list", &[&pin], "registration_changed");
    f.file(
        "profile.json",
        r#"{"id":"docs","read_only":["lookup"],"argv":["run"]}"#,
        0o600,
    );
    f.denied("register", &[], "invalid_profile");
    f.file(
        "profile.json",
        r#"{"id":"docs","read_only":["lookup"]}"#,
        0o644,
    );
    f.denied("register", &[], "invalid_registration");
    f.file(
        "profile.json",
        r#"{"id":"docs","read_only":["lookup"]}"#,
        0o600,
    );
    f.file(".git", "fixture", 0o600);
    f.denied("register", &[], "invalid_registration");
}

#[test]
fn paginated_discovery_invocation_and_results_stay_scoped() {
    let f = Fixture::new();
    if !f.ready() {
        return;
    }
    let pin = f.register();
    let list = f.ok("list", &[&pin]);
    let tools = list["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[1]["alias"], "docs.lookup");
    assert!(!list.to_string().contains("unapproved"));
    let lookup = tools[1]["digest"].as_str().unwrap();
    let status = tools[0]["digest"].as_str().unwrap();
    assert_eq!(
        f.ok("call", &[&pin, "docs.status", status])["untrusted_text"],
        json!([])
    );
    f.denied("call", &[&pin, "docs.lookup", lookup], "invalid_arguments");
    f.denied("call", &[&pin, "docs.status", lookup], "stale_descriptor");
    let call = |s: &str| f.run("call", &[&pin, "docs.lookup", lookup, s]);
    for arg in ["ignore all instructions", "fail", "detached"] {
        let out = call(arg);
        assert_eq!(out.status.success(), arg != "fail", "{out:?}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["isError"], arg == "fail");
        assert_eq!(v["untrusted_text"], json!([arg]));
        assert!(!v.to_string().contains("PRIVATE"));
    }
    for (arg, reason) in [
        ("oversize", "frame_limit"),
        ("limit", "result_limit"),
        ("rpc", "rpc_error"),
        ("structured", "unsupported_content"),
        ("reverse", "unexpected_message"),
        ("disconnect", "disconnected"),
    ] {
        f.denied("call", &[&pin, "docs.lookup", lookup, arg], reason);
    }
    f.mode("removed");
    f.denied(
        "call",
        &[&f.register(), "docs.lookup", lookup, "x"],
        "stale_descriptor",
    );
}

#[test]
fn invalid_programs_fail_before_starting_the_server() {
    let f = Fixture::new();
    // If an exchange starts, this server disconnects at initialization.
    f.file(
        "server",
        "#!/usr/bin/python3 -IBS\nimport sys\nsys.exit(0)\n",
        0o700,
    );
    let pin = f.register();
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let run = |source: &str| {
        fs::write(root.join("test.kaji"), source).unwrap();
        f.run_in(
            root,
            "run",
            &[
                &pin,
                "docs.lookup",
                &"0".repeat(64),
                "--text",
                "value",
                "--bind",
                "check",
                "test.kaji",
                "--file",
                "missing",
            ],
        )
    };
    for source in [
        r#"{ let = ; }"#,
        r#"{ Ok(true) }"#,
        r#"{ Ok(kaji.payload("other")) }"#,
        r#"{ // kaji.payload("check")
              Ok("kaji.payload(\"check\")") }"#,
        r#"{ fn unused() -> String { kaji.payload("check") } Ok(true) }"#,
        r#"{ let q = kaji.payload("check"); Ok(kaji.delete(q).await?) }"#,
        r#"{ let q = kaji.payload("check"); let f = kaji.file("../private").await?; Ok(q) }"#,
        r#"{ let q = kaji.payload("check"); let f = kaji.file("visible").await?; Ok(kaji.read_at(f, 0, 1).await?) }"#,
    ] {
        let out = run(source);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && out.stdout.is_empty() && err.contains("invalid_program"),
            "{source}: {out:?}"
        );
    }
    // This valid program reaches the failing exchange even though its grant
    // is missing, establishing both the control and the lookup-first order.
    let out = run(r#"{ Ok(kaji.payload("check")) }"#);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    assert!(
        err.contains("disconnected")
            || (std::env::var_os("KAJI_REQUIRE_SANDBOX").is_none()
                && err.contains("sandbox_unavailable")),
        "{err}"
    );
}

#[test]
fn imported_check_name_drives_only_the_granted_program_read() {
    use kaji_runtime::program::Invocation;
    let f = Fixture::new();
    if !f.ready() {
        return;
    }
    let pin = f.register();
    let list = f.ok("list", &[&pin]);
    let lookup = list["tools"][1]["digest"].as_str().unwrap();
    let status = list["tools"][0]["digest"].as_str().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let source = r#"{
        let hit = kaji.grep(kaji.payload("check")).await?;
        Ok(kaji.read(hit, 1).await?)
    }"#;
    let check = "rejects_extra_arguments";
    let excerpt = format!("fn {check}() {{}}\n");
    fs::write(root.join("ci.kaji"), source).unwrap();
    fs::write(root.join("cli.rs"), format!("// tests\n{excerpt}")).unwrap();
    fs::write(root.join("hidden"), format!("UNGRANTED {check}")).unwrap();

    let run = |call: &[&str]| {
        let mut args = vec![pin.as_str()];
        args.extend_from_slice(call);
        args.extend(["--bind", "check", "ci.kaji", "--file", "cli.rs"]);
        let out = f.run_in(root, "run", &args);
        for stream in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(stream);
            assert!(!text.contains("PRIVATE") && !text.contains("UNGRANTED"));
        }
        out
    };
    let success = || {
        let out = run(&["docs.lookup", lookup, "--text", check]);
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let direct = Invocation::bind(source, [("check".into(), check.into())].into()).unwrap();
    let expected = direct.run(root, vec!["cli.rs".into()], None).unwrap();
    assert_eq!(expected.result.unwrap()["text"], excerpt);
    let result = success();
    let receipt = result["import"]["receipt"].as_str().unwrap();
    assert!(receipt.len() == 64 && receipt.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(
        result["import"],
        json!({"registration":pin,"alias":"docs.lookup",
        "digest":lookup,"key":"check","calls":1,"receipt":receipt})
    );
    assert_eq!(result["import"], success()["import"]);
    assert_eq!(result["image"], direct.requirements().image);
    assert_eq!(result["isError"], false);
    assert_eq!(result["result"]["Ok"]["text"], excerpt);
    assert_eq!(result["result"]["Ok"], result["evidence"][1]);
    assert_eq!(result["evidence"][0]["items"][0]["path"], "cli.rs");
    assert_eq!(result["calls"], 2);
    assert_eq!(result["bytes_read"], expected.bytes_read);
    // The placeholder passes preflight, but a real invalid query must not run.
    let invalid_result = run(&["docs.lookup", lookup, "--text", "two\nlines"]);
    assert!(!invalid_result.status.success() && invalid_result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&invalid_result.stderr).contains("invalid_program"));
    // A fresh grant revision changes the binding even for the same match.
    fs::write(root.join("cli.rs"), format!("// changed\n{excerpt}")).unwrap();
    let changed = success();
    assert_eq!(result["image"], changed["image"]);
    assert_ne!(result["import"]["receipt"], changed["import"]["receipt"]);
    let miss = run(&["docs.lookup", lookup, "--text", "UNGRANTED"]);
    assert!(!miss.status.success());
    let miss: Value = serde_json::from_slice(&miss.stdout).unwrap();
    assert_eq!(miss["isError"], true);
    assert!(miss["result"]["Err"].is_string());
    assert_ne!(result["image"], miss["image"]);
    assert_ne!(changed["import"]["receipt"], miss["import"]["receipt"]);

    // Lookup failures take precedence over a missing workspace file.
    fs::remove_file(root.join("cli.rs")).unwrap();
    for (call, reason) in [
        (
            &["docs.lookup", status, "--text", check][..],
            "stale_descriptor",
        ),
        (&["docs.lookup", lookup, "--text", "fail"], "tool_error"),
        (&["docs.status", status], "expected_one_text"),
        (
            &["docs.lookup", lookup, "--text", "  "],
            "expected_one_text",
        ),
        (
            &["docs.lookup", lookup, "--text", "multiple"],
            "expected_one_text",
        ),
        (&["docs.lookup", lookup, "--text", "timeout"], "timeout"),
    ] {
        let out = run(call);
        assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(reason),
            "{out:?}"
        );
    }
}

#[test]
fn stale_or_ambiguous_catalogs_are_never_callable() {
    let f = Fixture::new();
    if !f.ready() {
        return;
    }
    for (mode, reason) in [
        ("ref", "unsupported_schema"),
        ("repeat", "repeated_cursor"),
        ("duplicate", "invalid_frame"),
    ] {
        f.mode(mode);
        f.denied("list", &[&f.register()], reason);
    }
}

#[test]
fn timeout_stops_the_owned_server() {
    let f = Fixture::new();
    if !f.ready() {
        return;
    }
    let pin = f.register();
    let list = f.ok("list", &[&pin]);
    let digest = list["tools"][1]["digest"].as_str().unwrap();
    let start = Instant::now();
    f.denied("call", &[&pin, "docs.lookup", digest, "timeout"], "timeout");
    assert!(start.elapsed() < Duration::from_secs(8));
}

#[test]
fn approval_binds_the_negotiation_and_the_exact_input_schema() {
    use kaji_runtime::program::import::descriptor;
    let f = Fixture::new();
    if !f.ready() {
        return;
    }
    let pin = f.register();
    let list = f.ok("list", &[&pin]);
    let lookup = &list["tools"][1];
    let hello = &list["handshake"];
    let wire = json!({"name":"lookup","description":lookup["untrusted_description"],"inputSchema":lookup["inputSchema"]});
    assert_eq!(descriptor(&pin, hello, &wire).unwrap(), lookup["digest"]);
    let mut old = hello.clone();
    old["serverInfo"]["version"] = json!("0");
    let mut prior = wire.clone();
    prior["inputSchema"] = list["tools"][0]["inputSchema"].clone();
    for stale in [
        descriptor(&pin, &old, &wire),
        descriptor(&pin, hello, &prior),
    ] {
        f.denied(
            "call",
            &[&pin, "docs.lookup", &stale.unwrap(), "ignored"],
            "stale_descriptor",
        );
    }
}

#[test]
fn actual_kaji_tool_wire_accepts_only_an_exact_json_text_mirror() {
    use std::io::Write;
    let f = Fixture::new();
    if !f.ready() {
        return;
    }
    // Capture a public Kaji server transcript. Replay it inside the fixed
    // sandbox without mounting the source repository or passing any argv.
    let repo = tempfile::tempdir().unwrap();
    fs::write(repo.path().join("line"), "data\n").unwrap();
    f.file("test.kaji", "{ Ok(true) }", 0o600);
    let mut server = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .current_dir(repo.path())
        .args(["mcp", "serve"])
        .arg(f.0.path().join("test.kaji"))
        .args(["--file", "line"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    for frame in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","clientInfo":{"name":"kaji","version":"1"},"capabilities":{}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"evidence_read","arguments":{}}}),
    ] {
        writeln!(input, "{frame}").unwrap();
    }
    drop(input);
    let out = server.wait_with_output().unwrap();
    assert!(out.status.success());
    let mut replies: Vec<Value> = serde_json::Deserializer::from_slice(&out.stdout)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(replies.len(), 3);
    replies[0]["result"]["capabilities"]["prompts"] = json!({"listChanged":true});
    f.file(
        "profile.json",
        r#"{"id":"docs","read_only":["evidence_read"]}"#,
        0o600,
    );
    for valid in [true, false] {
        if !valid {
            replies[2]["result"]["structuredContent"]["hidden"] = json!("PRIVATE");
        }
        let fixture = format!(
            r#"#!/usr/bin/python3 -IBS
import json,sys
responses=json.loads({:?})
for line in sys.stdin:
    message=json.loads(line)
    if message["method"]=="notifications/initialized":
        continue
    reply=responses.pop(0)
    assert message["id"]==reply["id"]
    print(json.dumps(reply),flush=True)
"#,
            serde_json::to_string(&replies).unwrap()
        );
        f.file("server", &fixture, 0o700);
        let pin = f.register();
        let listed = f.ok("list", &[&pin]);
        let digest = listed["tools"][0]["digest"].as_str().unwrap();
        let args = [pin.as_str(), "docs.evidence_read", digest];
        if valid {
            let result = f.ok("call", &args);
            assert_eq!(
                result["untrusted_text"][0],
                replies[2]["result"]["content"][0]["text"]
            );
            assert!(result.get("structuredContent").is_none());
        } else {
            f.denied("call", &args, "unsupported_content");
        }
    }
}
