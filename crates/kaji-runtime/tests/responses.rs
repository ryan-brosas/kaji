#![cfg(all(feature = "local", target_os = "linux"))]

use kaji_runtime::session::*;
use serde_json::{Value, json};
use std::{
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
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("log"), "first\n界\n").unwrap();
    let owner = Session::open(OpenOptions {
        root,
        state_dir: tmp.path().join("state"),
        allowed: vec!["log".into()],
        allow_directories: false,
        profile: ModelProfile::Fixture {
            responses,
            excerpts: vec![("log".into(), 2, "界\n".into())],
        },
        pause_after_tool: false,
        target: Target::New,
    })
    .await
    .unwrap();
    let client = owner.handle();
    let mut events = client.subscribe(None);
    let text = "Where is 界?".into();
    client
        .submit(CommandId(1), Command::Ask { text })
        .await
        .unwrap();
    let mut usage = Vec::new();
    let mut settled = Vec::new();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(10), events.next());
        match next.await.unwrap().unwrap().unwrap().change {
            Change::Usage { input, output, .. } => usage.push((input, output)),
            Change::ToolSettled { evidence } => settled.push(evidence),
            Change::Answer { text, cites } => {
                assert_eq!(text, ANSWER);
                assert_eq!(settled.len(), 2);
                assert_ne!(settled[0], settled[1]);
                assert_eq!(cites, [settled[1]]);
                break;
            }
            change @ (Change::Failed { .. } | Change::ReconciliationRequired) => {
                panic!("{change:?}")
            }
            _ => {}
        }
    }
    assert_eq!(usage, expected);
    owner.shutdown().await.unwrap();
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
