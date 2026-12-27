pub(crate) mod check;
pub(crate) mod execute;
pub(crate) mod ir;
pub(crate) mod vm;

/// Compile before accepting any sibling. Only bounded compiler-owned
/// diagnostics can leave this boundary, never the submitted source.
pub(crate) fn validate(raw: &str) -> Result<ir::Image, Option<crate::session::Diagnostic>> {
    let program: execute::Program = serde_json::from_str(raw).map_err(|_| None)?;
    check::compile(&program.source).map_err(|e| {
        Some(crate::session::Diagnostic {
            code: e.code.into(),
            start: e.range.start,
            end: e.range.end,
            expected: e.expected.into(),
            hint: e.hint.into(),
        })
    })
}
