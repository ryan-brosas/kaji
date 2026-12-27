//! Synthetic SSE to normalized frames. One choice with at most one tool.
//! No network, billing, production JSON validation or real provider capture.
use kaji_provider_experiment::{Attempt, Completion, Event};
use serde_json::{Value, json};

const LIMIT: usize = 4096; // per line for this one-data-line profile

fn decode<'a>(
    chunks: impl IntoIterator<Item = &'a [u8]>,
) -> Result<(Completion, Option<u64>), &'static str> {
    let mut attempt = Attempt::new(1);
    let mut line = Vec::new();
    let mut data = None;
    let mut ended = false;
    let mut usage = None;
    let mut has_call = false;
    for byte in chunks.into_iter().flatten().copied() {
        if byte != b'\n' {
            if line.len() == LIMIT {
                return Err("line limit");
            }
            line.push(byte);
            continue;
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if !line.is_empty() {
            let field = std::str::from_utf8(&line).map_err(|_| "invalid UTF-8")?;
            if let Some(payload) = field.strip_prefix("data:") {
                if data.replace(payload.trim_start().to_owned()).is_some() {
                    return Err("multiline unsupported");
                }
            } else if !field.starts_with(':') {
                return Err("unsupported field");
            }
            line.clear();
            continue;
        }
        let Some(payload) = data.take() else { continue };
        if payload == "[DONE]" {
            if !ended {
                return Err("missing terminal");
            }
            let full = attempt.push(1, Event::Finish)?.ok_or("no completion")?;
            return Ok((full, usage));
        }
        let value: Value = serde_json::from_str(&payload).map_err(|_| "invalid JSON")?;
        let choices = value["choices"].as_array().ok_or("missing choices")?;
        if choices.is_empty() && ended && usage.is_none() {
            usage = Some(
                value["usage"]["total_tokens"]
                    .as_u64()
                    .ok_or("invalid usage")?,
            );
            continue;
        }
        if ended || choices.len() != 1 || choices[0]["index"] != 0 {
            return Err("unexpected choice");
        }
        let choice = &choices[0];
        if let Some(text) = choice["delta"]["content"].as_str() {
            attempt.push(1, Event::Text(text))?;
        }
        if let Some(calls) = choice["delta"].get("tool_calls") {
            let calls = calls.as_array().ok_or("invalid calls")?;
            if calls.len() != 1 || calls[0]["index"] != 0 {
                return Err("expected one slot");
            }
            let call = &calls[0];
            if let Some(id) = call.get("id") {
                if call["function"]["name"] != "grep" {
                    return Err("unexpected name");
                }
                attempt.push(1, Event::Start(0, id.as_str().ok_or("invalid id")?))?;
                has_call = true;
            }
            let piece = call["function"]["arguments"]
                .as_str()
                .ok_or("invalid fragment")?;
            attempt.push(1, Event::Delta(0, piece))?;
        }
        if !choice["finish_reason"].is_null() {
            match (choice["finish_reason"].as_str(), has_call) {
                (Some("tool_calls"), true) => {
                    attempt.push(1, Event::End(0))?;
                }
                (Some("stop"), false) => {}
                _ => return Err("unsupported terminal"),
            }
            if !value["usage"].is_null() {
                usage = Some(
                    value["usage"]["total_tokens"]
                        .as_u64()
                        .ok_or("invalid usage")?,
                );
            }
            ended = true;
        } else if !value["usage"].is_null() {
            return Err("premature usage");
        }
    }
    Err("interrupted")
}

#[test]
fn plain_answer_preserves_text_and_never_proposes_an_action() {
    let text = json!({"choices":[{"index":0,"delta":{"content":"café"},"finish_reason":null}],"usage":null});
    let end = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"total_tokens":9}});
    let wire = format!("data: {text}\n\ndata: {end}\n\ndata: [DONE]\n\n");
    let (completion, usage) = decode(wire.as_bytes().chunks(1)).unwrap();
    assert_eq!(completion.text, "café");
    assert!(completion.calls.is_empty());
    assert_eq!(usage, Some(9));
}

#[test]
fn usage_on_the_final_choice_survives_every_split() {
    let wire = sample();
    let pos = wire
        .find("data: {\"choices\":[{\"index\":0,\"delta\":{}")
        .unwrap();
    let terminal = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],
                          "usage":{"total_tokens":17}});
    let combined = format!("{}data: {terminal}\n\ndata: [DONE]\n\n", &wire[..pos]);
    let expected = decode(wire.as_bytes().chunks(1)).unwrap();
    let bytes = combined.as_bytes();
    for i in 0..=bytes.len() {
        assert_eq!(
            decode([&bytes[..i], &bytes[i..]]).unwrap(),
            expected,
            "split {i}"
        );
    }
    let repeated = combined.replace(
        "data: [DONE]",
        "data: {\"choices\":[],\"usage\":{\"total_tokens\":17}}\n\ndata: [DONE]",
    );
    assert!(decode([repeated.as_bytes()]).is_err());
}

fn sample() -> String {
    let mut wire = String::from(": keep-alive\r\n\r\n");
    let start = json!({"index":0,"id":"c1","type":"function",
                       "function":{"name":"grep","arguments":"{\"pattern\":\"café"}});
    let rest = json!({"index":0,"function":{"arguments":"\"}"}});
    for call in [start, rest] {
        let frame =
            json!({"choices":[{"index":0,"delta":{"tool_calls":[call]},"finish_reason":null}]});
        wire.push_str(&format!("data: {frame}\r\n\r\n"));
    }
    wire.push_str(
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
    );
    wire.push_str("data: {\"choices\":[],\"usage\":{\"total_tokens\":17}}\n\n");
    wire.push_str("data: [DONE]\n\n");
    wire
}

#[test]
fn every_split_and_single_byte_chunks_keep_the_same_argument_and_usage() {
    let wire = sample();
    let bytes = wire.as_bytes();
    let expected = decode(bytes.chunks(1)).unwrap();
    assert_eq!(
        expected.0.calls,
        [("c1".into(), "{\"pattern\":\"café\"}".into())]
    );
    assert_eq!(expected.1, Some(17));
    for i in 0..=bytes.len() {
        assert_eq!(
            decode([&bytes[..i], &bytes[i..]]).unwrap(),
            expected,
            "split {i}"
        );
    }
}

#[test]
fn no_strict_prefix_is_a_complete_attempt() {
    let wire = sample();
    for end in 0..wire.len() {
        assert!(decode([&wire.as_bytes()[..end]]).is_err(), "prefix {end}");
    }
}

#[test]
fn unknown_usage_stays_unknown_and_unsupported_terminals_fail() {
    let wire = sample();
    let tail = wire.find("data: {\"choices\":[]").unwrap();
    let no_usage = format!("{}data: [DONE]\n\n", &wire[..tail]);
    assert_eq!(decode([no_usage.as_bytes()]).unwrap().1, None);
    let truncated = wire.replace(
        "\"finish_reason\":\"tool_calls\"",
        "\"finish_reason\":\"length\"",
    );
    assert_eq!(decode([truncated.as_bytes()]), Err("unsupported terminal"));
    assert_eq!(decode([&vec![b'a'; LIMIT + 1][..]]), Err("line limit"));
    assert_eq!(decode([&b"data: \xff\n\n"[..]]), Err("invalid UTF-8"));
}
