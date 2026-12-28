pub(crate) mod check;
pub(crate) mod execute;
pub(crate) mod ir;
#[cfg(test)]
mod tests;
pub(crate) mod vm;

type Payloads = std::collections::BTreeMap<String, String>;

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Program {
    source: String,
    #[serde(default, alias = "strings")]
    payloads: Payloads,
}

pub(crate) fn valid_payloads(payloads: &Payloads) -> bool {
    payloads.len() <= 16
        && payloads.values().map(String::len).sum::<usize>() <= 8192
        && payloads.keys().all(|key| valid_payload_key(key))
}

/// Check the name of an input before requesting its value.
pub fn valid_payload_key(key: &str) -> bool {
    (1..=64).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

impl Program {
    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 65536 {
            return None;
        }
        // Check decoded keys before serde can collapse a duplicate into the map.
        use crate::model::stream::decode_object;
        let mut value = decode_object(raw.as_bytes())?;
        // Fabric accepts maps serialized once or twice. Decode only the
        // container. Individual strings are always data, even JSON or code.
        for field in ["payloads", "strings"] {
            if let Some(text) = value[field].as_str() {
                let inner;
                let map = if text.trim_start().starts_with('"') {
                    inner = serde_json::from_str::<String>(text).ok()?;
                    inner.as_str()
                } else {
                    text
                };
                value[field] = decode_object(map.as_bytes())?;
            }
        }
        let program: Self = serde_json::from_value(value).ok()?;
        (program.source.len() <= 8192 && valid_payloads(&program.payloads)).then_some(program)
    }
}

/// Preserve source bytes. Equivalent payload maps share a repeat counter
/// regardless of field spelling, JSON encoding, order or absent vs empty.
pub(crate) fn fingerprint(raw: &str) -> Result<String, &'static str> {
    let program = Program::parse(raw).ok_or("invalid_program")?;
    let mut hash = blake3::Hasher::new_derive_key("kaji-rust/1 fabric_exec inputs 1");
    serde_json::to_writer(&mut hash, &program).map_err(|_| "invalid_program")?;
    Ok(hash.finalize().to_hex().to_string())
}

#[cfg(test)]
pub(crate) fn validate(raw: &str) -> Result<ir::Image, Option<crate::session::Diagnostic>> {
    validate_for(raw, None)
}

/// Compile before accepting any sibling. Only bounded compiler-owned
/// diagnostics can leave this boundary, never the submitted source.
pub(crate) fn validate_for(
    raw: &str,
    trace: Option<&str>,
) -> Result<ir::Image, Option<crate::session::Diagnostic>> {
    let program = Program::parse(raw).ok_or(None)?;
    match trace {
        Some(trace) => check::compile_inspector(&program.source, program.payloads, trace),
        None => check::compile_with_payloads(&program.source, program.payloads),
    }
    .map_err(|e| {
        Some(crate::session::Diagnostic {
            code: e.code.into(),
            start: e.range.start,
            end: e.range.end,
            expected: e.expected.into(),
            hint: e.hint.into(),
        })
    })
}
