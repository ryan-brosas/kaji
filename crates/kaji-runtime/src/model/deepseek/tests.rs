//! Synthetic credentials and a loopback-only transport. No provider account,
//! environment credential lookup, TLS override or live HTTP endpoint.
use super::*;
use crate::session::TurnId;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
};

const MARKER: &str = "SYNTHETIC_CREDENTIAL_776";
const REVISION: &str = "deepseek-fixture-20260228";

fn options() -> DeepSeekOptions {
    DeepSeekOptions {
        revision: REVISION.into(),
        account: "test-account".into(),
        max_cost_microusd: 100,
        request_bound_microusd: 40,
        guest: false,
        approved_non_thinking_tools: true,
        revocation: CancellationToken::new(),
    }
}

fn request(attempt: u64) -> Request {
    Request {
        turn: TurnId(1),
        attempt,
        prompt: "lookup".into(),
        input: crate::context::project("lookup", &[], 6912, |_| true).unwrap(),
        exchange: 0,
        target: "memory".into(),
        previews: tokio::sync::broadcast::channel(4).0,
    }
}

fn credential() -> Option<String> {
    Some(MARKER.into())
}

fn local() -> (DeepSeek, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut model = DeepSeek::new(options()).unwrap();
    model.client = client().build().unwrap();
    model.endpoint = Url::parse(&format!(
        "http://{}/chat/completions",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    (model, listener)
}

fn serve(
    listener: &TcpListener,
    respond: impl FnOnce(TcpStream, String) + Send + 'static,
) -> thread::JoinHandle<()> {
    let listener = listener.try_clone().unwrap();
    thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("POST /chat/completions "));
        let mut length = None;
        let mut authorized = false;
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').unwrap();
            if name.eq_ignore_ascii_case("content-length") {
                length = Some(value.trim().parse::<usize>().unwrap());
            }
            if name.eq_ignore_ascii_case("authorization") {
                authorized = value.trim() == format!("Bearer {MARKER}");
            }
        }
        assert!(authorized);
        let mut body = vec![0; length.unwrap()];
        reader.read_exact(&mut body).unwrap();
        let text = String::from_utf8(body).unwrap();
        assert!(!text.contains(MARKER));
        let input: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(input["model"], REVISION);
        assert_eq!(input["thinking"]["type"], "disabled");
        assert_eq!(input["max_tokens"], 1024);
        assert_eq!(input["tools"].as_array().unwrap().len(), 3);
        assert!(input.get("catalog_version").is_none());
        respond(reader.into_inner(), text);
    })
}

fn no_more(listener: TcpListener) {
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn only_operator_approved_pinned_profiles_activate() {
    for invalid in [
        "deepseek-chat",
        "deepseek-reasoner-20260228",
        "deepseek-foo-20260229",
        "deepseek-latest-20250201",
        "ftp://host/other-20250301",
        "deepseek-foo-20251032",
    ] {
        let mut o = options();
        o.revision = invalid.into();
        assert!(matches!(DeepSeek::new(o), Err(Error::Denied)));
    }
    let mut o = options();
    o.approved_non_thinking_tools = false;
    assert!(matches!(DeepSeek::new(o), Err(Error::Denied)));
    let mut o = options();
    o.account.clear();
    assert!(matches!(DeepSeek::new(o), Err(Error::Denied)));
    let mut o = options();
    o.request_bound_microusd = 0;
    assert!(matches!(DeepSeek::new(o), Err(Error::Denied)));
}

#[tokio::test]
async fn preflight_rejects_missing_auth_limits_and_revocation_without_sending() {
    let (model, listener) = local();
    assert_eq!(
        model.invoke(request(1), || None).await,
        Err("missing_credential")
    );
    let mut input = request(1);
    input.input.resize(6913, b' ');
    assert_eq!(model.invoke(input, || panic!()).await, Err("context_limit"));
    assert_eq!(
        model.invoke(request(3), || panic!()).await,
        Err("cost_limit")
    );
    model.options.revocation.cancel();
    assert_eq!(
        model.invoke(request(1), || panic!()).await,
        Err("binding_revoked")
    );
    no_more(listener);
}

#[tokio::test]
async fn auth_and_redirect_never_expose_the_body_or_issue_a_second_post() {
    for (status, expected) in [
        ("401 Unauthorized", "credential_rejected"),
        ("307 Temporary Redirect", "redirect_rejected"),
    ] {
        let (model, listener) = local();
        let endpoint = model.endpoint.clone();
        let server = serve(&listener, move |mut socket, _| {
            write!(socket,"HTTP/1.1 {status}\r\nLocation: {endpoint}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{MARKER}",MARKER.len()).unwrap();
        });
        let input = request(1);
        let mut previews = input.previews.subscribe();
        let err = model.invoke(input, credential).await.unwrap_err();
        assert!(!err.contains(MARKER));
        assert_eq!(err, expected);
        assert!(previews.try_recv().is_err());
        tokio::task::spawn_blocking(move || server.join().unwrap())
            .await
            .unwrap();
        no_more(listener);
    }
}

#[tokio::test]
async fn one_post_streams_a_preview_and_returns_verified_usage() {
    let (model, listener) = local();
    let server = serve(&listener, |mut socket, _| {
        let chunk = json!({"model":REVISION,"id":"one","choices":[{"index":0,"delta":{"content":"café"},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":10,"completion_tokens":3,"prompt_cache_hit_tokens":4}});
        let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=UTF-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    });
    let input = request(1);
    let mut previews = input.previews.subscribe();
    let terminal = model.invoke(input, credential).await.unwrap();
    assert_eq!(terminal.text, "café");
    assert_eq!(terminal.usage, Some((10, 3)));
    assert_eq!(previews.try_recv().unwrap().text, "café");
    assert!(!format!("{terminal:?}").contains(MARKER));
    assert_eq!(
        model.invoke(request(1), credential).await,
        Err("already_submitted")
    );
    tokio::task::spawn_blocking(move || server.join().unwrap())
        .await
        .unwrap();
    no_more(listener);
}

#[tokio::test]
async fn cancelled_and_interrupted_submissions_are_never_retried() {
    for revoke in [false, true] {
        let (model, listener) = local();
        let cancel = model.options.revocation.clone();
        let server = serve(&listener, move |mut socket, _| {
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: ").unwrap();
            if revoke {
                cancel.cancel();
                let mut byte = [0];
                assert_eq!(socket.read(&mut byte).unwrap(), 0);
            }
        });
        assert_eq!(
            model.invoke(request(1), credential).await,
            Err("interrupted")
        );
        assert!(model.invoke(request(1), credential).await.is_err());
        tokio::task::spawn_blocking(move || server.join().unwrap())
            .await
            .unwrap();
        no_more(listener);
    }
}

impl DeepSeek {
    async fn invoke(
        &self,
        mut request: Request,
        credential: impl FnOnce() -> Option<String>,
    ) -> Result<Terminal, &'static str> {
        request.input = self.prepare(request.attempt, request.input)?;
        self.submit_prepared(request, credential).await
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn owner_commits_the_exact_wire_body_and_blocks_an_unfunded_followup() {
    use crate::{
        actions::{Inspector, Repository},
        composition::Profile,
        session::{Change, Command, CommandId, Feed, Session, SessionHandle},
    };
    use std::sync::{Arc, Mutex};
    struct Loopback(DeepSeek);
    impl Model for Loopback {
        fn prepare(&self, attempt: u64, projection: Vec<u8>) -> Result<Vec<u8>, &'static str> {
            self.0.prepare(attempt, projection)
        }
        fn run(&self, request: Request) -> Running<'_> {
            Box::pin(async move {
                self.0
                    .submit_prepared(request, credential)
                    .await
                    .map_err(String::from)
            })
        }
    }
    let (mut model, listener) = local();
    model.options.max_cost_microusd = model.options.request_bound_microusd;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let server = serve(&listener, move |mut socket, text| {
        tx.send(text).unwrap();
        let call = json!({"index":0,"type":"function","id":"provider-call","function":{"name":"grep","arguments":r#"{"query":"needle"}"#}});
        let chunk = json!({"model":REVISION,"id":"one","choices":[{"index":0,"delta":{"tool_calls":[call]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":150,"completion_tokens":30}});
        let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    });
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("sample.rs"), "needle").unwrap();
    let workspace = Inspector::open(root.path(), vec!["sample.rs".into()]).unwrap();
    let owner = Session::start(Profile::new(
        Arc::new(Repository(Mutex::new(workspace))),
        Arc::new(Loopback(model)),
    ))
    .await
    .unwrap();
    let handle = owner.handle();
    let mut feed = handle.subscribe(None);
    handle
        .submit(
            CommandId(1),
            Command::Ask {
                text: "find the needle".into(),
            },
        )
        .await
        .unwrap();
    let mut changes = Vec::new();
    timeout(Duration::from_secs(10), async {
        loop {
            let event = feed.next().await.unwrap().unwrap();
            let done = matches!(
                event.change,
                Change::Failed { .. } | Change::ReconciliationRequired
            );
            changes.push(event.change);
            if done {
                break;
            }
        }
    })
    .await
    .unwrap();
    owner.shutdown().await.unwrap();
    server.join().unwrap();
    no_more(listener);
    let body = rx.await.unwrap();
    assert!(changes.contains(&Change::Prepared {
        bytes: body.len(),
        digest: blake3::hash(body.as_bytes()).to_hex().to_string()
    }));
    assert!(changes.contains(&Change::Usage {
        input: 150,
        output: 30
    }));
    assert_eq!(
        changes
            .iter()
            .filter(|c| matches!(c, Change::Reserved(_)))
            .count(),
        1
    );
    assert_eq!(
        changes
            .iter()
            .filter(|c| matches!(c, Change::ToolSettled { .. }))
            .count(),
        1
    );
    assert_eq!(
        changes.last(),
        Some(&Change::Failed {
            code: "cost_limit".into()
        })
    );
    assert!(!serde_json::to_string(&changes).unwrap().contains(MARKER));
}
