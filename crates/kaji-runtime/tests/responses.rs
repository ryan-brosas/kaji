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
    let usage = json!({"input_tokens":12,"output_tokens":4});
    let done = json!({"id":id,"status":"completed","output":[item],"usage":usage});
    emit("completed", json!({"response":done}));
    receive(body)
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

async fn run(mut responses: Vec<Response>) {
    let answer = "界 on line two.";
    let part = json!({"type":"output_text","text":answer,"annotations":[]});
    let message = json!({"type":"message","id":"msg_1","status":"completed",
        "role":"assistant","content":[part]});
    let empty = json!({"type":"output_text","text":"","annotations":[]});
    let updates = [
        ("content_part.added", json!({"part":empty})),
        ("output_text.delta", json!({"delta":"界"})),
        ("output_text.delta", json!({"delta":" on line two."})),
        ("output_text.done", json!({"text":answer})),
        ("content_part.done", json!({"part":part})),
    ];
    responses.push(replay(message, updates));
    let attempts = responses.len();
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
    loop {
        let next = tokio::time::timeout(Duration::from_secs(10), events.next());
        match next.await.unwrap().unwrap().unwrap().change {
            Change::Usage { input, output, .. } => usage.push((input, output)),
            Change::Answer { text, cites } => {
                assert_eq!(text, answer);
                assert_eq!(cites.len(), 1);
                break;
            }
            change @ (Change::Failed { .. } | Change::ReconciliationRequired) => {
                panic!("{change:?}")
            }
            _ => {}
        }
    }
    assert_eq!(usage, vec![(12, 4); attempts]);
    owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn streamed_functions_and_answer_reach_a_direct_session() {
    run(vec![
        call("grep", r#"{"query":"界"}"#),
        call("read", r#"{"handle":"$last","count":1}"#),
    ])
    .await;
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn streamed_function_and_answer_reach_a_guest_session() {
    let source = r#"{let hit=kaji.grep("界").await?; Ok(kaji.read(hit,1).await?)}"#;
    let args = json!({"source":source}).to_string();
    run(vec![call("fabric_exec", &args)]).await;
}
