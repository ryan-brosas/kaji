//! Optional navigation hints on a fresh Zro file listing. No body text or
//! filesystem paths from the model are used to look up source.
use crate::actions::Inspector;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use serde_json::{Value, json};

// Reserve space for the Zro system prompt, tool descriptions and wire fields.
pub(crate) const PROJECTION_LIMIT: usize = 5400;

// Detect calls to a local launcher in shallow expressions (including
// assertion arguments) without rendering literals or recursing arbitrarily.
fn invokes(tokens: TokenStream, launchers: &[String], depth: u8) -> bool {
    let mut iter = tokens.into_iter().peekable();
    while let Some(token) = iter.next() {
        match token {
            TokenTree::Ident(id)
                if launchers.iter().any(|name| id == name.as_str())
                    && matches!(iter.peek(),Some(TokenTree::Group(g)) if g.delimiter()==Delimiter::Parenthesis) =>
            {
                return true;
            }
            TokenTree::Group(g) if depth > 0 && invokes(g.stream(), launchers, depth - 1) => {
                return true;
            }
            _ => {}
        }
    }
    false
}

// Keep only requested functions and short CLI navigation points. Other
// symbols are discoverable through ordinary searches. Hints never cite code.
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
        if out.len() >= 16
            || !lines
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
    let mut launchers = Vec::new();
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
            let body_tokens: Vec<_> = body.stream().into_iter().collect();
            let launches = body_tokens.windows(5).any(|w| matches!(w,
                [TokenTree::Ident(c), TokenTree::Punct(a), TokenTree::Punct(b), TokenTree::Ident(n), TokenTree::Group(g)]
                if c=="Command" && a.as_char()==':' && b.as_char()==':' && n=="new" && g.delimiter()==Delimiter::Parenthesis));
            let process = invokes(body.stream(), &launchers, 4);
            if launches {
                launchers.push(name.clone());
            }
            let line = t.span().start().line;
            let end = body.span_close().end().line;
            if requested.contains(name.as_str()) || (process && end - line < 8) {
                add(
                    &name,
                    &format!("fn {name}("),
                    line,
                    end,
                    if process {
                        "process invocation"
                    } else {
                        "function"
                    },
                );
            }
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
                        "wildcard_arm",
                        "_ => {",
                        i.span().start().line,
                        branch.span_close().end().line,
                        "catch-all match arm for unmatched input",
                    );
                }
            }
        }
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
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0]["kind"], "process invocation");
        assert_eq!(blocks[0]["block"], "use_helper");
        assert!(!json!(blocks).to_string().contains("sensitive"));
    }

    #[test]
    fn only_real_symbols_within_a_page_or_named_are_included() {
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
        assert_eq!(direct.len(), 2);
        assert_eq!(
            direct[0],
            json!({"block":"start","line":7,"count":7,"kind":"function"})
        );
        assert_eq!(
            direct[1],
            json!({"block":"wildcard_arm","line":9,"count":3,"kind":"catch-all match arm for unmatched input"})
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
fn cli_process_hints_cover_the_launcher_calls() {
    let source = include_str!("../../../../tests/fixtures/inspect/repo/tests/cli.rs");
    let blocks = hints(source, "Which test checks invalid input?");
    assert!(blocks.iter().any(|b| b["line"] == 28), "{blocks:?}");
    assert!(blocks.iter().any(|b| b["line"] == 40), "{blocks:?}");
    assert!(!blocks.iter().any(|b| b["line"] == 47));
}
