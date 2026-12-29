use super::*;
use std::os::unix::fs::PermissionsExt;

// Decode only the registrations emitted by the sandbox. Codex uses
// a single TOML table whose two values are also valid JSON.
fn registration(root: &Path, dialect: &str) -> Command {
    let path = match dialect {
        "codex-v1" => ".codex/config.toml",
        "claude-code-v1" => ".mcp.json",
        "opencode-v2" => "opencode.jsonc",
        "pi-v1" => ".pi/mcp.json",
        _ => unreachable!(),
    };
    let document = fs::read_to_string(root.join(path)).unwrap();
    let (executable, args): (String, Vec<String>) = if dialect == "codex-v1" {
        let body = document
            .strip_prefix("[mcp_servers.kaji]\ncommand = ")
            .unwrap();
        let (command, args) = body.split_once("\nargs = ").unwrap();
        (
            serde_json::from_str(command).unwrap(),
            serde_json::from_str(args).unwrap(),
        )
    } else {
        let value: Value = serde_json::from_str(&document).unwrap();
        if dialect == "opencode-v2" {
            let server = &value["mcp"]["servers"]["kaji"];
            assert_eq!(server["type"], "local");
            let mut command: Vec<String> =
                serde_json::from_value(server["command"].clone()).unwrap();
            (command.remove(0), command)
        } else {
            let server = &value["mcpServers"]["kaji"];
            (
                server["command"].as_str().unwrap().into(),
                serde_json::from_value(server["args"].clone()).unwrap(),
            )
        }
    };
    assert_eq!(executable, env!("CARGO_BIN_EXE_kaji"));
    let mut command = Command::new(executable);
    command.args(args).env_clear();
    command
}

fn sandbox(cwd: &Path, root: &Path, args: &[&str], input: Option<Value>) -> Value {
    let (action, rest) = args.split_first().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .current_dir(cwd)
        .args(["profile", "sandbox", *action])
        .arg(root)
        .args(rest)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let body = input.map(|value| value.to_string()).unwrap_or_default();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(body.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn published_registrations_follow_grant_changes_and_rollback() {
    for dialect in ["claude-code-v1", "codex-v1", "opencode-v2", "pi-v1"] {
        let work = fixture();
        let private = tempfile::tempdir().unwrap();
        let manifest = private.path().join("profile.json");
        publish(&manifest, 1, json!([entry()]));
        let parent = tempfile::tempdir().unwrap();
        fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let managed = parent.path().join("sandbox");
        let mut first_digest = Value::Null;

        for (generation, args, file, expected, forbidden) in [
            (
                1,
                &["apply", "0"][..],
                "one",
                "target first",
                "target second",
            ),
            (
                2,
                &["apply", "1"][..],
                "two",
                "target second",
                "target first",
            ),
            (
                3,
                &["rollback", "2", "1"][..],
                "one",
                "target first",
                "target second",
            ),
        ] {
            let input = (args[0] == "apply").then(|| {
                json!({"dialect":dialect, "executable":env!("CARGO_BIN_EXE_kaji"),
                    "manifest":manifest.to_str().unwrap(), "files":[file]})
            });
            let report = sandbox(work.path(), &managed, args, input);
            assert_eq!(report["dialect"], dialect);
            assert_eq!(report["generation"], generation);
            if generation == 1 {
                first_digest = report["digest"].clone();
            } else if generation == 2 {
                assert_ne!(report["digest"], first_digest);
            } else {
                assert_eq!(report["restored_from"], 1);
                assert_eq!(report["digest"], first_digest);
            }

            let project = managed.join(format!("{generation}/project"));
            let mut client =
                Client::start(registration(&project, dialect).current_dir(work.path()));
            client.ready();
            let list = client.request("tools/list", json!({}));
            let reply = client.request("tools/call", json!({"name":"check_v1","arguments":{}}));
            client.close();

            let tools = list["result"]["tools"].as_array().unwrap();
            assert_eq!(tools.len(), 1, "{dialect} generation {generation}");
            assert_eq!(tools[0]["name"], "check_v1");
            assert_eq!(reply["result"]["isError"], false, "{reply}");
            let result = &reply["result"]["structuredContent"]["result"];
            assert_eq!(
                result["text"], expected,
                "{dialect} generation {generation}"
            );
            let items = result["items"].as_array().unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0]["path"], file);
            assert!(!reply.to_string().contains(forbidden), "{reply}");
        }
    }
}
