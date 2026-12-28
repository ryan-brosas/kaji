use super::{PRIVATE, assert_rejected, report};
use serde_json::{Value, json};

fn input(user: &str, project: &str, tool: &str) -> Value {
    json!({"dialect":"pi-v1", "user":user, "project":project, "tool":tool})
}

fn check(input: Value, source: &str, exposure: &str, reason: &str, origin: &str) {
    let row = report("exposure", input);
    assert_eq!(row["source"], source);
    assert_eq!(row["declaration"], "declared");
    assert_eq!(row["exposure"], exposure);
    assert_eq!(row["reason"], reason);
    assert_eq!(row["origin"], origin);
}

#[test]
fn exposure_distinguishes_missing_disabled_and_incomplete() {
    let user = r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER","enabled":false}}}"#;
    let overrides = r#"{"mcpServers":{"kaji":{"exposure":"direct"}}}"#;
    for (doc, source, reason) in [
        (input("{}", "{}", PRIVATE), "absent", "missing"),
        (
            json!({"dialect":"pi-v1", "user":user, "tool":PRIVATE}),
            "incomplete",
            "unknown",
        ),
        (input("{}", overrides, PRIVATE), "missing_base", "unknown"),
        (
            input(user, overrides, PRIVATE),
            "user_with_override",
            "disabled",
        ),
    ] {
        let row = report("exposure", doc);
        assert_eq!(row["source"], source);
        assert_eq!(row["reason"], reason);
        assert_eq!(row["exposure"], Value::Null);
        assert_eq!(row["origin"], Value::Null);
    }
}

#[test]
fn project_override_replaces_the_whole_map_and_inherits_omitted_fields() {
    let user = r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER","enabled":false,
        "exposure":"hidden", "toolExposure":{"SECRET_MARKER":"hidden"}}}}"#;
    let replace =
        r#"{"mcpServers":{"kaji":{"enabled":true,"toolExposure":{"SECRET_*":"direct"}}}}"#;
    let inherit = r#"{"mcpServers":{"kaji":{"enabled":true,"exposure":"direct"}}}"#;
    let clear = r#"{"mcpServers":{"kaji":{"enabled":true,"toolExposure":{}}}}"#;
    for (project, tool, result, reason, origin) in [
        (replace, PRIVATE, "direct", "wildcard", "project"),
        (inherit, PRIVATE, "hidden", "exact", "user"),
        (inherit, "other", "direct", "server", "project"),
        (clear, PRIVATE, "hidden", "server", "user"),
    ] {
        check(
            input(user, project, tool),
            "user_with_override",
            result,
            reason,
            origin,
        );
    }
    let full = r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER"}}}"#;
    assert_eq!(
        report("exposure", input(user, full, PRIVATE)),
        json!({
            "dialect":"pi-v1","source":"project_replaces_user","declaration":"declared",
            "name_conflict":true,"exposure":"codemode","reason":"default","origin":"default"
        })
    );
}

#[test]
fn first_matching_pattern_uses_document_order_but_an_exact_rule_wins() {
    let broad = r#"{"mcpServers":{"kaji":{"command":"kaji",
        "toolExposure":{"*":"hidden", "SECRET_*":"direct"}}}}"#;
    let narrow = r#"{"mcpServers":{"kaji":{"command":"kaji",
        "toolExposure":{"SECRET_\u002a":"direct", "*":"hidden"}}}}"#;
    let exact = r#"{"mcpServers":{"kaji":{"command":"kaji",
        "toolExposure":{"*":"hidden", "SECRET_*":"direct", "SECRET_MARKER":"deferred"}}}}"#;
    for (snapshot, expected, reason) in [
        (broad, "hidden", "wildcard"),
        (narrow, "direct", "wildcard"),
        (exact, "deferred", "exact"),
    ] {
        check(
            input(snapshot, "{}", PRIVATE),
            "user",
            expected,
            reason,
            "user",
        );
        check(
            input("{}", snapshot, PRIVATE),
            "project",
            expected,
            reason,
            "project",
        );
    }
}

#[test]
fn only_stars_are_wildcards_and_aliases_have_canonical_names() {
    let user = r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER",
        "toolExposure":{"a.?*z":"direct", "a*b*c":"codemode-deferred"},
        "exposure":"deferred"}}}"#;
    for (tool, result, reason) in [
        ("a.?middlez", "direct", "wildcard"),
        ("a.xmiddlez", "deferred", "server"),
        ("prefixa.?middlez", "deferred", "server"),
        ("axxbxxc", "codemode", "wildcard"),
        ("a*b*c", "codemode", "exact"),
    ] {
        check(input(user, "{}", tool), "user", result, reason, "user");
    }
    let alias = r#"{"mcpServers":{"kaji":{"command":"kaji","exposure":"codemode-deferred"}}}"#;
    check(
        input(alias, "{}", PRIVATE),
        "user",
        "codemode",
        "server",
        "user",
    );
}

#[test]
fn inherited_javascript_object_keys_require_an_explicit_exact_rule() {
    let user = r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER",
        "toolExposure":{"*":"hidden"}}}}"#;
    for tool in ["constructor", "toString", "__proto__", "hasOwnProperty"] {
        assert_rejected("exposure", input(user, "{}", tool).to_string().as_bytes());
    }
    let explicit = r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER",
        "toolExposure":{"__proto__":"direct"}}}}"#;
    check(
        input(explicit, "{}", "__proto__"),
        "user",
        "direct",
        "exact",
        "user",
    );
}

#[test]
fn exposure_rejects_bad_envelopes_snapshots_and_unbounded_names() {
    let valid = input("{}", "{}", PRIVATE);
    for (key, value) in [
        ("extra", json!(PRIVATE)),
        ("dialect", json!("codex-v1")),
        ("user", Value::Null),
        ("project", json!("not json SECRET_MARKER")),
        ("tool", Value::Null),
        ("tool", json!("")),
        ("tool", json!("line\nbreak")),
        ("tool", json!("é")),
        ("tool", json!("x".repeat(129))),
    ] {
        let mut invalid = valid.clone();
        invalid[key] = value;
        assert_rejected("exposure", invalid.to_string().as_bytes());
    }
    for key in ["dialect", "tool"] {
        let mut invalid = valid.clone();
        invalid.as_object_mut().unwrap().remove(key);
        assert_rejected("exposure", invalid.to_string().as_bytes());
    }
    assert_rejected("exposure", br#"{"dialect":"pi-v1","tool":"SECRET_MARKER"}"#);
    assert_rejected(
        "exposure",
        br#"{"dialect":"pi-v1","user":"{}","tool":"SECRET_MARKER","tool":"x"}"#,
    );
    for invalid in [
        r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER","toolExposure":[]}}}"#,
        r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER","exposure":"unknown"}}}"#,
        r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER","enabled":"false"}}}"#,
        r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER","\u0063ommand":"x"}}}"#,
        r#"{"mcpServers":{"kaji":{"command":"SECRET_MARKER","toolExposure":{"*":"direct","*":"hidden"}}}}"#,
    ] {
        assert_rejected(
            "exposure",
            input(invalid, "{}", PRIVATE).to_string().as_bytes(),
        );
    }
    assert_eq!(
        report("exposure", input("{}", "{}", &"x".repeat(128)))["source"],
        "absent"
    );
    let mut large = valid.to_string().into_bytes();
    large.resize(kaji_runtime::profile::MAX_INPUT, b' ');
    assert!(super::run("exposure", &large).status.success());
    large.push(b' ');
    assert_rejected("exposure", &large);
}

#[test]
fn unrelated_native_fields_remain_private_and_are_not_validated() {
    let user = r#"{"SECRET_MARKER":"SECRET_MARKER", "mcpServers":{"kaji":{
        "command":"SECRET_MARKER", "env":{"SECRET_MARKER":"SECRET_MARKER"},
        "unknown":"SECRET_MARKER"}}}"#;
    check(
        input(user, "{}", PRIVATE),
        "user",
        "codemode",
        "default",
        "default",
    );
}
