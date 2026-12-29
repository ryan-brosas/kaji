#![cfg(all(feature = "local", target_os = "linux"))]

use kaji_runtime::session::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::{BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};

// Keep the transport local. The decoder sees only the SSE body, one byte at
// a time even when TCP coalesces the writes either side of the UTF-8 split.
fn receive(body: String) -> Response {
    const POST: &[u8] = b"POST /v1/responses HTTP/1.0\r\nContent-Length: 2\r\n\r\n{}";
    const OK: &[u8] = b"HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = [0; POST.len()];
        socket.read_exact(&mut request).unwrap();
        assert_eq!(request, POST);
        socket.write_all(OK).unwrap();
        let split = body.find('界').map_or(body.len() / 2, |i| i + 1);
        let (head, tail) = body.as_bytes().split_at(split);
        socket.write_all(head).unwrap();
        socket.write_all(tail).unwrap();
    });
    client.write_all(POST).unwrap();
    let mut input = BufReader::new(client);
    let mut header = [0; OK.len()];
    input.read_exact(&mut header).unwrap();
    assert_eq!(header, OK);
    let mut stream = ResponsesStream::new();
    for byte in input.bytes() {
        stream.push(&[byte.unwrap()]).unwrap();
    }
    server.join().unwrap();
    stream.finish().unwrap()
}

fn replay<const N: usize>(item: Value, updates: [(&str, Value); N]) -> Response {
    let mut body = String::new();
    let mut sequence = 0;
    let mut emit = |kind: &str, mut data: Value| {
        let event = format!("response.{kind}");
        data["type"] = json!(event);
        data["sequence_number"] = json!(sequence);
        sequence += 1;
        body.push_str(&format!("event: {event}\ndata: {data}\n\n"));
    };
    let id = format!("resp_{}", item["id"].as_str().unwrap());
    let mut initial = item.clone();
    initial["status"] = json!("in_progress");
    if item["type"] == "function_call" {
        initial["arguments"] = json!("");
    } else {
        initial["content"] = json!([]);
    }
    let created = json!({"response":{"id":id,"status":"in_progress","output":[]}});
    emit("created", created);
    let added = json!({"output_index":0,"item":initial});
    emit("output_item.added", added);
    for (kind, mut data) in updates {
        data["output_index"] = json!(0);
        data["item_id"] = item["id"].clone();
        if item["type"] == "message" {
            data["content_index"] = json!(0);
        }
        emit(kind, data);
    }
    emit("output_item.done", json!({"output_index":0,"item":item}));
    let input = match item["name"].as_str() {
        Some("grep") => 10,
        Some(_) => 12,
        None => 14,
    };
    let usage = json!({"input_tokens":input,"output_tokens":4});
    let done = json!({"id":id,"status":"completed","output":[item],"usage":usage});
    emit("completed", json!({"response":done}));
    let response = receive(body);
    assert_eq!(response.usage, Some((input, 4)));
    response
}

fn call(name: &str, args: &str) -> Response {
    let id = format!("call_{name}");
    let item = json!({"type":"function_call","id":format!("fc_{name}"),"call_id":id,
        "status":"completed","name":name,"arguments":args});
    let updates = [
        ("function_call_arguments.delta", json!({"delta":"{"})),
        ("function_call_arguments.delta", json!({"delta":&args[1..]})),
        ("function_call_arguments.done", json!({"arguments":args})),
    ];
    let response = replay(item, updates);
    assert_eq!(response.calls, [(id, name.into(), args.into())]);
    response
}

const ANSWER: &str = "界 on line two.";
const GREP: &str = r#"{"query":"界"}"#;
const READ: &str = r#"{"handle":"$last","count":1}"#;

fn answer() -> Response {
    let part = json!({"type":"output_text","text":ANSWER,"annotations":[]});
    let message = json!({"type":"message","id":"msg_1","status":"completed",
        "role":"assistant","content":[part]});
    let empty = json!({"type":"output_text","text":"","annotations":[]});
    let updates = [
        ("content_part.added", json!({"part":empty})),
        ("output_text.delta", json!({"delta":"界"})),
        ("output_text.delta", json!({"delta":" on line two."})),
        ("output_text.done", json!({"text":ANSWER})),
        ("content_part.done", json!({"part":part})),
    ];
    replay(message, updates)
}

fn messages(tool: Option<&str>, content: &str) -> Response {
    let (block, delta, stop) = match tool {
        Some(name) => (
            json!({"type":"tool_use","id":format!("toolu_{name}"),"name":name,"input":{}}),
            json!({"type":"input_json_delta","partial_json":content}),
            "tool_use",
        ),
        None => (
            json!({"type":"text","text":""}),
            json!({"type":"text_delta","text":content}),
            "end_turn",
        ),
    };
    let mut stream = MessagesStream::new();
    let mut emit = |kind: &str, mut data: Value| {
        data["type"] = json!(kind);
        let frame = format!("event: {kind}\ndata: {data}\n\n");
        for byte in frame.as_bytes().chunks(1) {
            stream.push(byte).unwrap();
        }
    };
    let input = match tool {
        Some("grep") => 21,
        Some(_) => 23,
        None => 25,
    };
    let message = json!({"type":"message","id":format!("msg_{}",tool.unwrap_or("answer")),
        "role":"assistant","model":"fixture","content":[],"stop_reason":null,
        "usage":{"input_tokens":input,"output_tokens":1}});
    emit("message_start", json!({"message":message}));
    emit(
        "content_block_start",
        json!({"index":0,"content_block":block}),
    );
    emit("content_block_delta", json!({"index":0,"delta":delta}));
    emit("content_block_stop", json!({"index":0}));
    let end = json!({"delta":{"stop_reason":stop},"usage":{"output_tokens":5}});
    emit("message_delta", end);
    emit("message_stop", json!({}));
    let response = stream.finish().unwrap();
    assert_eq!(response.usage, Some((input, 5)));
    response
}

async fn run(responses: Vec<Response>) {
    let expected: Vec<_> = responses.iter().map(|r| r.usage.unwrap()).collect();
    let calls: Vec<_> = responses
        .iter()
        .flat_map(|r| r.calls.iter().cloned())
        .collect();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("log"), "first\n界\n").unwrap();
    let options = |target| OpenOptions {
        root: root.clone(),
        state_dir: tmp.path().join("state"),
        allowed: vec!["log".into()],
        allow_directories: false,
        profile: ModelProfile::Fixture {
            responses: responses.clone(),
            excerpts: vec![("log".into(), 2, "界\n".into())],
        },
        pause_after_tool: false,
        target,
    };
    let owner = Session::open(options(Target::New)).await.unwrap();
    let id = owner.id();
    let client = owner.handle();
    let mut events = client.subscribe(None);
    let text = "Where is 界?".into();
    client
        .submit(CommandId(1), Command::Ask { text })
        .await
        .unwrap();
    let mut usage = Vec::new();
    let mut settled = Vec::new();
    let cursor = loop {
        let next = tokio::time::timeout(Duration::from_secs(10), events.next());
        let event = next.await.unwrap().unwrap().unwrap();
        match event.change {
            Change::Usage { input, output, .. } => usage.push((input, output)),
            Change::ToolSettled { evidence } => settled.push(evidence),
            Change::Answer { text, cites } => {
                assert_eq!(text, ANSWER);
                assert_eq!(settled.len(), 2);
                assert_ne!(settled[0], settled[1]);
                assert_eq!(cites, [settled[1]]);
                break event.cursor;
            }
            change @ (Change::Failed { .. } | Change::ReconciliationRequired) => {
                panic!("{change:?}")
            }
            _ => {}
        }
    };
    assert_eq!(usage, expected);
    owner.shutdown().await.unwrap();
    assert_previews(|| options(Target::Existing(id)), cursor, &calls).await;
}

async fn assert_previews(
    open: impl Fn() -> OpenOptions,
    cursor: Cursor,
    calls: &[(String, String, String)],
) {
    const LIMIT: usize = 64 * 1024;
    let mut previews = Vec::new();
    for format in [RequestFormat::Responses, RequestFormat::Messages] {
        let bytes = Session::preview_request(open(), Some(cursor.clone()), format, LIMIT)
            .await
            .unwrap();
        assert!(bytes.len() <= LIMIT);
        assert_eq!(
            bytes,
            Session::preview_request(open(), None, format, LIMIT)
                .await
                .unwrap()
        );
        assert!(
            Session::preview_request(open(), Some(cursor.clone()), format, 0)
                .await
                .is_err()
        );
        assert_eq!(
            bytes,
            Session::preview_request(open(), Some(cursor.clone()), format, LIMIT)
                .await
                .unwrap()
        );
        previews.push(serde_json::from_slice::<Value>(&bytes).unwrap());
    }
    let responses = &previews[0];
    let messages = &previews[1];
    assert!(!responses["instructions"].as_str().unwrap().is_empty());
    assert!(!messages["system"].as_str().unwrap().is_empty());
    let guest = calls[0].1 == "fabric_exec";
    let expected_tools = if guest {
        vec!["fabric_exec"]
    } else {
        vec!["find", "grep", "read"]
    };
    for request in &previews {
        let names: Vec<_> = request["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected_tools);
    }
    let input = responses["input"].as_array().unwrap();
    let transcript = messages["messages"].as_array().unwrap();
    assert_eq!(input.len(), 1 + 2 * calls.len());
    assert_eq!(transcript.len(), 1 + 2 * calls.len());
    for user in [&input[0], &transcript[0]] {
        assert_eq!(user["role"], "user");
        assert!(user["content"].to_string().contains("Where is 界?"));
    }
    let mut ids = BTreeSet::new();
    for (i, (_, name, args)) in calls.iter().enumerate() {
        let call = &input[1 + 2 * i];
        let result = &input[2 + 2 * i];
        let assistant = &transcript[1 + 2 * i];
        let user = &transcript[2 + 2 * i];
        assert_eq!(call["type"], "function_call");
        assert_eq!(result["type"], "function_call_output");
        assert_eq!(assistant["role"], "assistant");
        assert_eq!(user["role"], "user");
        let uses = assistant["content"].as_array().unwrap();
        let results = user["content"].as_array().unwrap();
        assert_eq!(uses.len(), 1);
        assert_eq!(results.len(), 1);
        let tool_use = &uses[0];
        let tool_result = &results[0];
        assert_eq!(tool_use["type"], "tool_use");
        assert_eq!(tool_result["type"], "tool_result");
        let id = call["call_id"].as_str().unwrap();
        assert!(!id.is_empty() && ids.insert(id));
        assert!(!calls.iter().any(|(original, _, _)| original == id));
        assert_eq!(result["call_id"], id);
        assert_eq!(tool_use["id"], id);
        assert_eq!(tool_result["tool_use_id"], id);
        assert_eq!(call["name"], *name);
        assert_eq!(tool_use["name"], *name);
        let arguments: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
        assert!(arguments.is_object());
        assert_eq!(tool_use["input"], arguments);
        let expected: Value = serde_json::from_str(args).unwrap();
        if name == "read" {
            assert_eq!(arguments["count"], expected["count"]);
            assert!(!arguments["handle"].as_str().unwrap().is_empty());
        } else {
            assert_eq!(arguments, expected);
        }
        let output = result["output"].as_str().unwrap();
        assert_eq!(tool_result["content"], output);
        let output: Value = serde_json::from_str(output).unwrap();
        if name == "read" {
            assert_eq!(output["text"], "界\n");
        } else if name == "fabric_exec" {
            assert_eq!(output["Ok"]["text"], "界\n");
        }
    }
}

#[tokio::test]
async fn streamed_functions_and_answer_reach_a_direct_session() {
    run(vec![call("grep", GREP), call("read", READ), answer()]).await;
}

#[tokio::test]
async fn switching_between_responses_and_messages_preserves_evidence_and_usage() {
    run(vec![
        call("grep", GREP),
        messages(Some("read"), READ),
        answer(),
    ])
    .await;
    run(vec![
        messages(Some("grep"), GREP),
        call("read", READ),
        messages(None, ANSWER),
    ])
    .await;
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn streamed_function_and_answer_reach_a_guest_session() {
    let source = r#"{let hit=kaji.grep("界").await?; Ok(kaji.read(hit,1).await?)}"#;
    let args = json!({"source":source}).to_string();
    run(vec![call("fabric_exec", &args), answer()]).await;
}
