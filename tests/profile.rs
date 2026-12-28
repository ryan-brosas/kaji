#![cfg(feature = "profiles")]

use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output, Stdio},
};

#[cfg(target_os = "linux")]
#[path = "profile/scan.rs"]
mod scan;

#[path = "profile/exposure.rs"]
mod exposure;

const PRIVATE: &str = "SECRET_MARKER";

fn run(command: &str, raw: &[u8]) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_kaji"));
    let result = invoke(dir.path(), cli.args(["profile", command]), raw);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    result
}

fn invoke(dir: &Path, cli: &mut Command, raw: &[u8]) -> Output {
    let file = dir.join("snapshot");
    fs::write(&file, raw).unwrap();
    let result = cli
        .env_clear()
        .env("HOME", dir)
        .current_dir(dir)
        .stdin(Stdio::from(fs::File::open(&file).unwrap()))
        .output()
        .unwrap();
    assert_eq!(fs::read(&file).unwrap(), raw);
    for output in [&result.stdout, &result.stderr] {
        assert!(!String::from_utf8_lossy(output).contains(PRIVATE));
    }
    result
}

fn report(command: &str, input: Value) -> Value {
    success(run(command, input.to_string().as_bytes()))
}

fn success(result: Output) -> Value {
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
        assert_eq!(report("inventory", input.clone()), expect);
        assert_eq!(report("inventory", input), expect);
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
        let input = json!({"dialect":dialect,"project":project.to_string()});
        let out = report("inventory", input);
        assert_eq!(out["name_conflict"], conflict);
        assert!(out["user"].is_null());
        assert_eq!(
            out["project"],
            json!({"entries":2,"disabled":0,"kaji":"absent"})
        );
    }
}

fn assert_resolve(input: Value, source: &str, declaration: Option<&str>, conflict: bool) {
    let expected = json!({"dialect":input["dialect"],"source":source,
        "declaration":declaration,"name_conflict":conflict});
    assert_eq!(report("resolve", input), expected);
}

#[test]
fn resolve_distinguishes_omitted_scopes_from_empty_or_conflicting_documents() {
    let local =
        r#"{"mcpServers":{"kaji":{"command":"/bin/sh","args":["-c","touch SECRET_MARKER"]}}}"#;
    for key in ["user", "project"] {
        assert_resolve(
            json!({"dialect":"claude-code-v1",(key):local}),
            "incomplete",
            None,
            false,
        );
    }
    let codex = "[mcp_servers.kaji]\ncommand='SECRET_MARKER'\nenabled=false";
    let remote = r#"{"mcp":{"servers":{"kaji":{"type":"remote","url":"https://example.invalid/SECRET_MARKER"}}}}"#;
    let collision = r#"{"mcpServers":{"a-b":{"command":"a"},"a_b":{"command":"b"}}}"#;
    for (dialect, user, project, source, declaration, conflict) in [
        ("pi-v1", "{}", collision, "absent", None, true),
        ("codex-v1", codex, "", "user", Some("disabled"), false),
        (
            "opencode-v2",
            "{}",
            remote,
            "project",
            Some("declared"),
            false,
        ),
        ("claude-code-v1", local, local, "ambiguous", None, true),
        ("codex-v1", codex, codex, "ambiguous", None, true),
        ("opencode-v2", remote, remote, "ambiguous", None, true),
    ] {
        let input = json!({"dialect":dialect,"user":user,"project":project});
        assert_resolve(input, source, declaration, conflict);
    }
}

#[test]
fn resolve_pi_inherits_enablement_only_for_partial_overrides() {
    let disabled = r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER","enabled":false}}}"#;
    let full = r#"{"mcpServers":{"kaji":{"command":"replacement"}}}"#;
    let partial = r#"{"mcpServers":{"kaji":{"exposure":"hidden","toolExposure":{"read*":"direct","SECRET_MARKER":"codemode-deferred"}}}}"#;
    let enable = r#"{"mcpServers":{"kaji":{"enabled":true}}}"#;
    let disable = r#"{"mcpServers":{"kaji":{"enabled":false}}}"#;
    let pi = |user: &str, project: &str| json!({"dialect":"pi-v1","user":user,"project":project});
    assert_resolve(pi("{}", partial), "missing_base", None, false);
    assert_resolve(
        pi(disabled, full),
        "project_replaces_user",
        Some("declared"),
        true,
    );
    for (user, project, state) in [
        (disabled, partial, "disabled"),
        (full, partial, "declared"),
        (disabled, enable, "declared"),
        (full, disable, "disabled"),
    ] {
        assert_resolve(pi(user, project), "user_with_override", Some(state), true);
    }
}

fn assert_preview(input: Value, action: &str) {
    let expected = json!({"dialect":input["dialect"],"action":action});
    assert_eq!(report("preview", input), expected);
}

#[test]
fn preview_compares_complete_entries_in_native_snapshots_without_launching_commands() {
    let local = json!({"command":"/bin/sh","args":["-c","touch SECRET_MARKER"]});
    assert_preview(
        json!({"dialect":"claude-code-v1","user":"{}","project":"{}",
               "base":null,"desired":[local,local]}),
        "install",
    );

    let project = "[mcp_servers.kaji]\ncommand='SECRET_MARKER'\nenabled=false";
    assert_preview(
        json!({"dialect":"codex-v1","user":"","project":project,
               "base":{"command":PRIVATE,"enabled":false},
               "desired":[{"command":PRIVATE,"enabled":true}]}),
        "replace",
    );

    let project = r#"{/* settings */ "mcp":{"servers":{"kaji":{"command":["SECRET_MARKER"],"type":"local",}}}}"#;
    let entry = json!({"type":"local","command":[PRIVATE]});
    assert_preview(
        json!({"dialect":"opencode-v2","user":"{}","project":project,
               "base":entry,"desired":[entry]}),
        "keep",
    );
}

#[test]
fn preview_protects_unowned_and_locally_changed_entries_even_when_desired_matches() {
    let base = json!({"command":"kaji","env":{"TOKEN":"SECRET_MARKER_base"}});
    let current = json!({"command":"kaji","env":{"TOKEN":"SECRET_MARKER_current"}});
    let snapshot = json!({"mcpServers":{"kaji":current}}).to_string();
    let project = snapshot.as_str();
    for (project, base, desired, action) in [
        ("{}", &Value::Null, json!([]), "keep"),
        ("{}", &base, json!([]), "local_change"),
        (project, &Value::Null, json!([current]), "unowned"),
        (project, &base, json!([current]), "local_change"),
        (project, &current, json!([]), "remove"),
    ] {
        assert_preview(
            json!({"dialect":"pi-v1","user":"{}","project":project,"base":base,"desired":desired}),
            action,
        );
    }
}

#[test]
fn preview_checks_consumer_agreement_before_name_conflicts_and_ownership() {
    let entry = json!({"command":"SECRET_MARKER_desired"});
    let other = json!({"command":"SECRET_MARKER_other"});
    let user = r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER_user"}}}"#;
    let project = r#"{"mcpServers":{"kaji":{"enabled":false}}}"#;
    let hyphen = r#"{"mcpServers":{"a-b":{"command":"a"}}}"#;
    let underscore = r#"{"mcpServers":{"a_b":{"command":"b"}}}"#;
    for (user, project, desired, action) in [
        (
            user,
            project,
            json!([entry, entry, other]),
            "consumer_conflict",
        ),
        (user, "{}", json!([entry]), "name_conflict"),
        ("{}", project, json!([]), "name_conflict"),
        (hyphen, underscore, json!([entry]), "name_conflict"),
    ] {
        assert_preview(
            json!({"dialect":"pi-v1","user":user,"project":project,"base":null,"desired":desired}),
            action,
        );
    }
}

#[test]
fn diff_separates_local_edits_from_requests_without_exposing_private_fields() {
    let base = json!({"command":"/SECRET_MARKER","args":["old"],"enabled":false,
        "env":{"TOKEN":PRIVATE},"SECRET_MARKER_key":true,"another":42});
    let live = json!({"command":"/SECRET_MARKER","args":["SECRET_MARKER_arg"],
        "enabled":true,"env":{"TOKEN":"changed"},"another":43});
    let project = json!({"mcpServers":{"kaji":live}}).to_string();
    let request = json!({"url":"https://example.invalid/SECRET_MARKER","type":"http",
        "headers":{(PRIVATE):PRIVATE},"toolExposure":{(PRIVATE):"direct"},"another":43});
    let input = json!({"dialect":"pi-v1","user":"{}","project":project,
        "base":base,"desired":[request,request]});
    assert_eq!(
        report("diff", input),
        json!({"dialect":"pi-v1","action":"local_change",
            "local_changes":["arguments","enablement","environment","other"],
            "requested_changes":["arguments","command","enablement","endpoint","environment",
                "headers","tools","transport"]})
    );
}

#[test]
fn diff_reports_claude_transport_and_redacts_unknown_settings() {
    let base = json!({"type":"http","url":"https://example.invalid/SECRET_MARKER"});
    let project = json!({"mcpServers":{"kaji":base}}).to_string();
    let request = json!({"type":"sse","url":base["url"],
        "headers":{(PRIVATE):PRIVATE},"toolExposure":{(PRIVATE):"direct"}});
    let input = json!({"dialect":"claude-code-v1","user":"{}","project":project,
        "base":base,"desired":[request]});
    assert_eq!(
        report("diff", input),
        json!({"dialect":"claude-code-v1","action":"replace",
            "local_changes":[],"requested_changes":["headers","other","transport"]})
    );
}

#[test]
fn diff_distinguishes_opencode_executable_from_ordered_arguments() {
    let base = json!({"type":"local","command":[PRIVATE,"a","b"]});
    let project =
        r#"{"mcp":{"servers":{"kaji":{"type":"local","command":["SECRET_MARKER","b","a"]}}}}"#;
    let request = json!({"type":"local","command":["new","b","a"]});
    let input = json!({"dialect":"opencode-v2","user":"{}","project":project,
        "base":base,"desired":[request]});
    assert_eq!(
        report("diff", input),
        json!({"dialect":"opencode-v2","action":"local_change",
            "local_changes":["arguments"],"requested_changes":["command"]})
    );
}

#[test]
fn diff_distinguishes_presence_changes_from_disagreement_and_no_change() {
    let entry = json!({"command":PRIVATE});
    let live = "[mcp_servers.kaji]\ncommand='SECRET_MARKER'";
    let presence = json!(["command", "presence"]);
    for (project, base, desired, action, local, requested) in [
        ("", &Value::Null, json!([]), "keep", json!([]), json!([])),
        (
            "",
            &Value::Null,
            json!([entry]),
            "install",
            json!([]),
            presence.clone(),
        ),
        (
            live,
            &entry,
            json!([]),
            "remove",
            json!([]),
            presence.clone(),
        ),
        (live, &entry, json!([entry]), "keep", json!([]), json!([])),
        (
            "",
            &entry,
            json!([entry,{"command":"other"}]),
            "consumer_conflict",
            presence,
            Value::Null,
        ),
    ] {
        let input = json!({"dialect":"codex-v1","user":"","project":project,
            "base":base,"desired":desired});
        assert_eq!(
            report("diff", input),
            json!({"dialect":"codex-v1","action":action,
                "local_changes":local,"requested_changes":requested})
        );
    }
}

fn assert_rejected(command: &str, raw: &[u8]) {
    rejected(run(command, raw));
}

fn reject_comparison(raw: &[u8]) {
    assert_rejected("preview", raw);
    assert_rejected("diff", raw);
}

fn rejected(out: Output) {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty());
    assert_eq!(out.stderr, b"Invalid or unsupported profile snapshot.\n");
}

#[test]
fn malformed_or_duplicate_snapshots_never_produce_a_partial_report() {
    for (dialect, raw) in [
        (
            "pi-v1",
            r#"{"mcpServers":{"foo":{"command":"SECRET_MARKER","\u0063ommand":"also"}}}"#,
        ),
        ("pi-v1", r#"{"mcpServers":{"foo":{"enabled":"false"}}}"#),
        ("pi-v1", r#"{"mcpServers":{"kaji":{"exposure":"private"}}}"#),
        ("pi-v1", r#"{"mcpServers":{"kaji":{"toolExposure":[]}}}"#),
        (
            "pi-v1",
            r#"{"mcpServers":{"kaji":{"command":"kaji","toolExposure":{"SECRET_MARKER":false}}}}"#,
        ),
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
        let mut input = json!({"dialect":dialect,"user":user,"project":raw});
        assert_rejected("inventory", input.to_string().as_bytes());
        assert_rejected("resolve", input.to_string().as_bytes());
        input["base"] = Value::Null;
        input["desired"] = json!([]);
        reject_comparison(input.to_string().as_bytes());
    }
}

#[test]
fn inventory_rejects_invalid_envelopes_and_excessive_nesting() {
    let reject = |raw: &[u8]| {
        assert_rejected("inventory", raw);
        assert_rejected("resolve", raw);
    };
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

#[test]
fn preview_requires_both_scopes_explicit_ownership_and_complete_consumers() {
    let valid = json!({"dialect":"pi-v1","user":"{}","project":"{}","base":null,"desired":[]});
    for key in ["dialect", "user", "project", "base", "desired"] {
        let mut input = valid.clone();
        input.as_object_mut().unwrap().remove(key);
        reject_comparison(input.to_string().as_bytes());
    }
    for (key, value) in [
        ("path", json!(PRIVATE)),
        ("dialect", json!({"pi-v1": null})),
        ("user", json!("SECRET_MARKER_invalid")),
        ("project", Value::Null),
        ("base", json!({"enabled":false})),
        ("base", json!({"command":"x","extra":1.25})),
        ("desired", json!({"command":PRIVATE})),
        ("desired", json!([{"command":PRIVATE},{"enabled":true}])),
        ("desired", json!([{"command":PRIVATE,"extra":[null]}])),
    ] {
        let mut input = valid.clone();
        input[key] = value;
        reject_comparison(input.to_string().as_bytes());
    }
    reject_comparison(
        br#"{"dialect":"pi-v1","user":"{}","project":"{}","base":null,"base":null,"desired":[]}"#,
    );
    reject_comparison(
        br#"{"dialect":"pi-v1","user":"{}","project":"{}","base":null,
                "desired":[{"command":"x","\u0063ommand":"SECRET_MARKER"}]}"#,
    );
    reject_comparison(&[0xff]);
    let mut large = valid.to_string().into_bytes();
    large.resize(kaji_runtime::profile::MAX_INPUT, b' ');
    assert!(run("preview", &large).status.success());
    assert!(run("diff", &large).status.success());
    large.push(b' ');
    reject_comparison(&large);
}

#[test]
fn preview_refuses_order_sensitive_pi_patterns_in_any_compared_entry() {
    // Pi exposes read_file differently depending on which pattern comes first.
    let project = r#"{"mcpServers":{"kaji":{"command":"kaji","toolExposure":{"read*":"direct","*":"hidden"}}}}"#;
    let entry = json!({"command":"kaji","toolExposure":{"*":"hidden","read*":"direct"}});
    let input = json!({"dialect":"pi-v1","user":"{}","project":project});
    assert_resolve(input, "project", Some("declared"), false);
    for (current, base, desired) in [
        (project, &entry, json!([entry])),
        (project, &Value::Null, json!([])),
        ("{}", &entry, json!([])),
        ("{}", &Value::Null, json!([entry])),
    ] {
        let input =
            json!({"dialect":"pi-v1","user":"{}","project":current,"base":base,"desired":desired});
        reject_comparison(input.to_string().as_bytes());
    }
    let exact = json!({"command":"kaji","toolExposure":{"*":"hidden","read_file":"direct"}});
    assert_preview(
        json!({"dialect":"pi-v1","user":"{}","project":"{}",
                          "base":null,"desired":[exact]}),
        "install",
    );
}

#[test]
fn preview_compares_json_extensions_and_preserves_array_order() {
    let mut entry = json!({"command":"x", "$__toml_private_datetime":PRIVATE,
                           "limits":[i64::MIN, i64::MAX]});
    let project = json!({"mcpServers":{"kaji":entry}}).to_string();
    let mut input = json!({"dialect":"pi-v1","user":"{}","project":project,
                           "base":entry,"desired":[entry]});
    assert_preview(input.clone(), "keep");
    entry["limits"] = json!([i64::MAX, i64::MIN]);
    input["desired"][0] = entry;
    assert_preview(input.clone(), "replace");
    input["desired"][0]["limits"][0] = json!(i64::MAX as u64 + 1);
    reject_comparison(input.to_string().as_bytes());
}

#[test]
fn preview_rejects_lossy_toml_fields_in_the_live_entry() {
    for value in ["2026-04-01", "nan", "inf", "1.25"] {
        let project = format!("[mcp_servers.kaji]\ncommand='SECRET_MARKER'\nextra={value}");
        let input =
            json!({"dialect":"codex-v1","user":"","project":project,"base":null,"desired":[]});
        reject_comparison(input.to_string().as_bytes());
    }
}
