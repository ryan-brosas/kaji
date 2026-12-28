//! Render one isolated project declaration from bounded, explicit inputs.
use super::{Declaration, Dialect, MAX_INPUT, dialect, envelope, scope};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(super) fn location(client: Dialect) -> &'static str {
    match client {
        Dialect::ClaudeCodeV1 => ".mcp.json",
        Dialect::CodexV1 => ".codex/config.toml",
        Dialect::OpencodeV2 => "opencode.jsonc",
        Dialect::PiV1 => ".pi/mcp.json",
    }
}

fn path(value: &str, absolute: bool) -> bool {
    if value.len() > 4095
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'/' | b'-'))
    {
        return false;
    }
    let components = if absolute {
        match value.strip_prefix('/') {
            Some(components) => components,
            None => return false,
        }
    } else {
        // The MCP command's file validator also rejects a leading option marker.
        if value.starts_with('-') {
            return false;
        }
        value
    };
    components.split('/').all(|component| {
        !matches!(component, "" | "." | "..") && (absolute || !component.starts_with('.'))
    })
}

pub(super) fn render(request: &[u8]) -> Option<(Dialect, Vec<u8>)> {
    let input = envelope(request)?;
    let fields = input.as_object()?;
    if fields.len() != 4 {
        return None;
    }
    let client = dialect(&input)?;
    let executable = fields.get("executable")?.as_str()?;
    let manifest = fields.get("manifest")?.as_str()?;
    let files = fields.get("files")?.as_array()?;
    if !path(executable, true) || !path(manifest, true) || !(1..=32).contains(&files.len()) {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut args = vec!["mcp", "profile", manifest];
    for file in files {
        let file = file.as_str()?;
        if !path(file, false) || !seen.insert(file) {
            return None;
        }
        args.extend(["--file", file]);
    }

    let entry = if client == Dialect::OpencodeV2 {
        let command: Vec<_> = std::iter::once(executable)
            .chain(args.iter().copied())
            .collect();
        json!({"type":"local", "command":command})
    } else {
        json!({"command":executable, "args":args})
    };
    let output = match client {
        Dialect::CodexV1 => format!(
            "[mcp_servers.kaji]\ncommand = {}\nargs = {}\n",
            serde_json::to_string(executable).ok()?,
            serde_json::to_string(&args).ok()?,
        ),
        _ => {
            let doc = match client {
                Dialect::OpencodeV2 => json!({"mcp":{"servers":{"kaji":entry}}}),
                _ => json!({"mcpServers":{"kaji":entry}}),
            };
            format!("{}\n", serde_json::to_string_pretty(&doc).ok()?)
        }
    };
    let bytes = output.into_bytes();
    if bytes.len() > MAX_INPUT || declaration(client, &bytes)? != entry {
        return None;
    }
    Some((client, bytes))
}

pub(super) fn declaration(client: Dialect, bytes: &[u8]) -> Option<Value> {
    let mut names = BTreeSet::new();
    let mut conflict = false;
    let parsed = scope(
        client,
        &Value::String(String::from_utf8(bytes.to_vec()).ok()?),
        true,
        &mut names,
        &mut conflict,
    )?;
    if conflict
        || parsed.report.entries != 1
        || parsed.report.disabled != 0
        || !matches!(parsed.report.kaji, Declaration::Declared)
    {
        return None;
    }
    parsed.entry
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::document;

    fn request(client: &str) -> Value {
        json!({
            "dialect":client,
            "executable":"/opt/kaji",
            "manifest":"/private/catalog.json",
            "files":["src/lib.rs", "tests/example-1.rs"]
        })
    }

    fn render_value(input: &Value) -> Option<(Dialect, Vec<u8>)> {
        render(&serde_json::to_vec(input).unwrap())
    }

    #[test]
    fn renders_exact_native_entries_for_all_four_clients() {
        for (name, expected_location) in [
            ("claude-code-v1", ".mcp.json"),
            ("codex-v1", ".codex/config.toml"),
            ("opencode-v2", "opencode.jsonc"),
            ("pi-v1", ".pi/mcp.json"),
        ] {
            let input = request(name);
            let (client, output) = render_value(&input).unwrap();
            assert_eq!(location(client), expected_location);
            assert_eq!(render_value(&input).unwrap().1, output);
            let parsed = document(client, std::str::from_utf8(&output).unwrap()).unwrap();
            let args = json!([
                "mcp",
                "profile",
                "/private/catalog.json",
                "--file",
                "src/lib.rs",
                "--file",
                "tests/example-1.rs"
            ]);
            let expected = match client {
                Dialect::CodexV1 => {
                    json!({"mcp_servers":{"kaji":{"command":"/opt/kaji", "args":args}}})
                }
                Dialect::OpencodeV2 => json!({"mcp":{"servers":{"kaji":{
                    "type":"local", "command":["/opt/kaji", "mcp", "profile",
                        "/private/catalog.json", "--file", "src/lib.rs", "--file",
                        "tests/example-1.rs"]
                }}}}),
                _ => json!({"mcpServers":{"kaji":{"command":"/opt/kaji", "args":args}}}),
            };
            assert_eq!(parsed, expected, "{name}");
        }
    }

    #[test]
    fn rejects_unexpected_or_ambiguous_request_shapes() {
        let valid = request("claude-code-v1");
        for (key, value) in [
            ("dialect", json!("opencode-v1")),
            ("dialect", json!(null)),
            ("executable", json!(3)),
            ("manifest", json!(null)),
            ("files", json!("src/lib.rs")),
            ("files", json!([null])),
            ("env", json!({})),
            ("args", json!(["--unsafe"])),
        ] {
            let mut input = valid.clone();
            input[key] = value;
            assert!(render_value(&input).is_none(), "{key}");
        }
        for key in ["dialect", "executable", "manifest", "files"] {
            let mut input = valid.clone();
            input.as_object_mut().unwrap().remove(key);
            assert!(render_value(&input).is_none(), "{key}");
        }
        for raw in [
            r#"{"dialect":"pi-v1","dialect":"pi-v1","executable":"/kaji","manifest":"/m","files":["f"]}"#,
            r#"{"dialect":"pi-v1","dial\u0065ct":"pi-v1","executable":"/kaji","manifest":"/m","files":["f"]}"#,
            "[]",
            "{",
        ] {
            assert!(render(raw.as_bytes()).is_none(), "{raw}");
        }
    }

    #[test]
    fn rejects_unsafe_or_nonportable_paths() {
        let valid = request("codex-v1");
        for key in ["executable", "manifest"] {
            for bad in [
                "", "relative", "/", "//a", "/a/", "/a//b", "/./a", "/a/../b", "/a b", "/a\\b",
                "/$HOME/a", "/a*", "/é", "/a\n",
            ] {
                let mut input = valid.clone();
                input[key] = json!(bad);
                assert!(render_value(&input).is_none(), "{key}: {bad:?}");
            }
        }
        for bad in [
            "",
            "/a",
            ".",
            "..",
            "./a",
            "a/.",
            "a/../b",
            "a//b",
            "a/",
            ".git/config",
            "src/.hidden",
            "-file",
            "--file",
            "a b",
            "a\\b",
            "${HOME}",
            "a*",
            "é",
            "a\n",
        ] {
            let mut input = valid.clone();
            input["files"] = json!([bad]);
            assert!(render_value(&input).is_none(), "{bad:?}");
        }
        let mut input = valid;
        input["executable"] = json!("/opt/.private/kaji");
        input["manifest"] = json!("/private/.catalog.json");
        assert!(render_value(&input).is_some());
    }

    #[test]
    fn bounds_paths_grants_and_the_request() {
        let mut input = request("pi-v1");
        input["files"] = json!([]);
        assert!(render_value(&input).is_none());
        input["files"] = json!(["same", "same"]);
        assert!(render_value(&input).is_none());
        input["files"] = json!((0..32).map(|i| format!("src/{i}.rs")).collect::<Vec<_>>());
        assert!(render_value(&input).is_some());
        input["files"] = json!((0..33).map(|i| format!("src/{i}.rs")).collect::<Vec<_>>());
        assert!(render_value(&input).is_none());
        input["files"] = json!(["a".repeat(4095)]);
        input["executable"] = json!(format!("/{}", "a".repeat(4094)));
        input["manifest"] = json!(format!("/{}", "b".repeat(4094)));
        assert!(render_value(&input).is_some());
        for key in ["executable", "manifest"] {
            let mut too_long = input.clone();
            too_long[key] = json!(format!("/{}", "a".repeat(4095)));
            assert!(render_value(&too_long).is_none(), "{key}");
        }
        input["files"] = json!(["a".repeat(4096)]);
        assert!(render_value(&input).is_none());

        let mut raw = serde_json::to_vec(&request("pi-v1")).unwrap();
        raw.resize(MAX_INPUT, b' ');
        assert!(render(&raw).is_some());
        raw.push(b' ');
        assert!(render(&raw).is_none());
    }
}
