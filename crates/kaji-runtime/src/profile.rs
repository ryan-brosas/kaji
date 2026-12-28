//! Offline comparisons of supplied MCP declarations. A snapshot carries no
//! installation authority. No paths, commands or server names leave this module.
use crate::json::{Checked, decode_object};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const MAX_INPUT: usize = 256 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Dialect {
    ClaudeCodeV1,
    CodexV1,
    OpencodeV2,
    PiV1,
}

fn document(client: Dialect, text: &str) -> Option<Value> {
    match client {
        Dialect::CodexV1 => toml::from_str(text).ok(),
        Dialect::OpencodeV2 => {
            // Only comments and trailing commas extend ordinary JSON.
            let options = jsonc_parser::ParseOptions {
                allow_comments: true,
                allow_trailing_commas: true,
                allow_loose_object_property_names: false,
                allow_missing_commas: false,
                allow_single_quoted_strings: false,
                allow_hexadecimal_numbers: false,
                allow_unary_plus_numbers: false,
                allow_bare_decimal_point_numbers: false,
                allow_non_finite_numbers: false,
                allow_extended_string_escapes: false,
            };
            jsonc_parser::parse_to_serde_value::<Checked>(text, &options).ok()?;
            jsonc_parser::parse_to_serde_value(text, &options).ok()
        }
        _ => decode_object(text.as_bytes()),
    }
}

fn nonempty(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

// Only validate the declaration shape. Even a valid command is untrusted.
fn declaration(client: Dialect, entry: &Value, project: bool) -> Option<&'static str> {
    let fields = entry.as_object()?;
    let disabled = match (client, fields.get("enabled"), fields.get("disabled")) {
        (_, None, None) => false,
        (Dialect::OpencodeV2, None, Some(flag)) => flag.as_bool()?,
        (Dialect::PiV1 | Dialect::CodexV1, Some(flag), None) => !flag.as_bool()?,
        _ => return None,
    };
    let command = fields.get("command");
    let url = fields.get("url");
    if client == Dialect::PiV1
        && project
        && command.is_none()
        && url.is_none()
        && !fields.is_empty()
        && fields
            .keys()
            .all(|key| matches!(key.as_str(), "enabled" | "exposure" | "toolExposure"))
    {
        return Some(if disabled {
            "disabled_override"
        } else {
            "override"
        });
    }
    match (command, url) {
        (Some(cmd), None) if client == Dialect::OpencodeV2 => {
            let argv = cmd.as_array()?;
            if entry["type"] != "local"
                || !nonempty(argv.first()?)
                || !argv.iter().all(Value::is_string)
            {
                return None;
            }
        }
        (Some(cmd), None) if nonempty(cmd) => {
            if fields.get("type").is_some_and(|t| t != "stdio")
                || fields.get("args").is_some_and(|args| {
                    !args
                        .as_array()
                        .is_some_and(|a| a.iter().all(Value::is_string))
                })
            {
                return None;
            }
        }
        (None, Some(url)) if nonempty(url) => {
            let kind = fields.get("type");
            match client {
                Dialect::OpencodeV2 if entry["type"] != "remote" => return None,
                Dialect::ClaudeCodeV1
                    if !matches!(entry["type"].as_str(), Some("http" | "sse")) =>
                {
                    return None;
                }
                Dialect::PiV1 | Dialect::CodexV1 if kind.is_some_and(|t| t != "http") => {
                    return None;
                }
                _ => {}
            }
        }
        _ => return None,
    }
    Some(if disabled { "disabled" } else { "declared" })
}

fn normalize(client: Dialect, name: &str) -> Option<String> {
    if name.trim().is_empty() || !name.is_ascii() || name.chars().any(char::is_control) {
        return None;
    }
    Some(match client {
        Dialect::PiV1 => {
            if !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            {
                return None;
            }
            name.replace('-', "_")
        }
        Dialect::OpencodeV2 => name.replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "_"),
        _ => name.to_owned(),
    })
}

// Keep native values separate from the report. Never serialize this pair.
struct Scope {
    report: Value,
    entry: Option<Value>,
}

fn scope(
    client: Dialect,
    raw: &Value,
    project: bool,
    names: &mut BTreeSet<String>,
    conflict: &mut bool,
) -> Option<Scope> {
    let mut doc = document(client, raw.as_str()?)?;
    let root = doc.as_object_mut()?;
    let key = match client {
        Dialect::CodexV1 => "mcp_servers",
        Dialect::OpencodeV2 => "mcp",
        _ => "mcpServers",
    };
    if ["mcpServers", "mcp_servers", "mcp"]
        .into_iter()
        .any(|k| k != key && root.contains_key(k))
    {
        return None;
    }
    let mut kaji = "absent";
    let mut current = None;
    let mut entries = 0;
    let mut disabled = 0;
    if let Some(section) = root.get_mut(key) {
        let servers = if client == Dialect::OpencodeV2 {
            if section.get("kaji").is_some() {
                return None;
            }
            section.get_mut("servers")?
        } else {
            section
        };
        for (name, entry) in servers.as_object_mut()? {
            let normalized = normalize(client, name)?;
            *conflict |= !names.insert(normalized);
            let state = declaration(client, entry, project)?;
            if name == "kaji" {
                kaji = state;
                current = Some(entry.take());
            }
            entries += 1;
            disabled += usize::from(state.starts_with("disabled"));
        }
    }
    Some(Scope {
        report: json!({"entries":entries, "disabled":disabled, "kaji":kaji}),
        entry: current,
    })
}

/// Inspect one private JSON envelope. Reject unsupported dialects and
/// ambiguous input as a whole. The report contains only fixed labels,
/// counts and a warning for overlapping or colliding names.
pub fn inventory(bytes: &[u8]) -> Option<Value> {
    if bytes.len() > MAX_INPUT {
        return None;
    }
    let envelope = decode_object(bytes)?;
    let fields = envelope.as_object()?;
    if fields.len() < 2
        || fields
            .keys()
            .any(|k| !matches!(k.as_str(), "dialect" | "user" | "project"))
    {
        return None;
    }
    let dialect = fields.get("dialect")?;
    let client = Dialect::deserialize(dialect).ok()?;
    let dialect = dialect.as_str()?;
    let mut names = BTreeSet::new();
    let mut conflict = false;
    let mut report = |key: &str, project| match fields.get(key) {
        Some(raw) => Some(scope(client, raw, project, &mut names, &mut conflict)?.report),
        None => Some(Value::Null),
    };
    let user = report("user", false)?;
    let project = report("project", true)?;
    Some(json!({"dialect":dialect, "user":user, "project":project, "name_conflict":conflict}))
}

// Compare the entire entry, including unknown fields. Reject values that
// can collapse during conversion to JSON (rounded numbers and TOML dates).
fn comparable(client: Dialect, value: &Value) -> bool {
    match value {
        Value::Object(fields) => {
            (client != Dialect::CodexV1 || !fields.contains_key("$__toml_private_datetime"))
                && fields.values().all(|v| comparable(client, v))
        }
        Value::Array(items) => items.iter().all(|v| comparable(client, v)),
        Value::String(_) | Value::Bool(_) => true,
        Value::Number(n) => n.is_i64(),
        Value::Null => false,
    }
}

/// Preview the project `kaji` entry against a caller-supplied base. Neither
/// the base nor this report establishes ownership or grants write access.
pub fn preview(bytes: &[u8]) -> Option<Value> {
    if bytes.len() > MAX_INPUT {
        return None;
    }
    let envelope = decode_object(bytes)?;
    let fields = envelope.as_object()?;
    if fields.len() != 5 {
        return None;
    }
    let dialect = fields.get("dialect")?;
    let client = Dialect::deserialize(dialect).ok()?;
    let dialect = dialect.as_str()?;
    let mut names = BTreeSet::new();
    let mut conflict = false;
    let user = scope(
        client,
        fields.get("user")?,
        false,
        &mut names,
        &mut conflict,
    )?;
    let project = scope(
        client,
        fields.get("project")?,
        true,
        &mut names,
        &mut conflict,
    )?;
    let live = project.entry.as_ref();
    let base = match fields.get("base")? {
        Value::Null => None,
        value => Some(value),
    };
    let consumers = fields.get("desired")?.as_array()?;
    for entry in base.into_iter().chain(consumers) {
        // Consumers and the base must supply full declarations, never
        // partial Pi overrides that depend on another scope.
        declaration(client, entry, false)?;
        if !comparable(client, entry) {
            return None;
        }
    }
    if live.is_some_and(|entry| !comparable(client, entry)) {
        return None;
    }
    let desired = consumers.first();
    let action = if consumers.iter().any(|entry| Some(entry) != desired) {
        "consumer_conflict"
    } else if conflict
        || user.entry.is_some()
        || live.is_some_and(|entry| declaration(client, entry, false).is_none())
    {
        "name_conflict"
    } else if base.is_none() && live.is_some() {
        "unowned"
    } else if base != live {
        "local_change"
    } else if live == desired {
        "keep"
    } else if live.is_none() {
        "install"
    } else if desired.is_none() {
        "remove"
    } else {
        "replace"
    };
    Some(json!({"dialect":dialect, "action":action}))
}
