//! Offline input only. Routing, authentication and response state stay with
//! the original profile. Render the whole selected turn or fail.
use super::{Exchange, Render, Turn, guidance};
use crate::session::{InspectorGrant, RequestFormat};
use serde_json::{Value, json};

pub(crate) fn preview(
    turn: &Turn,
    prompt: &str,
    guest: bool,
    grant: Option<&InspectorGrant>,
    format: RequestFormat,
    limit: usize,
) -> Result<Vec<u8>, &'static str> {
    let (system, tools) = guidance(turn, guest, grant)?;
    let exchanges = turn.exchanges().map_err(|_| "invalid_exchange")?;
    render(format, &system, prompt, &tools, &exchanges, limit)
}

fn render(
    format: RequestFormat,
    system: &str,
    prompt: &str,
    catalog: &[Value],
    exchanges: &[Exchange],
    limit: usize,
) -> Result<Vec<u8>, &'static str> {
    let mut tools = Vec::with_capacity(catalog.len());
    for tool in catalog {
        let f = &tool["function"];
        let name = &f["name"];
        let description = &f["description"];
        let parameters = &f["parameters"];
        tools.push(match format {
            RequestFormat::Responses => json!({
                "type":"function","name":name,"description":description,
                "parameters":parameters,"strict":false
            }),
            RequestFormat::Messages => json!({
                "name":name,"description":description,"input_schema":parameters
            }),
        });
    }
    let mut history = vec![json!({"role":"user","content":prompt})];
    for (group, exchange) in exchanges.iter().enumerate() {
        // A legacy wire selection might describe a different operation
        // from the one actually evaluated. Never transfer that ambiguity.
        if exchange.calls.iter().any(|call| call.3.is_some()) {
            return Err("unsupported_wire_arguments");
        }
        let mut calls = Vec::new();
        let mut results = Vec::new();
        exchange.visit_pairs(&|_| true, |pair| {
            // Original IDs may repeat across attempts or contain characters
            // the other provider rejects. Positions are stable within a turn.
            let id = format!("call_{group}_{}", calls.len());
            if !crate::json::unique(pair.arguments) {
                return Err("invalid_exchange");
            }
            match format {
                RequestFormat::Responses => {
                    calls.push(json!({"type":"function_call","call_id":id,
                        "name":pair.name,"arguments":pair.arguments}));
                    results.push(json!({"type":"function_call_output","call_id":id,
                        "output":pair.result}));
                }
                RequestFormat::Messages => {
                    let input: Value =
                        serde_json::from_str(pair.arguments).map_err(|_| "invalid_exchange")?;
                    calls.push(json!({"type":"tool_use","id":id,"name":pair.name,"input":input}));
                    results.push(json!({"type":"tool_result","tool_use_id":id,
                        "content":pair.result,"is_error":pair.failed}));
                }
            }
            Ok(())
        })?;
        match format {
            RequestFormat::Responses => {
                history.extend(calls);
                history.extend(results);
            }
            RequestFormat::Messages => {
                history.push(json!({"role":"assistant","content":calls}));
                history.push(json!({"role":"user","content":results}));
            }
        }
    }
    let request = match format {
        RequestFormat::Responses => json!({"instructions":system,"tools":tools,"input":history}),
        RequestFormat::Messages => json!({"system":system,"tools":tools,"messages":history}),
    };
    let mut out = Render {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut out, &request).map_err(|_| "context_limit")?;
    Ok(out.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::project::DIRECT_REJECTION;

    fn siblings() -> Exchange {
        let success = json!({"complete":true,"partial":[],"items":[],"next":null});
        Exchange {
            calls: vec![
                ("1".into(), "find".into(), r#"{"glob":"*.rs"}"#.into(), None),
                ("2".into(), "grep".into(), r#"{"query":"λ"}"#.into(), None),
            ],
            results: vec![
                ("2".into(), DIRECT_REJECTION.into()),
                ("1".into(), success.to_string()),
            ],
        }
    }

    #[test]
    fn preview_correlates_reordered_results_and_reused_ids_at_the_exact_byte_limit() {
        for format in [RequestFormat::Responses, RequestFormat::Messages] {
            let encode = |max| {
                render(
                    format,
                    "answer only",
                    "λ\n\"",
                    &[],
                    &[siblings(), siblings()],
                    max,
                )
            };
            let bytes = encode(6912).unwrap();
            assert_eq!(encode(bytes.len()).unwrap(), bytes);
            assert_eq!(encode(bytes.len() - 1), Err("context_limit"));
            let view: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(view["tools"], json!([]));
            match format {
                RequestFormat::Responses => {
                    let history = &view["input"];
                    assert_eq!(history.as_array().unwrap().len(), 9);
                    assert_eq!(history[1]["name"], "find");
                    assert_eq!(history[2]["name"], "grep");
                    assert_eq!(history[3]["output"], siblings().results[1].1);
                    assert_eq!(history[4]["output"], DIRECT_REJECTION);
                    assert_eq!(history[4]["call_id"], history[2]["call_id"]);
                    assert_ne!(history[4]["call_id"], history[8]["call_id"]);
                }
                RequestFormat::Messages => {
                    let history = &view["messages"];
                    assert_eq!(history.as_array().unwrap().len(), 5);
                    let calls = &history[1]["content"];
                    let results = &history[2]["content"];
                    assert_eq!(calls[1]["input"]["query"], "λ");
                    assert_eq!(results[0]["is_error"], false);
                    assert_eq!(results[1]["is_error"], true);
                    assert_eq!(results[1]["content"], DIRECT_REJECTION);
                    assert_eq!(results[1]["tool_use_id"], calls[1]["id"]);
                    assert_ne!(calls[1]["id"], history[3]["content"][1]["id"]);
                }
            }
        }
    }

    #[test]
    fn preview_rejects_incomplete_ambiguous_or_wire_overridden_groups() {
        for format in [RequestFormat::Responses, RequestFormat::Messages] {
            let encode = |group| render(format, "", "", &[], &[group], 6912);
            let mut missing = siblings();
            missing.results.pop();
            assert_eq!(encode(missing), Err("invalid_exchange"));
            let mut duplicate = siblings();
            duplicate.calls[1].0 = "1".into();
            assert_eq!(encode(duplicate), Err("invalid_exchange"));
            let mut legacy = siblings();
            legacy.calls[0].3 = Some("{}".into());
            assert_eq!(encode(legacy), Err("unsupported_wire_arguments"));
        }
    }
}
