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
    #[serde(default)]
    payloads: Payloads,
}

fn valid_payloads(payloads: &Payloads) -> bool {
    payloads.len() <= 16
        && payloads.values().map(String::len).sum::<usize>() <= 8192
        && payloads.keys().all(|key| {
            (1..=64).contains(&key.len())
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
}

impl Program {
    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 65536 {
            return None;
        }
        // Check decoded keys before serde can collapse a duplicate into the map.
        let value = crate::model::stream::decode_object(raw.as_bytes())?;
        let program: Self = serde_json::from_value(value).ok()?;
        (program.source.len() <= 8192 && valid_payloads(&program.payloads)).then_some(program)
    }
}

/// Preserve source bytes. Only JSON encoding, map order and absent vs empty
/// payloads are equivalent for repeated calls.
pub(crate) fn fingerprint(raw: &str) -> Result<String, &'static str> {
    let program = Program::parse(raw).ok_or("invalid_program")?;
    let mut hash = blake3::Hasher::new_derive_key("kaji-rust/1 fabric_exec inputs 1");
    serde_json::to_writer(&mut hash, &program).map_err(|_| "invalid_program")?;
    Ok(hash.finalize().to_hex().to_string())
}

/// Compile before accepting any sibling. Only bounded compiler-owned
/// diagnostics can leave this boundary, never the submitted source.
pub(crate) fn validate(raw: &str) -> Result<ir::Image, Option<crate::session::Diagnostic>> {
    let program = Program::parse(raw).ok_or(None)?;
    check::compile_with_payloads(&program.source, program.payloads).map_err(|e| {
        Some(crate::session::Diagnostic {
            code: e.code.into(),
            start: e.range.start,
            end: e.range.end,
            expected: e.expected.into(),
            hint: e.hint.into(),
        })
    })
}
