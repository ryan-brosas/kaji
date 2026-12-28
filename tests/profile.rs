#![cfg(feature = "profiles")]

use serde_json::{Value, json};
use std::{
    fs,
    process::{Command, Output, Stdio},
};

const PRIVATE: &str = "SECRET_MARKER";

fn run(raw: &[u8]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("snapshot");
    fs::write(&file, raw).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_kaji"))
        .env_clear()
        .env("HOME", dir.path())
        .current_dir(dir.path())
        .args(["profile", "inventory"])
        .stdin(Stdio::from(fs::File::open(&file).unwrap()))
        .output()
        .unwrap();
    assert_eq!(fs::read(&file).unwrap(), raw);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    for output in [&result.stdout, &result.stderr] {
        assert!(!String::from_utf8_lossy(output).contains(PRIVATE));
    }
    result
}

fn report(input: Value) -> Value {
    let result = run(input.to_string().as_bytes());
    assert!(
        result.status.success() && result.stderr.is_empty(),
        "{result:?}"
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn inventory_reports_both_scopes_without_launching_or_echoing_client_settings() {
    let local = r#"{"mcpServers":{"kaji":{"command":"/bin/sh","args":["-c","touch SECRET_MARKER"],"env":{"TOKEN":"SECRET_MARKER"}}}}"#;
    for (dialect, user, project, state, disabled) in [
        (
            "claude-code-v1",
            local,
            r#"{"mcpServers":{"kaji":{"type":"http","url":"https://example.invalid/SECRET_MARKER"}}}"#,
            "declared",
            0,
        ),
        (
            "pi-v1",
            local,
            r#"{"mcpServers":{"kaji":{"enabled":false}}}"#,
            "disabled_override",
            1,
        ),
        (
            "codex-v1",
            "[mcp_servers.kaji]\ncommand='SECRET_MARKER'\n",
            "[mcp_servers.'kaji'] # SECRET_MARKER\nurl='https://example.invalid'\nenabled=false",
            "disabled",
            1,
        ),
        (
            "opencode-v2",
            r#"{"mcp":{"servers":{"kaji":{"type":"remote","url":"https://example.invalid/SECRET_MARKER"}}}}"#,
            r#"{/* SECRET_MARKER */ "mcp": {"servers":{"kaji":{"type":"local","command":["SECRET_MARKER",],"disabled":true,},},},} // end"#,
            "disabled",
            1,
        ),
    ] {
        let input = json!({"dialect":dialect,"user":user,"project":project});
        let expect = json!({"dialect":dialect,"name_conflict":true,
            "user":{"entries":1,"disabled":0,"kaji":"declared"},
            "project":{"entries":1,"disabled":disabled,"kaji":state}});
        assert_eq!(report(input.clone()), expect);
        assert_eq!(report(input), expect);
    }
}

#[test]
fn normalized_names_collide_according_to_the_selected_client() {
    for (dialect, name, conflict) in [
        ("pi-v1", "a-b", true),
        ("opencode-v2", "a b", true),
        ("opencode-v2", "a-b", false),
    ] {
        let project = if dialect == "pi-v1" {
            json!({"mcpServers":{(name):{"command":"a"},"a_b":{"command":"b"}}})
        } else {
            json!({"mcp":{"servers":{(name):{"type":"local","command":["a"]},"a_b":{"type":"local","command":["b"]}}}})
        };
        let out = report(json!({"dialect":dialect,"project":project.to_string()}));
        assert_eq!(out["name_conflict"], conflict);
        assert!(out["user"].is_null());
        assert_eq!(
            out["project"],
            json!({"entries":2,"disabled":0,"kaji":"absent"})
        );
    }
}

fn reject(raw: &[u8]) {
    let out = run(raw);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"Invalid or unsupported profile snapshot.\n");
}

#[test]
fn malformed_or_duplicate_snapshots_never_produce_a_partial_inventory() {
    for (dialect, raw) in [
        (
            "pi-v1",
            r#"{"mcpServers":{"foo":{"command":"SECRET_MARKER","\u0063ommand":"also"}}}"#,
        ),
        ("pi-v1", r#"{"mcpServers":{"foo":{"enabled":"false"}}}"#),
        (
            "claude-code-v1",
            r#"{"mcpServers":{ /* SECRET_MARKER */ }}"#,
        ),
        (
            "claude-code-v1",
            r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER","url":"z"}}}"#,
        ),
        (
            "codex-v1",
            "[mcp_servers.kaji]\ncommand='SECRET_MARKER'\ncommand='also'",
        ),
        ("codex-v1", "[mcp_servers.kaji]\nenabled=false\ncommand=["),
        ("opencode-v2", r#"{"mcp":{"kaji":{}}}"#),
        (
            "opencode-v2",
            r#"{"mcp":{"servers":{"kaji":{"type":"local","command":["x"],"enabled":false}}}}"#,
        ),
        ("opencode-v2", r#"{"mcp":{"servers":{},"ser\u0076ers":{}}}"#),
        ("opencode-v2", r#"{"mcp":{"servers":{}}} /* SECRET_MARKER"#),
        ("opencode-v2", r#"{'mcp':{'servers':{}}}"#),
        ("future", "{}"),
    ] {
        let user = if dialect == "codex-v1" {
            "ok = true"
        } else {
            "{}"
        };
        reject(
            json!({"dialect":dialect,"user":user,"project":raw})
                .to_string()
                .as_bytes(),
        );
    }
    reject(br#"{"dialect":"pi-v1","user":"{}","user":"SECRET_MARKER"}"#);
    reject(br#"{"dialect":"pi-v1"}"#);
    reject(br#"{"dialect":"pi-v1","user":null}"#);
    reject(br#"{"dialect":"pi-v1","user":"{}","path":"SECRET_MARKER"}"#);
    reject(&[0xff]);
    let mut large = br#"{"dialect":"pi-v1","user":"{}"}"#.to_vec();
    large.resize(kaji_runtime::profile::MAX_INPUT + 1, b' ');
    reject(&large);
    let nested = format!(r#"{{"unused":{}0{}}}"#, "[".repeat(1000), "]".repeat(1000));
    reject(
        json!({"dialect":"opencode-v2","user":nested})
            .to_string()
            .as_bytes(),
    );
    let deep = format!("{}key = 0", "table.".repeat(1000));
    reject(
        json!({"dialect":"codex-v1","project":deep})
            .to_string()
            .as_bytes(),
    );
}
