//! Optional navigation hints on a fresh Zro file listing. No body text or
//! filesystem paths from the model are used to look up source.
use crate::actions::Inspector;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use serde_json::{Value, json};

// Leave room for provider framing while retaining whole tool exchanges.
pub(crate) const PROJECTION_LIMIT: usize = 6400;

// Show top-level functions and match fallback positions without including
// bodies, comments or literal values. The caller must still read the file.
fn hints(source: &str, prompt: &str) -> Vec<Value> {
    let Ok(tokens) = source.parse::<TokenStream>() else {
        return Vec::new();
    };
    let lines: Vec<_> = source.lines().collect();
    let requested = prompt
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .collect::<std::collections::BTreeSet<_>>();
    let mut out = Vec::new();
    let mut add = |name: &str, query: &str, line: usize, end: usize, kind: &str| {
        if !lines
            .get(line.saturating_sub(1))
            .is_some_and(|s| s.contains(query))
        {
            return;
        }
        let count = (end - line + 1).min(8);
        let mut hint = json!({"block":name,"line":line,"count":count,"kind":kind});
        if end - line >= 8 {
            hint["partial"] = json!(true);
        }
        out.push(hint);
    };
    let mut tokens = tokens.into_iter();
    while let Some(t) = tokens.next() {
        if !matches!(&t, TokenTree::Ident(i) if i=="fn") {
            continue;
        }
        let Some(TokenTree::Ident(name)) = tokens.next() else {
            continue;
        };
        let Some(TokenTree::Group(body)) = tokens
            .by_ref()
            .find(|t| matches!(t, TokenTree::Group(g) if g.delimiter()==Delimiter::Brace))
        else {
            break;
        };
        let name = name.to_string();
        if name.len() <= 64 && name.is_ascii() {
            add(
                &name,
                "fn",
                t.span().start().line,
                body.span_close().end().line,
                "function",
            );
        }
        for token in body.stream() {
            let TokenTree::Group(block) = token else {
                continue;
            };
            if block.delimiter() != Delimiter::Brace {
                continue;
            }
            let items: Vec<_> = block.stream().into_iter().collect();
            for arm in items.windows(4) {
                if let [
                    TokenTree::Ident(i),
                    TokenTree::Punct(eq),
                    TokenTree::Punct(gt),
                    TokenTree::Group(branch),
                ] = arm
                    && i == "_"
                    && eq.as_char() == '='
                    && gt.as_char() == '>'
                    && branch.delimiter() == Delimiter::Brace
                {
                    add(
                        &name,
                        "_ => {",
                        i.span().start().line,
                        branch.span_close().end().line,
                        "match fallback",
                    );
                }
            }
        }
    }
    if out.len() > 16 {
        out.sort_by_key(|entry| !requested.contains(entry["block"].as_str().unwrap_or_default()));
        out.truncate(16);
    }
    out
}

pub(crate) fn annotate(
    inspector: &mut Inspector,
    bytes: Vec<u8>,
    prompt: &str,
) -> Result<Vec<u8>, &'static str> {
    let mut projection: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid_projection")?;
    let messages = projection["messages"]
        .as_array_mut()
        .ok_or("invalid_projection")?;
    let mut remaining = 8;
    let mut changed = false;
    for msg in messages
        .iter_mut()
        .rev()
        .take_while(|m| m["role"] == "tool")
    {
        let mut result: Value =
            serde_json::from_str(msg["content"].as_str().ok_or("invalid_projection")?)
                .map_err(|_| "invalid_projection")?;
        let guest = result["Ok"].is_array();
        let Some(files) = (if guest {
            result["Ok"].as_array_mut()
        } else {
            result["items"].as_array_mut()
        }) else {
            continue;
        };
        for file in files {
            if remaining == 0 {
                break;
            }
            if file["start"] != 0 || file["end"] != 0 {
                continue;
            }
            let Some(id) = file["handle"].as_str() else {
                continue;
            };
            let Some(source) = inspector
                .discovered_rust(id)
                .map_err(|_| "evidence_revoked")?
            else {
                continue;
            };
            remaining -= 1;
            let entries = hints(&source, prompt);
            if !entries.is_empty() {
                file["rust_outline"] = Value::Array(entries);
                changed = true;
            }
        }
        msg["content"] = Value::String(result.to_string());
    }
    if changed {
        let annotated = serde_json::to_vec(&projection).map_err(|_| "invalid_projection")?;
        if annotated.len() <= PROJECTION_LIMIT {
            return Ok(annotated);
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_hints_do_not_disclose_arguments() {
        let blocks = hints(
            r#"
fn launch() { Command::new("sensitive").output(); }
fn use_helper() { assert!(launch()); }
fn unrelated() { let x = "launch()"; }"#,
            "",
        );
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[1]["kind"], "function");
        assert_eq!(blocks[1]["block"], "use_helper");
        assert!(!json!(blocks).to_string().contains("sensitive"));
    }

    #[test]
    fn only_real_symbols_and_positions_are_included() {
        let source = r##"/*
fn hidden_comment() {
*/
const S: &str = r#"
fn hidden_string() {
"#;
fn start() {
    match input {
        _ => {
            secret_body();
        }
    }
}
fn longer() {








}
"##;
        let direct = hints(source, "Which block in start?");
        assert_eq!(direct.len(), 3);
        assert_eq!(
            direct[0],
            json!({"block":"start","line":7,"count":7,"kind":"function"})
        );
        assert_eq!(
            direct[1],
            json!({"block":"start","line":9,"count":3,"kind":"match fallback"})
        );
        let guest = hints(source, "Show start and longer()");
        assert_eq!(guest.len(), 3);
        assert_eq!(guest[2]["count"], 8);
        assert_eq!(guest[2]["partial"], true);
        let text = json!(guest).to_string();
        for marker in ["hidden_", "secret_body", "handle"] {
            assert!(!text.contains(marker));
        }
        assert!(hints("fn malformed( {", "").is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_current_small_discoveries_can_supply_navigation() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("lib.rs");
        std::fs::write(&file, "fn small() {}").unwrap();
        std::fs::write(root.path().join("large.rs"), " ".repeat(16385)).unwrap();
        std::fs::write(root.path().join("private.rs"), "fn unrelated() {}").unwrap();
        let mut inspector =
            Inspector::open(root.path(), vec!["lib.rs".into(), "large.rs".into()]).unwrap();
        let page = inspector.execute("find", r#"{"glob":"**/*.rs"}"#).unwrap();
        assert_eq!(page.items.len(), 2);
        assert!(inspector.discovered_rust("private.rs").unwrap().is_none());
        assert!(
            inspector
                .discovered_rust(&page.items[0].handle)
                .unwrap()
                .is_none()
        );
        let id = &page.items[1].handle;
        assert_eq!(
            inspector.discovered_rust(id).unwrap().as_deref(),
            Some("fn small() {}")
        );
        std::fs::write(&file, "fn changed() {}").unwrap();
        assert!(inspector.discovered_rust(id).is_err());
    }
}

#[cfg(test)]
#[test]
fn requested_symbols_take_priority_within_the_outline_limit() {
    let source = (0..20)
        .map(|i| format!("fn step{i}() {{}}\n"))
        .collect::<String>();
    let blocks = hints(&source, "What does step19 do?");
    assert_eq!(blocks.len(), 16);
    assert_eq!(blocks[0]["block"], "step19");
    assert_eq!(blocks[0]["line"], 20);
}
