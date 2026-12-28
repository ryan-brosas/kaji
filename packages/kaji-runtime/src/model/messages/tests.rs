use super::*;
use serde_json::json;

fn batch() -> Vec<Value> {
    vec![
        json!({"type":"message_start","message":{"type":"message","id":"msg","role":"assistant",
            "model":"fixture","content":[],"stop_reason":null,"usage":{"input_tokens":10,
            "cache_read_input_tokens":8,"cache_creation_input_tokens":2,"output_tokens":1}}}),
        json!({"type":"ping"}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Checking…"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"find-1","name":"find","input":{}}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"glob\":"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"*.rs\"}"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":7}}),
        json!({"type":"message_stop"}),
    ]
}

fn wire(events: &[Value]) -> String {
    events
        .iter()
        .map(|v| format!("event: {}\ndata: {v}\n\n", v["type"].as_str().unwrap()))
        .collect()
}

fn decode(bytes: &[u8]) -> Result<Response> {
    let mut stream = MessagesStream::new();
    stream.push(bytes)?;
    stream.finish()
}

#[test]
fn content_indexes_and_cumulative_usage_survive_every_split() {
    let body = wire(&batch());
    let bytes = body.as_bytes();
    for end in 0..bytes.len() {
        let mut stream = MessagesStream::new();
        stream.push(&bytes[..end]).unwrap();
        stream.push(&bytes[end..]).unwrap();
        let response = stream.finish().unwrap();
        assert_eq!(
            response.calls,
            [("find-1".into(), "find".into(), r#"{"glob":"*.rs"}"#.into())]
        );
        assert_eq!(response.text, "Checking…");
        assert_eq!(response.usage, Some((20, 7)));
        assert!(decode(&bytes[..end]).is_err());
    }
}

#[test]
fn a_bad_sibling_index_or_stop_reason_never_releases_a_batch() {
    for (i, field, value) in [
        (2, "/index", json!(1)),
        (3, "/delta/type", json!("thinking_delta")),
        (5, "/content_block/input", json!({"glob":"*"})),
        (6, "/index", json!(0)),
        (8, "/index", json!(2)),
        (9, "/delta/stop_reason", json!("end_turn")),
        (9, "/usage/output_tokens", json!(0)),
        (9, "/usage", json!({"input_tokens":11,"output_tokens":7})),
        (9, "/usage/output_tokens", json!(u64::MAX)),
        (10, "/type", json!("error")),
    ] {
        let mut events = batch();
        *events[i].pointer_mut(field).unwrap() = value;
        assert!(decode(wire(&events).as_bytes()).is_err(), "{i} {field}");
    }
    let mut events = batch();
    let mut sibling = events[5..9].to_vec();
    for item in &mut sibling {
        item["index"] = json!(2);
    }
    events.splice(9..9, sibling);
    assert!(decode(wire(&events).as_bytes()).is_err());
    events[9]["content_block"]["id"] = json!("other");
    assert_eq!(decode(wire(&events).as_bytes()).unwrap().calls.len(), 2);
    events[9]["content_block"]["name"] = json!("grep");
    assert!(decode(wire(&events).as_bytes()).is_err());
}

#[test]
fn cancellation_and_length_stops_retain_only_observed_usage() {
    let mut events = batch();
    let mut cancelled = MessagesStream::new();
    cancelled.push(wire(&events[..7]).as_bytes()).unwrap();
    cancelled.cancel();
    assert!(cancelled.push(wire(&events[7..]).as_bytes()).is_err());
    assert_eq!(cancelled.usage(), Some((20, 1)));
    assert!(cancelled.finish().is_err());

    events[9]["delta"]["stop_reason"] = json!("max_tokens");
    let mut failed = MessagesStream::new();
    assert!(failed.push(wire(&events).as_bytes()).is_err());
    assert_eq!(failed.usage(), Some((20, 7)));
    assert!(failed.finish().is_err());
}

#[test]
fn cache_fields_may_arrive_late_but_reported_values_are_final() {
    let mut events = batch();
    events[0]["message"]["usage"] = json!({"input_tokens":10, "output_tokens":1});
    events[9]["usage"] =
        json!({"output_tokens":7, "cache_read_input_tokens":8, "cache_creation_input_tokens":2});
    assert_eq!(
        decode(wire(&events).as_bytes()).unwrap().usage,
        Some((20, 7))
    );
    events[0]["message"]["usage"]["cache_creation_input_tokens"] = json!(0);
    assert!(decode(wire(&events).as_bytes()).is_err());
}

#[test]
fn a_sequence_stop_cannot_accompany_a_tool_batch() {
    for (index, key) in [(9, "delta"), (0, "message")] {
        let mut events = batch();
        events[index][key]["stop_sequence"] = json!("END");
        assert!(decode(wire(&events).as_bytes()).is_err(), "{index}");
    }
}
