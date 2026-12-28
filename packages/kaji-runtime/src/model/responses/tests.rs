use super::*;
use serde_json::json;

// Two interleaved functions completing in reverse order.
fn calls() -> Vec<Value> {
    let mut events =
        vec![json!({"type":"response.created","response":{"id":"r","status":"in_progress"}})];
    let mut items = vec![];
    for index in 0..2 {
        let mut item = json!({"type":"function_call","id":format!("item-{index}"),
            "call_id": format!("call-{index}"),"status":"in_progress","name":"grep","arguments":""});
        events.push(json!({"type":"response.output_item.added","item":item,"output_index":index}));
        item["status"] = json!("completed");
        item["arguments"] = json!(format!(r#"{{"query":"café-{index}"}}"#));
        items.push(item);
    }
    for index in [1, 0] {
        let item = &items[index];
        events.push(json!({"type":"response.function_call_arguments.delta","output_index":index,"item_id":item["id"],"delta":item["arguments"]}));
        events.push(json!({"type":"response.function_call_arguments.done","output_index":index,"item_id":item["id"],"arguments":item["arguments"]}));
        events.push(json!({"type":"response.output_item.done","output_index":index,"item":item}));
    }
    events.push(
        json!({"type":"response.completed","response":{"id":"r","status":"completed","output":items,
        "usage":{"input_tokens":14,"output_tokens":5,"total_tokens":19}}}),
    );
    for (sequence, event) in events.iter_mut().enumerate() {
        event["sequence_number"] = json!(sequence);
    }
    events
}

fn wire(events: &[Value]) -> String {
    events
        .iter()
        .map(|v| {
            format!(
                ": keepalive\nevent: {}\ndata: {v}\n\n",
                v["type"].as_str().unwrap()
            )
        })
        .collect()
}

fn decode(bytes: &[u8]) -> Result<Response> {
    let mut decoder = ResponsesStream::new();
    decoder.push(bytes)?;
    decoder.finish()
}

#[test]
fn every_prefix_needs_the_terminal_and_reverse_completion_keeps_call_order() {
    let body = wire(&calls());
    for end in 0..body.len() {
        assert!(decode(&body.as_bytes()[..end]).is_err(), "cut {end}");
    }
    for separator in ["\n", "\r", "\r\n"] {
        let mut stream = ResponsesStream::new();
        for byte in body
            .replace("data: {", "data: {\ndata: ")
            .replace('\n', separator)
            .as_bytes()
        {
            stream.push(std::slice::from_ref(byte)).unwrap();
        }
        let result = stream.finish().unwrap();
        assert_eq!(result.usage, Some((14, 5)));
        assert_eq!(result.calls.len(), 2);
        for (index, (call, name, args)) in result.calls.iter().enumerate() {
            assert_eq!(call, &format!("call-{index}"));
            assert_eq!(name, "grep");
            assert_eq!(args, &format!(r#"{{"query":"café-{index}"}}"#));
        }
    }
}

#[test]
fn conflicting_identity_order_or_snapshots_reject_all_siblings() {
    for (index, field, value) in [
        (1, "/output_index", json!(1)),
        (2, "/item/id", json!("item-0")),
        (2, "/item/call_id", json!("call-0")),
        (3, "/sequence_number", json!(2)),
        (3, "/item_id", json!("item-0")),
        (3, "/delta", json!("changed")),
        (4, "/arguments", json!("changed")),
        (5, "/item/name", json!("find")),
        (9, "/response/id", json!("different")),
        (9, "/response/status", json!("failed")),
        (9, "/response/output/0/arguments", json!("changed")),
        (9, "/response/usage/total_tokens", json!(0)),
    ] {
        let mut events = calls();
        *events[index].pointer_mut(field).unwrap() = value;
        assert!(decode(wire(&events).as_bytes()).is_err(), "{index} {field}");
    }
    let bytes = wire(&calls());
    for bad in [
        bytes.replace("event: response.created", "event: response.completed"),
        bytes.replace("data: {", "data: {\"type\":\"extra\","),
        bytes.replace("query", "unknown"),
        format!("{bytes}data: [DONE]\n\n"),
        format!("{bytes}{bytes}"),
    ] {
        assert!(decode(bad.as_bytes()).is_err());
    }
}

#[test]
fn response_limit_retains_usage_but_never_releases_a_completed_batch() {
    let body = wire(&calls());
    let mut bytes = vec![b'\n'; 1024 * 1024 - body.len()];
    bytes.extend(body.as_bytes());
    bytes.push(b'!');
    for split in [0, bytes.len() - 1] {
        let mut stream = ResponsesStream::new();
        stream.push(&bytes[..split]).unwrap();
        assert_eq!(stream.push(&bytes[split..]), Err("response_limit"));
        assert_eq!(stream.usage(), Some((14, 5)));
        assert_eq!(stream.push(&[]), Err("closed_stream"));
        assert!(stream.finish().is_err());
    }
}

#[test]
fn cancelled_or_failed_recordings_keep_usage_but_cannot_publish() {
    let mut stream = ResponsesStream::new();
    stream.push(wire(&calls()).as_bytes()).unwrap();
    stream.cancel();
    assert_eq!(stream.usage(), Some((14, 5)));
    assert!(stream.push(&[]).is_err());
    assert!(stream.finish().is_err());

    assert!(decode(&vec![b'a'; 65537]).is_err());
    assert!(decode(&vec![b'a'; 1024 * 1024 + 1]).is_err());
}

#[test]
fn incomplete_usage_is_visible_for_every_sse_line_ending() {
    let mut events = calls();
    events[9]["type"] = json!("response.incomplete");
    events[9]["response"]["status"] = json!("incomplete");
    for separator in ["\n", "\r\n", "\r"] {
        let mut stream = ResponsesStream::new();
        let result = stream.push(wire(&events).replace('\n', separator).as_bytes());
        assert_eq!(stream.usage(), Some((14, 5)), "{separator:?}");
        assert!(result.is_err());
        assert!(stream.finish().is_err());
    }
}

#[test]
fn served_model_cannot_change_after_creation() {
    let mut events = calls();
    events[0]["response"]["model"] = json!("first");
    events[9]["response"]["model"] = json!("second");
    assert!(decode(wire(&events).as_bytes()).is_err());
    events[9]["response"]["model"] = json!("first");
    assert!(decode(wire(&events).as_bytes()).is_ok());
}

#[test]
fn cancel_while_arguments_are_pending_closes_the_attempt() {
    let events = calls();
    let mut stream = ResponsesStream::new();
    stream.push(wire(&events[..4]).as_bytes()).unwrap();
    stream.cancel();
    assert!(stream.push(wire(&events[4..]).as_bytes()).is_err());
    assert!(stream.finish().is_err());
}
