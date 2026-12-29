//! Offline comparisons of settings and skills, and isolated generations of MCP declarations.
//! A snapshot grants no installation authority. Reports omit private settings.
use crate::json::{Checked, decode_object};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[cfg(target_os = "linux")]
mod scan;
#[cfg(target_os = "linux")]
pub use scan::scan;

mod exposure;
pub use exposure::exposure;
#[cfg(target_os = "linux")]
mod render;
#[cfg(target_os = "linux")]
mod sandbox;
#[cfg(target_os = "linux")]
pub use sandbox::{SandboxAction, sandbox};

pub const MAX_INPUT: usize = 256 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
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

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Declaration {
    Absent,
    Declared,
    Disabled,
    Override,
    DisabledOverride,
}

fn pi_exposure(value: &Value) -> Option<&'static str> {
    match value.as_str()? {
        "codemode" | "codemode-deferred" => Some("codemode"),
        "deferred" => Some("deferred"),
        "direct" => Some("direct"),
        "hidden" => Some("hidden"),
        _ => None,
    }
}

// Only validate the declaration shape. Even a valid command is untrusted.
fn declaration(client: Dialect, entry: &Value, project: bool) -> Option<Declaration> {
    let fields = entry.as_object()?;
    if client == Dialect::PiV1
        && (fields
            .get("exposure")
            .is_some_and(|v| pi_exposure(v).is_none())
            || fields.get("toolExposure").is_some_and(|v| {
                !v.as_object()
                    .is_some_and(|tools| tools.values().all(|value| pi_exposure(value).is_some()))
            }))
    {
        return None;
    }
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
            Declaration::DisabledOverride
        } else {
            Declaration::Override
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
    Some(if disabled {
        Declaration::Disabled
    } else {
        Declaration::Declared
    })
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

#[derive(Serialize)]
struct Report {
    entries: usize,
    disabled: usize,
    kaji: Declaration,
}

// Keep native values separate from the report. Never serialize this pair.
struct Scope {
    report: Report,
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
    let mut kaji = Declaration::Absent;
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
            disabled += usize::from(matches!(
                state,
                Declaration::Disabled | Declaration::DisabledOverride
            ));
        }
    }
    Some(Scope {
        report: Report {
            entries,
            disabled,
            kaji,
        },
        entry: current,
    })
}

struct Snapshots {
    client: Dialect,
    user: Option<Scope>,
    project: Option<Scope>,
    conflict: bool,
}

fn envelope(bytes: &[u8]) -> Option<Value> {
    if bytes.len() > MAX_INPUT {
        return None;
    }
    decode_object(bytes)
}

fn dialect(envelope: &Value) -> Option<Dialect> {
    let dialect = envelope.get("dialect")?;
    dialect.as_str()?;
    Dialect::deserialize(dialect).ok()
}

fn snapshots(envelope: &Value) -> Option<Snapshots> {
    let client = dialect(envelope)?;
    let mut names = BTreeSet::new();
    let mut conflict = false;
    let mut read = |key: &str, project| match envelope.get(key) {
        Some(raw) => Some(Some(scope(
            client,
            raw,
            project,
            &mut names,
            &mut conflict,
        )?)),
        None => Some(None),
    };
    Some(Snapshots {
        client,
        user: read("user", false)?,
        project: read("project", true)?,
        conflict,
    })
}

fn inventory_input(envelope: &Value) -> Option<Snapshots> {
    let fields = envelope.as_object()?;
    if fields.len() < 2
        || fields
            .keys()
            .any(|k| !matches!(k.as_str(), "dialect" | "user" | "project"))
    {
        return None;
    }
    snapshots(envelope)
}

/// Count declarations without disclosing commands, names or credentials.
pub fn inventory(bytes: &[u8]) -> Option<Value> {
    Some(inventory_input(&envelope(bytes)?)?.inventory())
}

impl Snapshots {
    fn inventory(&self) -> Value {
        json!({
            "dialect": self.client,
            "user": self.user.as_ref().map(|s| &s.report),
            "project": self.project.as_ref().map(|s| &s.report),
            "name_conflict": self.conflict,
        })
    }

    fn source(&self) -> (&'static str, Option<Declaration>) {
        use Declaration::{Absent, Declared, Disabled, DisabledOverride, Override};

        let (Some(user), Some(project)) = (&self.user, &self.project) else {
            return ("incomplete", None);
        };
        match (user.report.kaji, project.report.kaji) {
            (Absent, Absent) => ("absent", None),
            (base, Absent) => ("user", Some(base)),
            (Absent, Override | DisabledOverride) => ("missing_base", None),
            (Absent, entry) => ("project", Some(entry)),
            (_, DisabledOverride) => ("user_with_override", Some(Disabled)),
            (base, Override) => {
                // Pi inherits the base flag when only tool exposure changes.
                let explicit = project.entry.as_ref().and_then(|v| v.get("enabled"));
                (
                    "user_with_override",
                    Some(if explicit.is_some() { Declared } else { base }),
                )
            }
            (_, entry) if matches!(self.client, Dialect::PiV1 | Dialect::OpencodeV2) => {
                ("project_replaces_user", Some(entry))
            }
            _ => ("ambiguous", None),
        }
    }
}

// The OpenCode V2 loader merges all direct files before any .opencode
// directories. The MCP plugin replaces a server by exact name in load order.
const LAYERS: [&str; 4] = ["user", "direct", "directories", "managed"];

fn layer_inputs<'a>(request: &'a Value, key: &str) -> Option<&'a Value> {
    let layers = request.get(key)?;
    if dialect(request)? != Dialect::OpencodeV2
        || request.as_object()?.len() != 2
        || layers.as_object()?.len() != LAYERS.len()
    {
        return None;
    }
    let mut count = 0;
    for group in LAYERS {
        count += layers[group].as_array()?.len();
    }
    (1..=32).contains(&count).then_some(layers)
}

fn resolve_layers(layers: &Value) -> Option<Value> {
    let mut names = BTreeSet::new();
    let mut conflict = false;
    let mut reports = json!({});
    let mut winner = ("absent", None, None);
    for group in LAYERS {
        let mut entries = Vec::new();
        for (index, input) in layers[group].as_array()?.iter().enumerate() {
            let parsed = scope(Dialect::OpencodeV2, input, false, &mut names, &mut conflict)?;
            if !matches!(parsed.report.kaji, Declaration::Absent) {
                winner = (group, Some(index), Some(parsed.report.kaji));
            }
            entries.push(parsed.report);
        }
        reports[group] = json!(entries);
    }
    let (source, index, declaration) = winner;
    Some(json!({
        "dialect": Dialect::OpencodeV2,
        "layers": reports,
        "source": source,
        "index": index,
        "declaration": declaration,
        "name_conflict": conflict,
    }))
}

/// Resolve the exact `kaji` declaration across supplied scopes. This cannot
/// establish project trust, effective policy or installation authority.
pub fn resolve(bytes: &[u8]) -> Option<Value> {
    let request = envelope(bytes)?;
    if request.get("layers").is_some() {
        return resolve_layers(layer_inputs(&request, "layers")?);
    }
    let input = inventory_input(&request)?;
    let (source, declaration) = input.source();
    Some(json!({
        "dialect": input.client,
        "source": source,
        "declaration": declaration,
        "name_conflict": input.conflict,
    }))
}

// The validated decoder sorts JSON maps, but Pi uses the first matching
// wildcard. Read these names from the original document for comparison.
fn ordered_json(text: &str) -> Option<jsonc_parser::ast::Value<'_>> {
    jsonc_parser::parse_to_ast(text, &Default::default(), &Default::default())
        .ok()?
        .value
}

fn pi_wildcards<'a>(entry: &'a jsonc_parser::ast::Object<'_>) -> impl Iterator<Item = &'a str> {
    entry
        .get_object("toolExposure")
        .into_iter()
        .flat_map(|tools| &tools.properties)
        .map(|property| property.name.as_str())
        .filter(|name| name.contains('*'))
}

#[derive(PartialEq)]
struct ComparedEntry<'a> {
    value: &'a Value,
    wildcards: Vec<String>,
}

impl<'a> ComparedEntry<'a> {
    fn new(value: &'a Value) -> Self {
        Self {
            value,
            wildcards: Vec::new(),
        }
    }

    fn read_order(&mut self, entry: &jsonc_parser::ast::Object<'_>) {
        self.wildcards = pi_wildcards(entry).map(str::to_owned).collect();
    }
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
    compare(bytes, false)
}

/// Include redacted change categories from base to project and from project
/// to the requested entry. Disagreeing consumers have no single requested diff.
pub fn diff(bytes: &[u8]) -> Option<Value> {
    compare(bytes, true)
}

fn compare(bytes: &[u8], show_changes: bool) -> Option<Value> {
    let envelope = envelope(bytes)?;
    let fields = envelope.as_object()?;
    if fields.len() != 5 {
        return None;
    }
    let Snapshots {
        client,
        user,
        project,
        conflict,
    } = snapshots(&envelope)?;
    let user = user?;
    let project = project?;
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
    let mut base = base.map(ComparedEntry::new);
    let mut live = live.map(ComparedEntry::new);
    let mut consumers: Vec<_> = consumers.iter().map(ComparedEntry::new).collect();
    if client == Dialect::PiV1 {
        let parsed = ordered_json(str::from_utf8(bytes).ok()?)?;
        let root = parsed.as_object()?;
        if let Some(base) = &mut base {
            base.read_order(root.get_object("base")?);
        }
        let desired = root.get_array("desired")?;
        if desired.elements.len() != consumers.len() {
            return None;
        }
        for (consumer, value) in consumers.iter_mut().zip(&desired.elements) {
            consumer.read_order(value.as_object()?);
        }
        if let Some(live) = &mut live {
            let project = ordered_json(fields.get("project")?.as_str()?)?;
            let entry = project
                .as_object()?
                .get_object("mcpServers")?
                .get_object("kaji")?;
            live.read_order(entry);
        }
    }
    let desired = consumers.first();
    let disagreement = consumers.iter().any(|entry| Some(entry) != desired);
    let action = if disagreement {
        "consumer_conflict"
    } else if conflict
        || user.entry.is_some()
        || live
            .as_ref()
            .is_some_and(|entry| declaration(client, entry.value, false).is_none())
    {
        "name_conflict"
    } else {
        change(base.as_ref(), live.as_ref(), desired)
    };
    let mut report = json!({"dialect":client, "action":action});
    if show_changes {
        report["local_changes"] = json!(changes(client, base.as_ref(), live.as_ref()));
        report["requested_changes"] =
            json!((!disagreement).then(|| changes(client, live.as_ref(), desired)));
    }
    Some(report)
}

fn change<T: PartialEq>(base: Option<&T>, live: Option<&T>, desired: Option<&T>) -> &'static str {
    if base.is_none() && live.is_some() {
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
    }
}

/// Preview one shared project skill from operator-staged directories.
/// Both clients must declare their intent, including a released claim.
/// Only accept requests from an operator allowed to read every named tree.
#[cfg(target_os = "linux")]
pub fn skill_preview(bytes: &[u8]) -> Option<Value> {
    let request = envelope(bytes)?;
    let desired = request.get("desired")?.as_object()?;
    if request.as_object()?.len() != 4 || desired.len() != 2 {
        return None;
    }
    let name = request.get("name")?.as_str()?;
    let snapshot = |key| match request.get(key)? {
        Value::Null => Some(None),
        path => path.as_str().map(Some),
    };
    let mut consumers = Vec::new();
    let mut hidden = false;
    let mut claim = |key| match desired.get(key)? {
        Value::Null => Some(None),
        Value::String(path) => {
            consumers.push(key);
            Some(Some(path.as_str()))
        }
        rule if rule == &json!({"hidden":true}) => {
            hidden = true;
            Some(None)
        }
        _ => None,
    };
    let [base, project, codex, pi] = crate::skills::staged(
        name,
        [
            snapshot("base")?,
            snapshot("project")?,
            claim("codex-v1")?,
            claim("pi-v1")?,
        ],
    )?;
    let action =
        if (hidden && !consumers.is_empty()) || (codex.is_some() && pi.is_some() && codex != pi) {
            "consumer_conflict"
        } else {
            change(base.as_ref(), project.as_ref(), codex.or(pi).as_ref())
        };
    Some(json!({"action": action, "consumers": consumers}))
}

// Only fixed labels can leave this comparison, including for unknown keys.
fn changes(
    client: Dialect,
    from: Option<&ComparedEntry<'_>>,
    to: Option<&ComparedEntry<'_>>,
) -> BTreeSet<&'static str> {
    use Dialect::{CodexV1, OpencodeV2, PiV1};

    let mut labels = BTreeSet::new();
    if from.is_some() != to.is_some() {
        labels.insert("presence");
    }
    let empty = serde_json::Map::new();
    let before = from
        .and_then(|entry| entry.value.as_object())
        .unwrap_or(&empty);
    let after = to
        .and_then(|entry| entry.value.as_object())
        .unwrap_or(&empty);
    let added = after.keys().filter(|key| !before.contains_key(*key));
    for key in before.keys().chain(added) {
        let (old, new) = (before.get(key), after.get(key));
        let wildcard_order_changed = client == PiV1
            && key == "toolExposure"
            && from.map(|entry| &entry.wildcards) != to.map(|entry| &entry.wildcards);
        if old == new && !wildcard_order_changed {
            continue;
        }
        let category = match (client, key.as_str()) {
            (OpencodeV2, "command") => {
                let mut left = old.and_then(Value::as_array).into_iter().flatten();
                let mut right = new.and_then(Value::as_array).into_iter().flatten();
                if left.next() != right.next() {
                    labels.insert("command");
                }
                if left.ne(right) {
                    labels.insert("arguments");
                }
                continue;
            }
            (_, "command") => "command",
            (_, "args") if client != OpencodeV2 => "arguments",
            (_, "url") => "endpoint",
            (_, "type") => "transport",
            (_, "enabled" | "disabled") => "enablement",
            (OpencodeV2, "environment") | (CodexV1, "env_vars") => "environment",
            (_, "env") if client != OpencodeV2 => "environment",
            (CodexV1, "http_headers" | "env_http_headers") => "headers",
            (_, "headers") if client != CodexV1 => "headers",
            (PiV1, "exposure" | "toolExposure") | (CodexV1, "enabled_tools" | "disabled_tools") => {
                "tools"
            }
            _ => "other",
        };
        labels.insert(category);
    }
    labels
}
