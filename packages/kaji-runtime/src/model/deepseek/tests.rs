//! Synthetic credentials and a loopback-only transport. No provider account,
//! environment credential lookup, TLS override or live HTTP endpoint.
mod replacement;
mod replay;

use super::*;
use crate::session::{Change, TurnId};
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
        observed_usage: Default::default(),
        response_start: None,
    }
}

fn credential() -> Option<String> {
    Some(MARKER.into())
}

fn local(route: Route) -> (DeepSeek, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = options();
    if route == Route::Zro {
        config.revision = ZRO_MODEL.into();
    }
    let mut model = DeepSeek::new(route, config, client()).unwrap();
    model.client = client().build().unwrap();
    model.endpoint = Url::parse(&format!(
        "http://{}{}",
        listener.local_addr().unwrap(),
        model.endpoint.path()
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
        let (socket, body) = read_post(&listener);
        respond(socket, body);
    })
}

fn read_post(listener: &TcpListener) -> (TcpStream, String) {
    let (socket, _) = listener.accept().unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let zro = line.starts_with("POST /v1/chat/completions ");
    assert!(zro || line.starts_with("POST /chat/completions "));
    let mut infra_only = None;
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
        if name.eq_ignore_ascii_case("x-zro-infra-only") {
            assert!(infra_only.replace(value.trim().to_owned()).is_none());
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
    if zro {
        assert_eq!(infra_only.as_deref(), Some("true"));
        assert_eq!(input["model"], "deepseek-v4.1-flash-1214");
        assert_eq!(input["reasoning_effort"], "none");
        assert_eq!(input["stream_options"], json!({"include_usage":true}));
        assert!(input.get("thinking").is_none());
    } else {
        assert!(infra_only.is_none());
        assert_eq!(input["model"], REVISION);
        assert_eq!(input["thinking"]["type"], "disabled");
        let tools = input["tools"].as_array().unwrap();
        let guest = tools[0]["function"]["name"] == "fabric_exec";
        assert_eq!(tools.len(), if guest { 1 } else { 3 });
        assert!(input.get("reasoning_effort").is_none());
        assert!(input.get("stream_options").is_none());
    }
    assert_eq!(input["max_tokens"], 1024);
    assert_eq!(input["stream"], true);
    assert!(text.len() <= INPUT as usize);
    assert!(input.get("catalog_version").is_none());
    (reader.into_inner(), text)
}

fn no_more(listener: TcpListener) {
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn zro_pins_one_revision_origin_and_credential_source() {
    assert_eq!(Route::Native.credential_env(), "KAJI_DEEPSEEK_API_KEY");
    assert_eq!(Route::Zro.credential_env(), "KAJI_ZRO_API_KEY");
    let mut config = options();
    for revision in [
        REVISION,
        "deepseek-v4.1-flash",
        "zro/deepseek-v4.1-flash-1214",
        "deepseek-v4.1-flash-1215",
    ] {
        config.revision = revision.into();
        assert!(matches!(
            Route::Zro.bind(config.clone(), None),
            Err(Error::Denied)
        ));
    }
    config.revision = ZRO_MODEL.into();
    assert!(matches!(
        Route::Native.bind(config.clone(), None),
        Err(Error::Denied)
    ));
    let model = DeepSeek::new(Route::Zro, config.clone(), client()).unwrap();
    assert_eq!(
        model.endpoint.as_str(),
        "https://zro.moonmath.ai/v1/chat/completions"
    );
    assert_eq!(model.label(), "zro");
    config.approved_non_thinking_tools = false;
    assert!(matches!(Route::Zro.bind(config, None), Err(Error::Denied)));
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
        assert!(matches!(
            DeepSeek::new(Route::Native, o, client()),
            Err(Error::Denied)
        ));
    }
    let mut o = options();
    o.approved_non_thinking_tools = false;
    assert!(matches!(
        DeepSeek::new(Route::Native, o, client()),
        Err(Error::Denied)
    ));
    let mut o = options();
    o.account.clear();
    assert!(matches!(
        DeepSeek::new(Route::Native, o, client()),
        Err(Error::Denied)
    ));
    let mut o = options();
    o.request_bound_microusd = 0;
    assert!(matches!(
        DeepSeek::new(Route::Native, o, client()),
        Err(Error::Denied)
    ));
}

#[tokio::test]
async fn preflight_rejects_missing_auth_limits_and_revocation_without_sending() {
    for route in [Route::Native, Route::Zro] {
        let (model, listener) = local(route);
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
}

#[tokio::test]
async fn auth_and_redirect_never_expose_the_body_or_issue_a_second_post() {
    for route in [Route::Native, Route::Zro] {
        for (status, expected) in [
            ("401 Unauthorized", "credential_rejected"),
            ("307 Temporary Redirect", "redirect_rejected"),
        ] {
            let (model, listener) = local(route);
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
}

#[tokio::test]
async fn owner_records_only_http_429_without_retrying_the_request() {
    use Change::{Accepted, Prepared, ReconciliationRequired, Reserved};
    for route in [Route::Native, Route::Zro] {
        for (status, headers, seconds) in [
            (429, "Retry-After: 17\r\n", Some(17)),
            (429, "Retry-After: 18446744073709551615\r\n", Some(u64::MAX)),
            (429, "Retry-After: 0\r\n", Some(0)),
            (429, "", None),
            (429, "Retry-After: +3\r\n", None),
            (429, "Retry-After: 2\r\nRetry-After: 3\r\n", None),
            (429, "Retry-After: 18446744073709551616\r\n", None),
            (429, "Retry-After: Wed, 21 Oct 2015 07:28:00 GMT\r\n", None),
            (503, "Retry-After: 17\r\n", None),
        ] {
            let (model, listener) = local(route);
            let server = serve(&listener, move |mut socket, _| {
                write!(socket, "HTTP/1.1 {status} Unavailable\r\n{headers}X-Private: {MARKER}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{MARKER}", MARKER.len()).unwrap();
            });
            let changes = run_owner(model).await;
            server.join().unwrap();
            no_more(listener);
            let [
                Accepted(_),
                Reserved(1),
                Prepared { .. },
                observed @ ..,
                ReconciliationRequired,
            ] = changes.as_slice()
            else {
                panic!("unexpected events: {changes:?}");
            };
            match (status, observed) {
                (429, [Change::Http429(rate)]) => {
                    assert_eq!(rate.retry_after_seconds, seconds, "{headers:?}");
                    assert_eq!(rate.not_before_unix_sec.is_some(), seconds == Some(17));
                    assert_eq!(
                        rate.delay_elapsed(std::time::UNIX_EPOCH),
                        matches!(seconds, None | Some(0))
                    );
                }
                (503, []) => {}
                _ => panic!("unexpected observations for {status}: {observed:?}"),
            }
        }
    }
}

#[tokio::test]
async fn one_post_streams_a_preview_and_returns_verified_usage() {
    let (model, listener) = local(Route::Native);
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
    assert_eq!(terminal.usage.map(|u| u.totals()), Some((10, 3)));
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
async fn response_binding_must_be_acknowledged_before_preview_or_terminal() {
    for acknowledge in [true, false] {
        let (model, listener) = local(Route::Zro);
        let server = serve(&listener, |socket, _| {
            zro_reply(socket, 1, json!({"content":"answer"}), "stop")
        });
        let mut input = request(1);
        let mut previews = input.previews.subscribe();
        let (tx, rx) = tokio::sync::oneshot::channel();
        input.response_start = Some(tx);
        let submit = tokio::spawn(async move { model.invoke(input, credential).await });
        let binding = timeout(Duration::from_secs(5), rx).await.unwrap().unwrap();
        assert_eq!(binding.digest, *blake3::hash(b"response-1").as_bytes());
        assert_eq!((binding.turn, binding.attempt), (TurnId(1), 1));
        assert!(!submit.is_finished());
        assert!(previews.try_recv().is_err());
        if acknowledge {
            binding.saved.send(()).unwrap();
            assert_eq!(submit.await.unwrap().unwrap().text, "answer");
            assert_eq!(previews.try_recv().unwrap().text, "answer");
        } else {
            drop(binding.saved);
            assert_eq!(submit.await.unwrap(), Err(UNCERTAIN));
            assert!(previews.try_recv().is_err());
        }
        server.join().unwrap();
        no_more(listener);
    }
}

#[tokio::test]
async fn cancelled_and_interrupted_submissions_are_never_retried() {
    for route in [Route::Native, Route::Zro] {
        for revoke in [false, true] {
            let (model, listener) = local(route);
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
}

impl DeepSeek {
    async fn invoke(
        &self,
        mut request: Request,
        credential: impl FnOnce() -> Option<String>,
    ) -> Result<Terminal, &'static str> {
        request.input = self.prepare(request.attempt, request.input)?;
        self.submit_prepared(request, credential)
            .await
            .map_err(|failure| failure.code)
    }
}

async fn loopback_owner(model: DeepSeek) -> crate::session::Session {
    use crate::{
        actions::{Inspector, Repository},
        composition::Profile,
        session::Session,
    };
    use std::sync::{Arc, Mutex};
    struct Loopback(DeepSeek);
    impl Model for Loopback {
        fn budget_after(&self, reservations: u64) -> Option<(u64, u64)> {
            self.0.budget_after(reservations)
        }
        fn rust_outline(&self) -> bool {
            self.0.rust_outline()
        }
        fn guest(&self) -> bool {
            self.0.guest()
        }
        fn allows_correction(&self, next: usize) -> bool {
            self.0.allows_correction(next)
        }
        fn prepare(&self, attempt: u64, projection: Vec<u8>) -> Result<Vec<u8>, &'static str> {
            self.0.prepare(attempt, projection)
        }
        fn run(&self, request: Request) -> Running<'_> {
            Box::pin(self.0.submit_prepared(request, credential))
        }
    }
    let mut workspace = Inspector::simulated();
    workspace.grants.inspector = model.grant.clone();
    Session::start(Profile::new(
        Arc::new(Repository(Mutex::new(workspace))),
        Arc::new(Loopback(model)),
    ))
    .await
    .unwrap()
}

async fn run_owner(model: DeepSeek) -> Vec<Change> {
    use crate::session::{Command, CommandId, Feed, SessionHandle};
    let owner = loopback_owner(model).await;
    let handle = owner.handle();
    let mut feed = handle.subscribe(None);
    handle
        .submit(
            CommandId(1),
            Command::Ask {
                text: "find remote_only".into(),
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
                Change::Failed { .. } | Change::ReconciliationRequired | Change::Answer { .. }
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
    assert!(!serde_json::to_string(&changes).unwrap().contains(MARKER));
    changes
}

#[tokio::test]
async fn stop_and_shutdown_preserve_observed_usage_without_settling_the_request() {
    use crate::session::{CacheCounters, Command, CommandId, Feed, SessionHandle, Status};
    for route in [Route::Native, Route::Zro] {
        for stop in [true, false] {
            for counts in [Some((10, 3, 4)), Some((0, 0, 0)), None] {
                let (model, listener) = local(route);
                let mut frame = json!({"model":model.options.revision,"id":"one",
                    "choices":[{"index":0,"delta":{"content":"partial"},"finish_reason":"stop"}]});
                if let Some((input, output, hits)) = counts {
                    frame["usage"] = json!({"prompt_tokens":input,"completion_tokens":output,
                        "prompt_cache_hit_tokens":hits});
                }
                let server = serve(&listener, move |mut socket, _| {
                    write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {frame}\n\n").unwrap();
                    // Withhold [DONE] and EOF until the owner cancels the request.
                    assert_eq!(socket.read(&mut [0]).unwrap(), 0);
                });
                let owner = loopback_owner(model).await;
                let handle = owner.handle();
                let mut previews = handle.previews();
                let ask = Command::Ask {
                    text: "lookup".into(),
                };
                let turn = handle
                    .submit(CommandId(1), ask)
                    .await
                    .unwrap()
                    .turn
                    .unwrap();
                timeout(Duration::from_secs(5), async {
                    // The preview confirms that the same frame's usage was decoded.
                    assert_eq!(previews.next().await.unwrap().unwrap().text, "partial");
                    let running = handle.snapshot().await.unwrap();
                    assert_eq!(
                        running.recent.last().unwrap().change,
                        Change::ResponseBound {
                            attempt: 1,
                            digest: *blake3::hash(b"one").as_bytes()
                        }
                    );
                    if stop {
                        let receipt = handle
                            .submit(CommandId(2), Command::Stop { turn })
                            .await
                            .unwrap();
                        let mut feed = handle.subscribe(Some(receipt.cursor));
                        feed.next().await.unwrap().unwrap();
                    }
                    owner.shutdown().await.unwrap();
                })
                .await
                .unwrap();
                tokio::task::spawn_blocking(move || server.join().unwrap())
                    .await
                    .unwrap();
                no_more(listener);
                let state = handle.snapshot().await.unwrap();
                assert_eq!(state.status, Status::Uncertain(turn));
                for event in &state.recent {
                    if matches!(event.change, Change::Usage { .. }) {
                        assert_eq!(event.revision, state.revision);
                    }
                }
                let mut expected = vec![Change::ResponseBound {
                    attempt: 1,
                    digest: *blake3::hash(b"one").as_bytes(),
                }];
                if stop {
                    expected.extend([Change::Accepted(CommandId(2)), Change::StopRequested]);
                }
                if let Some((input, output, hits)) = counts {
                    expected.push(Change::Usage {
                        input,
                        output,
                        cache: Some(CacheCounters {
                            hits: Some(hits),
                            ..Default::default()
                        }),
                    });
                }
                expected.push(Change::ReconciliationRequired);
                let changes: Vec<_> = state.recent.into_iter().map(|e| e.change).collect();
                assert!(matches!(
                    &changes[..3],
                    [
                        Change::Accepted(_),
                        Change::Reserved(1),
                        Change::Prepared { .. }
                    ]
                ));
                assert_eq!(&changes[3..], expected, "stop={stop} counts={counts:?}");
            }
        }
    }
}

#[tokio::test]
async fn owner_commits_the_exact_wire_body_and_blocks_an_unfunded_followup() {
    let (mut model, listener) = local(Route::Native);
    model.options.max_cost_microusd = model.options.request_bound_microusd;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let server = serve(&listener, move |mut socket, text| {
        tx.send(text).unwrap();
        let call = json!({"index":0,"type":"function","id":"provider-call","function":{"name":"grep","arguments":r#"{"query":"remote_only"}"#}});
        let chunk = json!({"model":REVISION,"id":MARKER,"choices":[{"index":0,"delta":{"tool_calls":[call]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":150,"completion_tokens":30}});
        let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
        write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    });
    let changes = run_owner(model).await;
    assert!(changes.contains(&Change::ResponseBound {
        attempt: 1,
        digest: *blake3::hash(MARKER.as_bytes()).as_bytes()
    }));
    server.join().unwrap();
    no_more(listener);
    let body = rx.await.unwrap();
    assert!(changes.contains(&Change::Prepared {
        bytes: body.len(),
        digest: blake3::hash(body.as_bytes()).to_hex().to_string()
    }));
    assert!(changes.contains(&Change::Usage {
        input: 150,
        output: 30,
        cache: None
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
}

fn zro_reply(mut socket: TcpStream, attempt: u64, delta: Value, reason: &str) {
    let id = format!("response-{attempt}");
    // Different trailers expose stale or duplicated receipts across retries.
    let (input, output, cached) = (149 + attempt, 29 + attempt, 4 + attempt);
    let chunk = json!({"model":ZRO_MODEL,"id":id,"choices":[{"index":0,"delta":delta,"finish_reason":reason}],"usage":null});
    let usage = json!({"model":ZRO_MODEL,"id":id,"choices":[],"usage":{"prompt_tokens":input,"completion_tokens":output,"total_tokens":input+output,"prompt_tokens_details":{"cached_tokens":cached},"completion_tokens_details":{"reasoning_tokens":0}}});
    let body = format!("data: {chunk}\n\ndata: {usage}\n\ndata: [DONE]\n\n");
    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
}

#[tokio::test]
async fn rejected_responses_keep_usage_and_never_dispatch_a_sibling() {
    let call = |index, args: &str| {
        json!({
            "index":index, "id":format!("id-{index}"), "type":"function",
            "function":{"name":"grep","arguments":args}
        })
    };
    let calls = json!({"tool_calls":[call(0, r#"{"query":"remote_only"}"#), call(1, "{")]});
    for route in [Route::Native, Route::Zro] {
        for (delta, reason, error) in [
            (calls.clone(), "tool_calls", "invalid_call"),
            (json!({}), "stop", "empty_terminal"),
            (json!({"content":"partial"}), "length", "length_stop"),
            (json!({}), "content_filter", "refusal"),
        ] {
            let (model, listener) = local(route);
            let server = serve(&listener, move |mut socket, _| {
                if route == Route::Zro {
                    return zro_reply(socket, 1, delta, reason);
                }
                let chunk = json!({"model":REVISION,"id":"one","choices":[{"index":0,"delta":delta,"finish_reason":reason}],
                    "usage":{"prompt_tokens":150,"completion_tokens":30}});
                let body = format!("data: {chunk}\n\ndata: [DONE]\n\n");
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            });
            let changes = run_owner(model).await;
            server.join().unwrap();
            no_more(listener);
            assert!(
                matches!(changes.as_slice(), [
                Change::Accepted(_), Change::Reserved(1), Change::Prepared { .. },
                Change::ResponseBound {attempt:1,..},
                Change::Usage { input: 150, output: 30, cache }, Change::Failed { code }
            ] if code == error && cache.as_ref().and_then(|c| c.split(150)) == (route == Route::Zro).then_some((5,145))),
                "{changes:?}"
            );
        }
    }
}

#[tokio::test]
async fn reported_cost_cannot_settle_a_truncated_zro_stream() {
    for complete in [false, true] {
        let (model, listener) = local(Route::Zro);
        let server = serve(&listener, move |mut socket, _| {
            let answer = json!({"id":"one","model":ZRO_MODEL,"choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}]});
            let usage = json!({"id":"one","model":ZRO_MODEL,"choices":[],"usage":{"prompt_tokens":40,"completion_tokens":3,"cost":0.1,"prompt_cache_hit_tokens":8,"prompt_cache_miss_tokens":35}});
            let done = if complete { "data: [DONE]\n\n" } else { "" };
            let body = format!("data: {answer}\n\ndata: {usage}\n\n{done}");
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        });
        let changes = run_owner(model).await;
        server.join().unwrap();
        no_more(listener);
        let decision = if complete {
            Change::Failed {
                code: "cost_limit".into(),
            }
        } else {
            Change::ReconciliationRequired
        };
        assert_eq!(
            &changes[3..],
            [
                Change::ResponseBound {
                    attempt: 1,
                    digest: *blake3::hash(b"one").as_bytes()
                },
                Change::Usage {
                    input: 40,
                    output: 3,
                    cache: Some(crate::session::CacheCounters {
                        hits: Some(8),
                        misses: Some(35),
                        cached_tokens: None
                    })
                },
                decision
            ]
        );
    }
}

fn zro_find(guest: bool, id: &str) -> Value {
    let (name, args) = if guest {
        (
            "fabric_exec",
            json!({"source":r#"{ Ok(kaji.find("**/*.rs").await?) }"#}),
        )
    } else {
        ("find", json!({"glob":"**/*.rs"}))
    };
    json!({"index":0,"type":"function","id":id,"function":{"name":name,"arguments":args.to_string()}})
}

fn assert_zro_receipts(changes: &[Change], bodies: [String; 3]) {
    use Change::{Prepared, Reserved, ResponseBound, Usage};
    let receipts = changes.iter().filter(|c| {
        matches!(
            c,
            Reserved(_) | Prepared { .. } | ResponseBound { .. } | Usage { .. }
        )
    });
    let expected = (1..).zip(bodies).flat_map(|(attempt, body)| {
        [
            Reserved(attempt),
            Prepared {
                bytes: body.len(),
                digest: blake3::hash(body.as_bytes()).to_hex().to_string(),
            },
            ResponseBound {
                attempt,
                digest: *blake3::hash(format!("response-{attempt}").as_bytes()).as_bytes(),
            },
            Usage {
                input: 149 + attempt,
                output: 29 + attempt,
                cache: Some(crate::session::CacheCounters {
                    hits: None,
                    misses: None,
                    cached_tokens: Some(4 + attempt),
                }),
            },
        ]
    });
    assert_eq!(
        receipts.cloned().collect::<Vec<_>>(),
        expected.collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn zro_followups_correct_denied_batches_but_stop_on_malformed_arguments() {
    use Change::*;

    for guest in [false, true]
        .into_iter()
        .filter(|g| !g || cfg!(feature = "guest"))
    {
        let (mut model, listener) = local(Route::Zro);
        model.options.guest = guest;
        // Leave a fourth request funded so the limit cannot mask an extra send.
        model.options.max_cost_microusd = 4 * model.options.request_bound_microusd;
        let next = listener.try_clone().unwrap();
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let server = serve(&listener, move |socket, first| {
            zro_reply(
                socket,
                1,
                json!({"tool_calls":[zro_find(guest, "listed")]}),
                "tool_calls",
            );
            let (socket, second) = read_post(&next);
            let wire: Value = serde_json::from_str(&second).unwrap();
            let (name, args) = if guest {
                let bad = r#"{ let f = kaji.file("tests/cli.rs").await?; Ok(vec![kaji.read_at(f, 1, 2).await?]) }"#;
                ("fabric_exec", json!({"source":bad}))
            } else {
                ("read", json!({"handle":"unissued","count":1}))
            };
            let pair = |valid, invalid, arguments: &str| {
                json!({"tool_calls":[
                    zro_find(guest, valid),
                    {"index":1,"id":invalid,"type":"function","function":{"name":name,"arguments":arguments}}
                ]})
            };
            let mut denied = pair("sibling", "denied", &args.to_string());
            zro_reply(socket, 2, denied.clone(), "tool_calls");
            let (socket, third) = read_post(&next);
            let retry: Value = serde_json::from_str(&third).unwrap();
            assert_eq!(retry["tools"], wire["tools"]);
            assert_eq!(
                retry["tools"].as_array().unwrap().len(),
                if guest { 1 } else { 3 }
            );
            let messages = retry["messages"].as_array().unwrap();
            // Only the newest result batch carries optional Rust outlines.
            assert_eq!(messages[2], wire["messages"][2]);
            for body in [&wire, &retry] {
                let result = &body["messages"][3];
                assert_eq!(result["role"], "tool");
                assert_eq!(result["tool_call_id"], "listed");
                assert!(result["content"].as_str().unwrap().contains("tests/cli.rs"));
            }
            assert_eq!(messages.len(), 7);
            denied["role"] = json!("assistant");
            for (i, call) in denied["tool_calls"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .enumerate()
            {
                call.as_object_mut().unwrap().remove("index");
                assert_eq!(messages[5 + i]["role"], "tool");
                assert_eq!(messages[5 + i]["tool_call_id"], call["id"]);
                assert!(
                    messages[5 + i]["content"]
                        .as_str()
                        .unwrap()
                        .contains("No calls ran.")
                );
            }
            assert_eq!(messages[4], denied);
            tx.send([first, second, third]).unwrap();
            zro_reply(socket, 3, pair("unused", "malformed", "{"), "tool_calls");
        });
        let changes = run_owner(model).await;
        assert!(
            matches!(changes.last(), Some(Failed { code }) if code == "invalid_call"),
            "{changes:?}"
        );
        assert_zro_receipts(&changes, rx.try_recv().expect("three requests"));
        server.join().unwrap();
        no_more(listener);

        let mut effects = changes.iter().filter(|c| {
            !matches!(
                c,
                Accepted(_)
                    | Reserved(_)
                    | Prepared { .. }
                    | ResponseBound { .. }
                    | Usage { .. }
                    | GuestWaiting { .. }
                    | GuestSettled { .. }
            )
        });
        assert_eq!(effects.next(), Some(&CallsAccepted { count: 1 }));
        assert!(matches!(effects.next(), Some(ToolSettled { .. })));
        if guest {
            assert_eq!(effects.next(), Some(&GuestComplete));
            assert!(matches!(effects.next(), Some(GuestRejected(_))));
        }
        assert_eq!(
            effects.next(),
            Some(&BatchRejected {
                count: 2,
                remaining: 1
            })
        );
        assert!(matches!(effects.next(), Some(Failed { .. })));
        assert!(effects.next().is_none());
    }
}

#[tokio::test]
async fn zro_owner_continues_a_tool_call_with_the_matching_result() {
    for guest in [false, true]
        .into_iter()
        .filter(|g| !g || cfg!(feature = "guest"))
    {
        let (mut model, listener) = local(Route::Zro);
        model.options.guest = guest;
        model.options.max_cost_microusd = 120;
        let second = listener.try_clone().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let server = serve(&listener, move |socket, first| {
            let call = zro_find(guest, "provider-call");
            zro_reply(
                socket,
                1,
                json!({"role":"assistant","content":null,"tool_calls":[call]}),
                "tool_calls",
            );
            let (socket, followup) = read_post(&second);
            let wire: Value = serde_json::from_str(&followup).unwrap();
            assert_eq!(
                wire["tools"].as_array().unwrap().len(),
                if guest { 1 } else { 3 }
            );
            let messages = wire["messages"].as_array().unwrap();
            assert_eq!(
                messages[2],
                json!({"role":"assistant","tool_calls":[{"type":"function","id":"provider-call","function":call["function"]}]})
            );
            assert_eq!(messages[3]["role"], "tool");
            assert_eq!(messages[3]["tool_call_id"], "provider-call");
            assert!(
                messages[3]["content"]
                    .as_str()
                    .unwrap()
                    .contains("tests/cli.rs")
            );
            let listing: Value =
                serde_json::from_str(messages[3]["content"].as_str().unwrap()).unwrap();
            let file = if guest {
                &listing["Ok"][0]
            } else {
                &listing["items"][0]
            };
            if !guest {
                assert_eq!(file["line"], 1);
                assert!(file.get("start").is_none() && file.get("end").is_none());
                assert!(file["revision"].is_string());
            }
            let block = &file["rust_outline"][0];
            assert_eq!(block["block"], "remote_only");
            assert_eq!(block["count"], 1);
            let (name, args) = if guest {
                let schema = &wire["tools"][0]["function"]["parameters"]["properties"];
                assert_eq!(schema["source"]["type"], "string");
                assert!(schema["source"].get("enum").is_none());
                assert!(schema.get("join").is_none());
                let source = r#"{ let m = kaji.file("tests/cli.rs").await?; Ok(kaji.read_at(m,1,1).await?) }"#;
                ("fabric_exec", json!({"source":source}))
            } else {
                (
                    "read",
                    json!({"handle":file["handle"],"line":block["line"],"count":1}),
                )
            };
            let function = json!({"name":name,"arguments":args.to_string()});
            let read = json!({"index":0,"type":"function","id":"page-call","function":function});
            zro_reply(socket, 2, json!({"tool_calls":[read]}), "tool_calls");
            let (socket, final_body) = read_post(&second);
            let last: Value = serde_json::from_str(&final_body).unwrap();
            // Reading a page does not force an answer. The model may still need more evidence.
            assert_eq!(last["tools"], wire["tools"]);
            assert_eq!(last["messages"][4]["tool_calls"][0]["function"], function);
            assert_eq!(last["messages"][5]["tool_call_id"], "page-call");
            assert!(
                last["messages"][5]["content"]
                    .as_str()
                    .unwrap()
                    .contains("fn remote_only() {}")
            );
            tx.send([first, followup, final_body]).unwrap();
            zro_reply(
                socket,
                3,
                json!({"content":"Found in tests/cli.rs"}),
                "stop",
            );
        });
        let changes = run_owner(model).await;
        assert!(
            matches!(changes.last(), Some(Change::Answer{text, ..}) if text=="Found in tests/cli.rs"),
            "{changes:?}"
        );
        server.join().unwrap();
        no_more(listener);
        assert_eq!(changes.contains(&Change::GuestComplete), guest);
        assert_zro_receipts(&changes, rx.await.unwrap());
    }
}

#[test]
fn zro_connect_proxy_is_explicit_and_credential_free() {
    for accepted in [
        "http://proxy:8080",
        "http://127.0.0.1:3128",
        "http://[::1]:8080",
    ] {
        assert!(zro::proxy(accepted).is_ok());
    }
    for rejected in [
        "https://proxy:8080",
        "http://proxy:9000",
        "http://untrusted.example",
        "http://user:secret@localhost",
        "http://localhost/path",
        "http://localhost?q",
        "http://localhost#fragment",
    ] {
        assert!(zro::proxy(rejected).is_err());
    }
}

#[cfg(feature = "guest")]
#[test]
fn zro_preserves_the_same_program_contract_across_questions() {
    let (mut model, _listener) = local(Route::Zro);
    model.options.guest = true;
    for question in [
        "Which test checks invalid input?",
        "Explain the shipping zones in policy.toml",
    ] {
        let input = crate::context::guest_request(question, &[], 6912).unwrap();
        let projected: Value = serde_json::from_slice(&input).unwrap();
        let wire: Value = serde_json::from_slice(&model.prepare(1, input).unwrap()).unwrap();
        assert_eq!(wire["tools"], projected["tools"]);
        assert_eq!(wire["messages"], projected["messages"]);
        let preset = json!({"source":"a","join":"b"}).to_string();
        assert!(!actions::valid("fabric_exec", &preset));
        assert!(crate::guest::validate(r#"{"source":"remote_only"}"#).is_err());
    }
}

#[cfg(all(feature = "fix", target_os = "linux"))]
#[tokio::test]
async fn edit_wire_is_tool_free_budgeted_and_submitted_exactly_once() {
    let messages = vec![json!({"role":"user","content":"Fix just the approved file"})];
    let (mut native, _) = local(Route::Native);
    let wire: Value = serde_json::from_slice(&native.edit_body(messages.clone()).unwrap()).unwrap();
    assert!(wire.get("tools").is_none());
    assert_eq!(wire["thinking"]["type"], "disabled");
    assert!(native.edit_body(vec![json!("x".repeat(6912))]).is_err());
    native.options.guest = true;
    assert!(native.edit_body(messages.clone()).is_err());

    let (model, listener) = local(Route::Zro);
    let body = model.edit_body(messages).unwrap();
    let expected = body.clone();
    let server = serve(&listener, move |socket, sent| {
        assert_eq!(sent.as_bytes(), expected);
        assert!(
            serde_json::from_str::<Value>(&sent)
                .unwrap()
                .get("tools")
                .is_none()
        );
        zro_reply(
            socket,
            1,
            json!({"content":r#"{"before":"wrong","after":"right"}"#}),
            "stop",
        );
    });
    let mut req = request(1);
    req.input = body.clone();
    let result = model.submit_prepared(req, credential).await.unwrap();
    assert!(result.calls.is_empty());
    assert_eq!(result.usage.map(|u| u.totals()), Some((150, 30)));
    assert_eq!(result.text, r#"{"before":"wrong","after":"right"}"#);
    let mut repeat = request(1);
    repeat.input = body;
    assert_eq!(
        model
            .submit_prepared(repeat, credential)
            .await
            .unwrap_err()
            .code,
        "already_submitted"
    );
    server.join().unwrap();
    no_more(listener);
}

#[test]
fn exhausted_batch_allowance_omits_tools_only_on_continuation() {
    for route in [Route::Native, Route::Zro] {
        let (model, _) = local(route);
        let mut projection: Value = serde_json::from_slice(&request(1).input).unwrap();
        projection["tools"] = json!([]);
        assert!(
            model
                .prepare(1, serde_json::to_vec(&projection).unwrap())
                .is_err()
        );
        projection["messages"].as_array_mut().unwrap().extend([
            json!({"role":"assistant","tool_calls":[{"id":"a","type":"function","function":{"name":"find","arguments":"{\"glob\":\"**/*\"}"}}]}),
            json!({"role":"tool","tool_call_id":"a","content":"{}"})
        ]);
        let bytes = model
            .prepare(2, serde_json::to_vec(&projection).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(body.get("tools").is_none());
        assert_eq!(body["messages"], projection["messages"]);
    }
}

#[test]
fn answer_after_seven_tool_free_steers_uses_the_last_request() {
    let turn = crate::journal::Turn {
        attempts: 7,
        ..Default::default()
    };
    let bytes = crate::context::for_turn(
        (crate::session::SessionId(1), TurnId(1)),
        &turn,
        "steered",
        false,
        6912,
        None,
        &Default::default(),
    )
    .unwrap()
    .input;
    for route in [Route::Native, Route::Zro] {
        let (mut model, _) = local(route);
        model.options.max_cost_microusd = 320;
        assert_eq!(
            model.prepare(1, bytes.clone()).unwrap_err(),
            "invalid_projection"
        );
        let wire: Value =
            serde_json::from_slice(&model.prepare(8, bytes.clone()).unwrap()).unwrap();
        assert!(wire.get("tools").is_none());
        assert_eq!(
            wire["messages"][1],
            json!({"role":"user","content":"steered"})
        );
        assert_eq!(model.prepare(9, bytes.clone()).unwrap_err(), "cost_limit");
        let mut invalid: Value = serde_json::from_slice(&bytes).unwrap();
        invalid["messages"][1]["role"] = json!("assistant");
        assert_eq!(
            model
                .prepare(8, serde_json::to_vec(&invalid).unwrap())
                .unwrap_err(),
            "invalid_projection"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn direct_continuation_is_an_executable_line_read_and_keeps_the_exact_source() {
    let repo = tempfile::tempdir().unwrap();
    let source = "header\nπ\r\n\nfn next() {}\nend";
    std::fs::write(repo.path().join("data.rs"), source).unwrap();
    let mut files = actions::Inspector::open(repo.path(), vec!["data.rs".into()])
        .unwrap()
        .for_model();
    let hit = files.execute("find", r#"{"glob":"data.rs"}"#).unwrap();
    let read = json!({"handle":hit.items[0].handle, "line":2, "count":2});
    let page = files.execute("read", &read.to_string()).unwrap();
    let cursor = page.next.as_deref().unwrap();
    let original = page.text.as_deref().unwrap();
    let projected = crate::context::project(
        "check rows",
        &[crate::context::Exchange {
            calls: vec![("page".into(), "read".into(), read.to_string(), None)],
            results: vec![("page".into(), serde_json::to_string(&page).unwrap())],
        }],
        6912,
        |_| true,
    )
    .unwrap();
    for route in [Route::Zro, Route::Native] {
        let (model, _) = local(route);
        let wire: Value =
            serde_json::from_slice(&model.prepare(2, projected.clone()).unwrap()).unwrap();
        let raw = wire["messages"][3]["content"].as_str().unwrap();
        let shown: Value = serde_json::from_str(raw).unwrap();
        assert!(!raw.contains(cursor));
        assert_eq!(shown["text"], original);
        assert_eq!(shown["next_read"]["line"], 4);
        let tail = files
            .execute("read", &shown["next_read"].to_string())
            .unwrap();
        assert!(tail.complete);
        assert_eq!(tail.items[0].start, page.items[0].end);
        assert_eq!(
            format!("{original}{}", tail.text.unwrap()),
            &source["header\n".len()..]
        );
    }
    assert!(
        files
            .execute(
                "read",
                &json!({"handle":cursor,"line":1,"count":64}).to_string()
            )
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn zro_inspector_followup_contains_the_pinned_result_and_original_call_id() {
    let (package, ..) = crate::inspector::tests::fixture().await;
    for guest in [false, true]
        .into_iter()
        .filter(|g| !g || cfg!(feature = "guest"))
    {
        let (mut model, listener) = local(Route::Zro);
        model.options.guest = guest;
        let grant = package.grant().unwrap();
        let trace = grant.trace().unwrap().to_owned();
        model.grant = Some(grant.clone());
        let next = listener.try_clone().unwrap();
        let server = serve(&listener, move |socket, first| {
            let request: Value = serde_json::from_str(&first).unwrap();
            let (name, args) = if guest {
                let source = format!(r#"{{ Ok(kaji.duplicates("{trace}").await?) }}"#);
                assert!(
                    request["tools"][0]["function"]["description"]
                        .as_str()
                        .unwrap()
                        .contains(&trace)
                );
                ("fabric_exec", json!({"source":source}))
            } else {
                assert_eq!(&request["tools"][3], grant.tool());
                ("duplicates", json!({"trace":trace}))
            };
            let call = json!({"index":0,"type":"function","id":"check","function":{"name":name,"arguments":args.to_string()}});
            zro_reply(socket, 1, json!({"tool_calls":[call]}), "tool_calls");
            let (socket, second) = read_post(&next);
            let wire: Value = serde_json::from_str(&second).unwrap();
            assert_eq!(wire["tools"], request["tools"]);
            let reply = &wire["messages"][3];
            assert_eq!(reply["tool_call_id"], "check");
            let report: Value = serde_json::from_str(reply["content"].as_str().unwrap()).unwrap();
            let expected = json!({"trace":trace,"repeated":[1],"total":1,"truncated":false});
            assert_eq!(
                report,
                if guest {
                    json!({"Ok":expected})
                } else {
                    expected
                }
            );
            zro_reply(socket, 2, json!({"content":"one repeat"}), "stop");
        });
        let changes = run_owner(model).await;
        assert!(
            matches!(changes.last(), Some(Change::Answer {text,cites}) if text == "one repeat" && cites.is_empty()),
            "{changes:?}"
        );
        server.join().unwrap();
        no_more(listener);
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn inspector_revocation_after_preparation_prevents_submission() {
    let (package, ..) = crate::inspector::tests::fixture().await;
    let grant = package.grant().unwrap();
    let (mut model, listener) = local(Route::Zro);
    model.grant = Some(grant.clone());
    let mut call = request(1);
    let mut input: Value = serde_json::from_slice(&call.input).unwrap();
    input["tools"]
        .as_array_mut()
        .unwrap()
        .push(grant.tool().clone());
    call.input = model
        .prepare(1, serde_json::to_vec(&input).unwrap())
        .unwrap();
    grant.revoke();
    let failure = model
        .submit_prepared(call, || panic!("revoked before credential lookup"))
        .await
        .unwrap_err();
    assert_eq!(failure.code, "binding_revoked");
    no_more(listener);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn inspector_tool_name_alone_cannot_authorize_a_changed_schema() {
    let (package, ..) = crate::inspector::tests::fixture().await;
    let (mut model, listener) = local(Route::Zro);
    model.grant = Some(package.grant().unwrap());
    let mut input: Value = serde_json::from_slice(&request(1).input).unwrap();
    input["tools"] = json!(crate::context::session_catalog(false, model.grant.as_ref()).unwrap());
    input["tools"][3]["function"]["parameters"]["additionalProperties"] = json!(true);
    assert_eq!(
        model.prepare(1, serde_json::to_vec(&input).unwrap()),
        Err("invalid_projection")
    );
    no_more(listener);
}
