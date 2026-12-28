//! Resolve one raw tool name from supplied Pi declarations only.
use super::{Declaration, Dialect, Snapshots, envelope, pi_exposure, snapshots};
use serde_json::{Value, json};

// Pi's wildcard is a literal glob: only `*` is special. Tool names are
// restricted to printable ASCII so this also matches JavaScript's regex rules.
fn pi_pattern_matches(pattern: &str, tool: &str) -> bool {
    let (pattern, tool) = (pattern.as_bytes(), tool.as_bytes());
    let (mut p, mut t, mut star, mut retry) = (0, 0, None, 0);
    while t < tool.len() {
        if p < pattern.len() && pattern[p] != b'*' && pattern[p] == tool[t] {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            p += 1;
            retry = t;
        } else if let Some(previous) = star {
            retry += 1;
            t = retry;
            p = previous + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|byte| *byte == b'*')
}

fn pi_inherited_object_key(tool: &str) -> bool {
    matches!(
        tool,
        "constructor"
            | "__defineGetter__"
            | "__defineSetter__"
            | "hasOwnProperty"
            | "__lookupGetter__"
            | "__lookupSetter__"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "toString"
            | "valueOf"
            | "__proto__"
            | "toLocaleString"
    )
}

impl Snapshots {
    fn pi_field(&self, source: &str, field: &str) -> Option<(&Value, &'static str)> {
        let user = || self.user.as_ref()?.entry.as_ref()?.get(field);
        let project = || self.project.as_ref()?.entry.as_ref()?.get(field);
        match source {
            "user" => user().map(|value| (value, "user")),
            "project" | "project_replaces_user" => project().map(|value| (value, "project")),
            "user_with_override" => project()
                .map(|value| (value, "project"))
                .or_else(|| user().map(|value| (value, "user"))),
            _ => None,
        }
    }
}

// The normal decoder already validated the whole document and rejected
// duplicate keys. Read the original field order because JSON maps sort keys.
fn configured(
    snapshots: &Snapshots,
    input: &Value,
    source: &str,
    tool: &str,
) -> Option<(&'static str, &'static str, &'static str)> {
    let rules = snapshots.pi_field(source, "toolExposure");
    if let Some((value, origin)) = rules
        && let Some(exact) = value.get(tool)
    {
        return Some((pi_exposure(exact)?, "exact", origin));
    }
    // Pi indexes a JavaScript object. An inherited property can preempt
    // its wildcard lookup even if the server supplies no overrides.
    if pi_inherited_object_key(tool) {
        return None;
    }
    if let Some((map, origin)) = rules {
        let raw = input.get(origin)?.as_str()?;
        let doc = jsonc_parser::parse_to_ast(raw, &Default::default(), &Default::default())
            .ok()?
            .value?;
        let entries = doc
            .as_object()?
            .get_object("mcpServers")?
            .get_object("kaji")?
            .get_object("toolExposure")?;
        for property in &entries.properties {
            let pattern = property.name.as_str();
            if pattern.contains('*') && pi_pattern_matches(pattern, tool) {
                return Some((pi_exposure(map.get(pattern)?)?, "wildcard", origin));
            }
        }
    }
    if let Some((value, origin)) = snapshots.pi_field(source, "exposure") {
        return Some((pi_exposure(value)?, "server", origin));
    }
    Some(("codemode", "default", "default"))
}

/// Report the configured Pi exposure of one supplied raw tool name. This
/// cannot establish client trust, installation, tool presence or availability.
pub fn exposure(bytes: &[u8]) -> Option<Value> {
    let input = envelope(bytes)?;
    let fields = input.as_object()?;
    if fields.len() < 3
        || fields
            .keys()
            .any(|k| !matches!(k.as_str(), "dialect" | "user" | "project" | "tool"))
    {
        return None;
    }
    let tool = fields.get("tool")?.as_str()?;
    if tool.is_empty() || tool.len() > 128 || !tool.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return None;
    }
    let snapshots = snapshots(&input)?;
    if snapshots.client != Dialect::PiV1 {
        return None;
    }
    let (source, declaration) = snapshots.source();
    let (exposure, reason, origin) = match (source, declaration) {
        ("absent", _) => (None, "missing", None),
        (_, Some(Declaration::Disabled)) => (None, "disabled", None),
        (_, Some(Declaration::Declared)) => {
            let (value, reason, origin) = configured(&snapshots, &input, source, tool)?;
            (Some(value), reason, Some(origin))
        }
        _ => (None, "unknown", None),
    };
    Some(json!({
        "dialect": snapshots.client,
        "source": source,
        "declaration": declaration,
        "name_conflict": snapshots.conflict,
        "exposure": exposure,
        "reason": reason,
        "origin": origin,
    }))
}
