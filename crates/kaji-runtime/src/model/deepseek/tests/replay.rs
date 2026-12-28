//! Offline qualification with an independently reviewed terminal and redacted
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
    // The same terminal must survive both coalescing and fragmentation at
    // every byte, including inside UTF-8, CRLF and escaped argument strings.
    for width in [body.len().max(1), 1] {
        let mut decoder = sse::Decoder::new(1);
        decoder.require_model(&model.options.revision, route);
        let mut preview = String::new();
        for chunk in body.chunks(width) {
            decoder.push(chunk, |piece| preview.push_str(piece))?;
        }
        let terminal = model.finish(decoder, true)?;
        if terminal.text != expected.text || preview != expected.text {
            return Err("text_mismatch");
        }
        if terminal.usage.map(|u| u.totals()) != expected.usage {
            return Err("usage_mismatch");
        }
        if terminal.calls.len() != expected.calls.len()
            || terminal
                .calls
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
