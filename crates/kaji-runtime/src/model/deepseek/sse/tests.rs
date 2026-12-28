use super::*;
use serde_json::json;
use std::time::{Duration, Instant};

const TEXT: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"café\"}}]}\n\n";
const STOP: &str =
    "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
const DONE: &str = "data: [DONE]\n\n";

fn tool_stream() -> String {
    let first = json!({"index":0,"id":"call-1","type":"function","function":{"name":"grep","arguments":"{\"query\":\"café"}});
    let last = json!({"index":0,"function":{"arguments":"\"}"}});
    let mut wire = String::from(": keep-alive\r\n\r\n");
    for call in [first, last] {
        let frame =
            json!({"choices":[{"index":0,"delta":{"tool_calls":[call]},"finish_reason":null}]});
        wire.push_str(&format!("data: {frame}\r\n\r\n"));
    }
    wire.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}],\r\ndata: \"usage\":{\"prompt_tokens\":12,\"completion_tokens\":5,\"total_tokens\":17}}\r\n\r\n");
    wire.push_str(DONE);
    wire
}

fn decode<'a>(chunks: impl IntoIterator<Item = &'a [u8]>) -> Result<Terminal, &'static str> {
    let mut d = Decoder::new(1);
    for chunk in chunks {
        d.push(chunk, |_| {})?;
    }
    d.finish(|name, _| name == "grep")
}

#[test]
fn tool_usage_every_split_and_strict_prefix() {
    let wire = tool_stream();
    let bytes = wire.as_bytes();
    let expected = decode(bytes.chunks(1)).unwrap();
    assert_eq!(expected.usage.map(|u| u.totals()), Some((12, 5)));
    assert_eq!(expected.calls.len(), 1);
    assert_eq!(expected.calls[0].wire_id, "call-1");
    assert_eq!(expected.calls[0].arguments, r#"{"query":"café"}"#);
    for split in 0..=bytes.len() {
        let (head, tail) = bytes.split_at(split);
        assert_eq!(decode([head, tail]).unwrap(), expected, "split {split}");
        if !tail.is_empty() {
            assert!(decode([head]).is_err(), "prefix {split}");
        }
    }
}

#[test]
fn previews_precede_finish_and_comments_never_renew_progress() {
    let mut d = Decoder::new(1);
    let mut display = String::new();
    for byte in TEXT.as_bytes().chunks(1) {
        d.push(byte, |text| display.push_str(text)).unwrap();
    }
    assert_eq!(display, "café");
    assert_eq!(d.progress(), 1);
    d.push(b": keep-alive\r\n\r\n", |_| panic!()).unwrap();
    assert_eq!(d.progress(), 1);
    d.push(format!("{STOP}{DONE}").as_bytes(), |_| panic!())
        .unwrap();
    let terminal = d.finish(|_, _| false).unwrap();
    assert_eq!(terminal.usage, None);
    assert_eq!(terminal.text, display);
}

#[test]
fn zro_usage_tail_is_pinned_single_use_and_only_after_finish() {
    use super::super::ZRO_MODEL;
    let finish = json!({"id":"one","model":ZRO_MODEL,"choices":[{"index":0,"delta":{"content":"café"},"finish_reason":"stop"}]});
    let usage = json!({"id":"one","model":ZRO_MODEL,"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":5}});
    let stop = format!("data: {finish}\n\n");
    let tail = format!("data: {usage}\n\n");
    let wire = format!("{stop}{tail}{DONE}");
    assert!(decode([wire.as_bytes()]).is_err());
    let zro = || {
        let mut decoder = Decoder::new(1);
        decoder.require_model(ZRO_MODEL, Route::Zro);
        decoder
    };
    for split in 0..=wire.len() {
        let (head, rest) = wire.as_bytes().split_at(split);
        let mut decoder = zro();
        decoder.push(head, |_| {}).unwrap();
        decoder.push(rest, |_| {}).unwrap();
        let result = decoder.finish(|_, _| false).unwrap();
        assert_eq!(result.usage.map(|u| u.totals()), Some((12, 5)));
        assert_eq!(result.text, "café");
    }
    for bad in [
        format!("{tail}{stop}{DONE}"),
        format!("{stop}{tail}{tail}{DONE}"),
        format!("{stop}{}{DONE}", tail.replace("one", "two")),
        format!("{stop}{}{DONE}", tail.replace(ZRO_MODEL, "other")),
        wire.replace("one", ""),
    ] {
        let mut decoder = zro();
        assert!(decoder.push(bad.as_bytes(), |_| {}).is_err());
        assert!(decoder.finish(|_, _| false).is_err());
    }
}

#[test]
fn only_zro_accepts_idle_openai_usage_details() {
    use super::super::ZRO_MODEL;
    let parse = |route, chunk: &serde_json::Value| {
        let mut decoder = Decoder::new(1);
        decoder.require_model(ZRO_MODEL, route);
        decoder.push(format!("data: {chunk}\n\n{DONE}").as_bytes(), |_| {})?;
        decoder.finish(|_, _| false)
    };
    let mut chunk = json!({
        "id":"one", "model":ZRO_MODEL, "service_tier":"default",
        "choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":12,"completion_tokens":5}
    });
    assert!(parse(Route::Native, &chunk).is_err());
    assert_eq!(
        parse(Route::Zro, &chunk).unwrap().usage.map(|u| u.totals()),
        Some((12, 5))
    );
    chunk.as_object_mut().unwrap().remove("service_tier");
    for (details, key) in [
        ("prompt_tokens_details", "audio_tokens"),
        ("completion_tokens_details", "audio_tokens"),
        ("completion_tokens_details", "accepted_prediction_tokens"),
        ("completion_tokens_details", "rejected_prediction_tokens"),
    ] {
        let mut frame = chunk.clone();
        frame["usage"][details][key] = json!(0);
        assert_eq!(
            parse(Route::Zro, &frame).unwrap().usage.map(|u| u.totals()),
            Some((12, 5))
        );
        assert!(parse(Route::Native, &frame).is_err());
        frame["usage"][details][key] = json!(1);
        assert!(parse(Route::Zro, &frame).is_err());
    }
}

#[test]
fn cache_splits_cannot_inflate_total_usage() {
    for (fields, expected) in [
        (json!({"prompt_cache_hit_tokens":0}), Some((0, 12))),
        (json!({"prompt_cache_hit_tokens":13}), None),
        (json!({"prompt_cache_miss_tokens":u64::MAX}), None),
        (json!({"prompt_cache_miss_tokens":4}), Some((8, 4))),
        (
            json!({"prompt_cache_hit_tokens":8,"prompt_cache_miss_tokens":4,"prompt_tokens_details":{"cached_tokens":8}}),
            Some((8, 4)),
        ),
        (
            json!({"prompt_cache_hit_tokens":8,"prompt_cache_miss_tokens":5}),
            None,
        ),
        (
            json!({"prompt_cache_hit_tokens":8,"prompt_tokens_details":{"cached_tokens":9}}),
            None,
        ),
        (json!({}), None),
    ] {
        let mut usage = fields;
        usage["prompt_tokens"] = json!(12);
        usage["completion_tokens"] = json!(5);
        let frame = json!({"choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}],"usage":usage});
        let mut d = Decoder::new(1);
        d.push(format!("data: {frame}\n\n{DONE}").as_bytes(), |_| {})
            .unwrap();
        assert_eq!(d.usage().map(|u| u.totals()), Some((12, 5)));
        assert_eq!(d.usage().unwrap().2.and_then(|c| c.split(12)), expected);
    }
}

#[test]
fn rejected_choices_cannot_release_an_answer_or_accept_a_second_choice() {
    for (reason, error) in [("length", "length_stop"), ("content_filter", "refusal")] {
        let end = json!({"choices":[{"index":0,"delta":{},"finish_reason":reason}]});
        let wire = format!("{TEXT}data: {end}\n\n");
        assert_eq!(decode([wire.as_bytes()]), Err("interrupted"));
        assert_eq!(decode([wire.as_bytes(), DONE.as_bytes()]), Err(error));
        assert!(decode([wire.as_bytes(), STOP.as_bytes(), DONE.as_bytes()]).is_err());
    }
}

#[test]
fn invalid_output_cannot_be_repaired_by_appending_a_terminal() {
    for frame in [
        "data: {\"choices\":[],\"choices\":[]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"a\",\"content\":\"b\"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"PRIVATE\"}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"choices\":[{\"index\":1,\"delta\":{}}]}\n\n",
        "data: {\"choices\":[{\"index\":0,\"delta\":{}}],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
        DONE,
    ] {
        let mut d = Decoder::new(1);
        d.push(TEXT.as_bytes(), |_| {}).unwrap();
        let err = d.push(frame.as_bytes(), |_| panic!()).unwrap_err();
        assert!(!err.contains("PRIVATE"));
        assert!(d.push(format!("{STOP}{DONE}").as_bytes(), |_| {}).is_err());
        assert!(d.finish(|_, _| true).is_err());
    }
    for bad in [
        format!("{TEXT}{STOP}{DONE}{DONE}"),
        format!("{TEXT}{STOP}{STOP}{DONE}"),
        tool_stream().replace("tool_calls\"}]", "stop\"}]"),
    ] {
        assert!(decode([bad.as_bytes()]).is_err());
    }
}

#[test]
fn model_binding_and_framing_limits_are_enforced() {
    let mut d = Decoder::new(1);
    d.require_model("pinned-revision", Route::Native);
    assert_eq!(d.push(TEXT.as_bytes(), |_| panic!()), Err("model_mismatch"));
    assert_eq!(decode([b"data: \xff\n\n".as_slice()]), Err("invalid_utf8"));
    assert_eq!(
        decode([vec![b'a'; MAX_RECORD + 1].as_slice()]),
        Err("record_limit")
    );
    let mut d = Decoder::new(1);
    for _ in 0..16 {
        d.push(":x\n\n".repeat(MAX_RECORD / 4).as_bytes(), |_| panic!())
            .unwrap();
    }
    assert_eq!(d.push(b"x", |_| panic!()), Err("response_limit"));
}

#[test]
fn response_limit_retains_only_complete_usage_regardless_of_chunking() {
    use super::super::ZRO_MODEL;
    use crate::session::CacheCounters;
    const LIMIT: usize = 1024 * 1024;
    let counters = CacheCounters {
        hits: Some(8),
        misses: Some(4),
        cached_tokens: Some(8),
    };
    for (route, model) in [
        (Route::Native, "deepseek-20250101"),
        (Route::Zro, ZRO_MODEL),
    ] {
        let decoder = || {
            let mut d = Decoder::new(1);
            d.require_model(model, route);
            d
        };
        let mut stop = json!({"id":"one","model":model,"choices":[{"index":0,"delta":{"content":"café"},"finish_reason":"stop"}]});
        let usage = json!({"prompt_tokens":12,"completion_tokens":5,"prompt_cache_hit_tokens":8,
            "prompt_cache_miss_tokens":4,"prompt_tokens_details":{"cached_tokens":8}});
        let records = if route == Route::Zro {
            let tail = json!({"id":"one","model":model,"choices":[],"usage":usage});
            format!("data: {stop}\n\ndata: {tail}\n\n")
        } else {
            stop["usage"] = usage;
            format!("data: {stop}\n\n")
        };
        let padding = "\n".repeat(LIMIT - records.len() - DONE.len());
        let wire = format!("{padding}{records}{DONE}x");
        for split in [LIMIT, 0] {
            let (prefix, rest) = wire.as_bytes().split_at(split);
            let mut d = decoder();
            let mut preview = String::new();
            d.push(prefix, |s| preview.push_str(s)).unwrap();
            assert_eq!(d.push(rest, |s| preview.push_str(s)), Err("response_limit"));
            assert_eq!(preview, "café", "{model} split {split}");
            assert_eq!(d.usage(), Some(TokenUsage(12, 5, Some(counters))));
            assert!(d.finish(|_, _| false).is_err());
        }
        let mut d = decoder();
        d.push(&vec![b'\n'; LIMIT + 1 - records.len()], |_| panic!())
            .unwrap();
        assert_eq!(d.push(records.as_bytes(), |_| {}), Err("response_limit"));
        assert_eq!(d.usage(), None);
        assert!(d.finish(|_, _| false).is_err());
    }
}

#[test]
fn preview_latency_from_the_final_record_byte() {
    let mut direct = Vec::new();
    let mut framed = Vec::new();
    for _ in 0..100 {
        let mut a = Assembler::new(1);
        let start = Instant::now();
        assert!(a.push(1, Frame::Text("café".as_bytes())).unwrap().is_some());
        direct.push(start.elapsed());
        let mut d = Decoder::new(1);
        d.push(&TEXT.as_bytes()[..TEXT.len() - 1], |_| panic!())
            .unwrap();
        let start = Instant::now();
        d.push(b"\n", |_| framed.push(start.elapsed())).unwrap();
    }
    assert_eq!(framed.len(), direct.len());
    direct.sort_unstable();
    framed.sort_unstable();
    eprintln!("preview p95 direct {:?}, SSE {:?}", direct[94], framed[94]);
    assert!(framed[94].saturating_sub(direct[94]) <= Duration::from_millis(50));
}

#[test]
fn response_and_revision_are_pinned_across_deltas() {
    let id = " café-雪 ";
    let start = json!({"id":id,"model":"pinned","choices":[{"index":0,"delta":{"role":"assistant","content":"yes"}}]});
    let end =
        json!({"id":id,"model":"pinned","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    let wire = format!("data: {start}\r\rdata: {end}\r\rdata: [DONE]\r\r");
    let expected = Some(*blake3::hash(id.as_bytes()).as_bytes());
    for route in [Route::Native, Route::Zro] {
        for split in 0..=wire.len() {
            let (head, tail) = wire.as_bytes().split_at(split);
            let mut d = response_decoder(route);
            assert_eq!(d.response_digest(), None);
            d.push(head, |_| {}).unwrap();
            d.push(tail, |_| {}).unwrap();
            assert_eq!(d.response_digest(), expected, "split {split}");
            assert_eq!(d.finish(|_, _| false).unwrap().text, "yes");
        }
        let mut d = response_decoder(route);
        for byte in wire.as_bytes().chunks(1) {
            d.push(byte, |_| {}).unwrap();
        }
        assert_eq!(d.response_digest(), expected);
    }
}

fn response_frame(id: Option<&str>) -> serde_json::Value {
    let mut frame = json!({"model":"pinned","choices":[{"index":0,"delta":{"content":"yes"}}]});
    if let Some(id) = id {
        frame["id"] = json!(id);
    }
    frame
}

fn response_decoder(route: Route) -> Decoder {
    let mut d = Decoder::new(1);
    d.require_model("pinned", route);
    d
}

fn push_response(d: &mut Decoder, frame: &serde_json::Value) -> Result<(), &'static str> {
    d.push(format!("data: {frame}\n\n").as_bytes(), |_| {})
}

#[test]
fn response_ids_are_optional_only_until_bound_on_native() {
    let no_id = response_frame(None);
    let stop = json!({"model":"pinned","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    let mut d = response_decoder(Route::Native);
    d.push(
        format!("data: {no_id}\n\ndata: {stop}\n\n{DONE}").as_bytes(),
        |_| {},
    )
    .unwrap();
    assert_eq!(d.response_digest(), None);
    assert_eq!(d.finish(|_, _| false).unwrap().text, "yes");

    for (route, error) in [
        (Route::Native, "response_mismatch"),
        (Route::Zro, "missing_response_id"),
    ] {
        let mut d = response_decoder(route);
        if route == Route::Native {
            push_response(&mut d, &no_id).unwrap();
            assert_eq!(d.response_digest(), None);
        } else {
            assert_eq!(push_response(&mut d, &no_id), Err(error));
            assert_eq!(d.response_digest(), None);
            d = response_decoder(route);
        }
        push_response(&mut d, &response_frame(Some("one"))).unwrap();
        let expected = Some(*blake3::hash(b"one").as_bytes());
        assert_eq!(d.response_digest(), expected);
        assert_eq!(push_response(&mut d, &no_id), Err(error));
        assert_eq!(d.response_digest(), expected);
    }
}

#[test]
fn response_id_validation_is_bounded_and_does_not_apply_to_tool_ids() {
    for route in [Route::Native, Route::Zro] {
        for id in ["x".repeat(512), "é".repeat(256)] {
            let mut d = response_decoder(route);
            push_response(&mut d, &response_frame(Some(&id))).unwrap();
            assert_eq!(
                d.response_digest(),
                Some(*blake3::hash(id.as_bytes()).as_bytes())
            );
        }
        for (id, error) in [
            (String::new(), "missing_response_id"),
            (" \u{2003} ".into(), "missing_response_id"),
            ("x\nvalue".into(), "invalid_response_id"),
            ("x\u{85}value".into(), "invalid_response_id"),
            ("x".repeat(513), "invalid_response_id"),
            ("é".repeat(257), "invalid_response_id"),
        ] {
            let mut d = response_decoder(route);
            assert_eq!(
                push_response(&mut d, &response_frame(Some(&id))),
                Err(error)
            );
            assert_eq!(d.response_digest(), None);
        }
    }
    let wire = tool_stream().replace("call-1", "call\\u0001id");
    assert_eq!(
        decode([wire.as_bytes()]).unwrap().calls[0].wire_id,
        "call\u{1}id"
    );
}

#[test]
fn response_binding_survives_later_errors_but_not_invalid_envelopes() {
    let first = response_frame(Some("one"));
    let expected = Some(*blake3::hash(b"one").as_bytes());
    for route in [Route::Native, Route::Zro] {
        let mut wrong_model = first.clone();
        wrong_model["model"] = json!("other");
        let mut d = response_decoder(route);
        assert_eq!(push_response(&mut d, &wrong_model), Err("model_mismatch"));
        assert_eq!(d.response_digest(), None);

        let mut bad_choice = first.clone();
        bad_choice["choices"][0]["index"] = json!(1);
        let mut d = response_decoder(route);
        assert_eq!(push_response(&mut d, &bad_choice), Err("unexpected_choice"));
        assert_eq!(d.response_digest(), expected);

        for (field, value, error) in [
            ("id", "two", "response_mismatch"),
            ("id", "bad\nid", "invalid_response_id"),
            ("model", "other", "model_mismatch"),
        ] {
            let mut bad = first.clone();
            bad[field] = json!(value);
            let mut d = response_decoder(route);
            let wire = format!("data: {first}\n\ndata: {bad}\n\n");
            assert_eq!(d.push(wire.as_bytes(), |_| {}), Err(error));
            assert_eq!(d.response_digest(), expected);
        }
    }
    let mut invalid_provider = first;
    invalid_provider["service_tier"] = json!("default");
    let mut d = response_decoder(Route::Native);
    assert_eq!(
        push_response(&mut d, &invalid_provider),
        Err("invalid_chunk")
    );
    assert_eq!(d.response_digest(), None);
}

#[test]
fn crlf_octets_count_toward_record_limits() {
    let mut d = Decoder::new(1);
    let data = format!(":{}\r\n\r\n", "x".repeat(MAX_RECORD - 5));
    d.push(data.as_bytes(), |_| panic!()).unwrap();
    let data = format!(":{}\r\n\r\n", "x".repeat(MAX_RECORD - 4));
    assert_eq!(d.push(data.as_bytes(), |_| panic!()), Err("record_limit"));
}

#[test]
fn zro_null_placeholders_and_billed_usage_are_profile_specific() {
    use super::super::ZRO_MODEL;
    let first = json!({"model":ZRO_MODEL,"id":"one","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}],"prompt_token_ids":null,"prompt_text":null});
    let call = json!({"id":"c","type":"function","index":0,"function":{"name":"grep"}});
    let start = json!({"model":ZRO_MODEL,"id":"one","choices":[{"index":0,"delta":{"tool_calls":[call]},"token_ids":null}]});
    let end = json!({"model":ZRO_MODEL,"id":"one","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"query\":\"needle\"}"}}]},"finish_reason":"tool_calls","stop_reason":null,"token_ids":null}]});
    let usage = json!({"model":ZRO_MODEL,"id":"one","choices":[],"usage":{"prompt_tokens":309,"completion_tokens":43,"total_tokens":352,"prompt_tokens_details":{"cached_tokens":0,"created_cache_tokens":0},"completion_tokens_details":{"reasoning_tokens":0},"cost":0.00014}});
    let wire = format!("data: {first}\n\ndata: {start}\n\ndata: {end}\n\ndata: {usage}\n\n{DONE}");
    let parse = |route, input: &str| {
        let mut decoder = Decoder::new(1);
        decoder.require_model(ZRO_MODEL, route);
        for b in input.as_bytes().chunks(1) {
            decoder.push(b, |_| {})?;
        }
        decoder.finish(|name, args| name == "grep" && args == r#"{"query":"needle"}"#)
    };
    let terminal = parse(Route::Zro, &wire).unwrap();
    assert_eq!(terminal.usage.map(|u| u.totals()), Some((309, 43)));
    assert_eq!(terminal.calls[0].wire_id, "c");
    for field in [
        "prompt_token_ids",
        "prompt_text",
        "token_ids",
        "stop_reason",
    ] {
        let bad = wire.replace(
            &format!("\"{field}\":null"),
            &format!("\"{field}\":\"unexpected\""),
        );
        assert_ne!(bad, wire);
        assert!(parse(Route::Zro, &bad).is_err());
    }
    assert!(parse(Route::Zro, &wire.replace("0.00014", "-1.0")).is_err());
    assert!(
        parse(
            Route::Zro,
            &wire.replace("\"created_cache_tokens\":0", "\"created_cache_tokens\":1")
        )
        .is_err()
    );
    let mut native = Decoder::new(1);
    native.require_model(ZRO_MODEL, Route::Native);
    assert!(
        native
            .push(format!("data: {first}\n\n").as_bytes(), |_| {})
            .is_err()
    );
}
