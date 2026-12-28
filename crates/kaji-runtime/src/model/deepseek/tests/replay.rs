//! Offline qualification with an independently reviewed outcome and redacted
//! response body. Errors must never include input, even on a failed comparison.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    revision: String,
    guest: bool,
    request_bound_microusd: u64,
    text: String,
    calls: Vec<(String, String, String)>,
    usage: Option<(u64, u64)>,
    cache: Option<crate::session::CacheCounters>,
    tools: Option<bool>,
    failure: Option<String>,
}

// Restrict interrupted fixtures to whole SSE records. An incomplete last
// line could otherwise hide an invalid model, a parse error or a usage claim.
fn ends_at_record(body: &[u8]) -> bool {
    body.strip_suffix(b"\r\n")
        .or_else(|| body.strip_suffix(b"\r"))
        .or_else(|| body.strip_suffix(b"\n"))
        .is_some_and(|before| matches!(before.last(), Some(b'\r' | b'\n')))
}

fn verify(reader: impl Read) -> Result<(), &'static str> {
    // Bound the expectation and the stream together before parsing either.
    const LIMIT: u64 = 2 * 1024 * 1024;
    let mut bytes = Vec::new();
    reader
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "input_failed")?;
    if bytes.len() as u64 > LIMIT {
        return Err("input_limit");
    }
    let mut parts = bytes.splitn(2, |&b| b == b'\n');
    let expected: Expected =
        serde_json::from_slice(parts.next().unwrap()).map_err(|_| "invalid_expectation")?;
    let body = parts.next().ok_or("missing_body")?;
    if expected.failure.is_some() && (expected.tools.is_none() || !expected.calls.is_empty()) {
        return Err("invalid_expectation");
    }
    let route = if expected.revision == ZRO_MODEL {
        Route::Zro
    } else {
        Route::Native
    };
    let config = DeepSeekOptions {
        revision: expected.revision,
        guest: expected.guest,
        request_bound_microusd: expected.request_bound_microusd,
        max_cost_microusd: expected.request_bound_microusd,
        ..options()
    };
    let model = DeepSeek::new(route, config, client()).map_err(|_| "invalid_profile")?;
    // The same outcome must survive both coalescing and fragmentation at
    // every byte, including inside UTF-8, CRLF and escaped argument strings.
    for width in [body.len().max(1), 1] {
        let mut decoder = sse::Decoder::new(1);
        decoder.require_model(&model.options.revision, route);
        let mut preview = String::new();
        for chunk in body.chunks(width) {
            decoder.push(chunk, |piece| preview.push_str(piece))?;
        }
        // Preserve decoder errors above. A wrong model or malformed event
        // must never qualify as an expected transport interruption.
        if expected.failure.as_deref() == Some(UNCERTAIN)
            && (decoder.progress() == 0 || !ends_at_record(body))
        {
            return Err("incomplete_capture");
        }
        let observed = decoder.usage();
        let result = model.finish(decoder, expected.tools.unwrap_or(true));
        let (calls, usage) = match (result, expected.failure.as_deref()) {
            (Ok(terminal), None) => {
                if terminal.text != expected.text {
                    return Err("text_mismatch");
                }
                (terminal.calls, terminal.usage)
            }
            (Err(code), None) => return Err(code),
            (Err(code), Some(reason)) if code == reason => (Vec::new(), observed),
            _ => return Err("outcome_mismatch"),
        };
        if preview != expected.text {
            return Err("text_mismatch");
        }
        if usage.map(|u| u.totals()) != expected.usage {
            return Err("usage_mismatch");
        }
        if let Some(cache) = expected.cache
            && usage.map(|u| u.2.unwrap_or_default()) != Some(cache)
        {
            return Err("cache_mismatch");
        }
        if calls.len() != expected.calls.len()
            || calls
                .iter()
                .zip(&expected.calls)
                .any(|(call, (id, name, args))| {
                    call.wire_id != *id || call.name != *name || call.arguments != *args
                })
        {
            return Err("calls_mismatch");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an independently reviewed, redacted response on standard input"]
fn reviewed_response() -> Result<(), &'static str> {
    verify(std::io::stdin().lock())
}

#[test]
fn replay_checks_the_reviewed_terminal_and_never_echoes_rejected_input() {
    let expected = json!({"revision": ZRO_MODEL, "guest": false, "request_bound_microusd": 40000,
        "text":"café", "calls":[["one","grep",r#"{"query":"abc"}"#]], "usage":[5,2]});
    let delta = json!({"content":"café","tool_calls":[{"index":0,"id":"one",
        "function":{"name":"grep","arguments":r#"{"query":"abc"}"#}}]});
    let calls = json!({"model": ZRO_MODEL, "id":"reply",
        "choices":[{"index":0, "delta":delta, "finish_reason":"tool_calls"}]});
    let usage = json!({"model": ZRO_MODEL, "id":"reply", "choices":[],
        "usage":{"prompt_tokens":5,"completion_tokens":2}});
    let wire =
        format!("{expected}\ndata: {calls}\r\n\r\ndata: {usage}\r\n\r\ndata: [DONE]\r\n\r\n");
    assert_eq!(verify(wire.as_bytes()), Ok(()));
    for (from, to, error) in [
        ("café", MARKER, "text_mismatch"),
        ("one", MARKER, "calls_mismatch"),
        ("[5,2]", "[5,3]", "usage_mismatch"),
        (
            "false",
            "true",
            if cfg!(feature = "guest") {
                "invalid_call"
            } else {
                "invalid_profile"
            },
        ),
        ("[DONE]", MARKER, "invalid_chunk"),
    ] {
        assert_eq!(verify(wire.replacen(from, to, 1).as_bytes()), Err(error));
    }
    assert_eq!(
        verify(wire.split_once("data: [DONE]").unwrap().0.as_bytes()),
        Err("interrupted")
    );
    assert_eq!(verify(std::io::repeat(0)), Err("input_limit"));
}

#[test]
fn replay_checks_retained_usage_and_distinguishes_interruption_from_cost_limit() {
    let reply = json!({"model": ZRO_MODEL, "id":"reply",
        "choices":[{"index":0,"delta":{"content":"café"},"finish_reason":"stop"}]});
    let usage = json!({"model": ZRO_MODEL, "id":"reply", "choices":[],
        "usage":{"prompt_tokens":5,"completion_tokens":2,"prompt_cache_hit_tokens":4,
            "prompt_cache_miss_tokens":1,"prompt_tokens_details":{"cached_tokens":3},"cost":0.05}});
    let partial = format!("data: {reply}\r\n\r\ndata: {usage}\r\n\r\n");
    let complete = format!("{partial}data: [DONE]\r\n\r\n");
    for guest in [false, true]
        .into_iter()
        .filter(|g| !g || cfg!(feature = "guest"))
    {
        let mut expected = json!({"revision":ZRO_MODEL,"guest":guest,"request_bound_microusd":40000,
            "text":"café","calls":[],"usage":[5,2],"failure":"interrupted","tools":true,
            "cache":{"hits":4,"misses":1,"cached_tokens":3}});
        let check = |expected: &Value, body: &str| verify(format!("{expected}\n{body}").as_bytes());
        assert_eq!(check(&expected, &partial), Ok(()));
        assert_eq!(
            check(&expected, &format!("{partial}data: broken")),
            Err("incomplete_capture")
        );
        assert_eq!(
            check(&expected, &format!("{partial}data: broken\n\n")),
            Err("invalid_chunk")
        );
        assert_eq!(
            check(&expected, &partial.replace(ZRO_MODEL, MARKER)),
            Err("model_mismatch")
        );
        assert_eq!(check(&expected, &complete), Err("outcome_mismatch"));
        expected["failure"] = json!("cost_limit");
        assert_eq!(check(&expected, &complete), Ok(()));
        assert_eq!(check(&expected, &partial), Err("outcome_mismatch"));
        expected["cache"]["cached_tokens"] = json!(4);
        assert_eq!(check(&expected, &complete), Err("cache_mismatch"));
        expected["usage"] = json!([6, 2]);
        assert_eq!(check(&expected, &complete), Err("usage_mismatch"));
    }
}

#[test]
fn replay_rejects_false_failure_matches_and_checks_tool_availability() {
    let mut expected = json!({"revision":REVISION,"guest":false,"request_bound_microusd":40000,
        "text":"","calls":[],"failure":"interrupted","tools":false});
    let check = |e: &Value, body: &str| verify(format!("{e}\n{body}").as_bytes());
    assert!(check(&expected, ": heartbeat\n\n").is_err());
    assert!(check(&expected, "data: {}\n\n").is_err());
    let args = r#"{"query":"abc"}"#;
    let call = json!({"index":0,"id":"one","function":{"name":"grep","arguments":args}});
    let reply = json!({"model":REVISION,"choices":[{"index":0,
        "delta":{"tool_calls":[call]},"finish_reason":"tool_calls"}]});
    let wire = format!("data: {reply}\n\ndata: [DONE]\n\n");
    expected["failure"] = json!("invalid_call");
    assert_eq!(check(&expected, &wire), Ok(()));
    expected.as_object_mut().unwrap().remove("tools");
    assert_eq!(check(&expected, &wire), Err("invalid_expectation"));
    expected["tools"] = json!(true);
    assert_eq!(check(&expected, &wire), Err("outcome_mismatch"));
    expected["calls"] = json!([["one", "grep", args]]);
    assert!(check(&expected, &wire).is_err());
    expected["failure"] = Value::Null;
    assert_eq!(check(&expected, &wire), Ok(()));
}
