//! Public integration coverage for the installed Inspector.
#![cfg(all(feature = "local", target_os = "linux"))]

use kaji_runtime::session::*;
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};

const PRIVATE: &str = "PRIVATE_SOURCE_ANSWER";

fn response(calls: Vec<(String, String, String)>) -> Response {
    Response {
        text: if calls.is_empty() {
            "Done".into()
        } else {
            String::new()
        },
        calls,
        usage: None,
        interrupted: false,
    }
}

fn call(id: &str, trace: &str, guest: bool) -> (String, String, String) {
    if guest {
        (
            id.into(),
            "fabric_exec".into(),
            json!({"source":format!(r#"{{ Ok(kaji.duplicates("{trace}").await?) }}"#)}).to_string(),
        )
    } else {
        (
            id.into(),
            "duplicates".into(),
            json!({"trace":trace}).to_string(),
        )
    }
}

fn ask(text: &str) -> Command {
    Command::Ask { text: text.into() }
}

fn routes() -> &'static [bool] {
    if cfg!(feature = "guest") {
        &[false, true]
    } else {
        &[false]
    }
}

fn options(
    dir: &Path,
    name: &str,
    target: Target,
    script: &[Response],
    pause: bool,
) -> OpenOptions {
    OpenOptions {
        root: dir.join("repo"),
        allowed: vec!["sibling.txt".into()],
        allow_directories: false,
        state_dir: dir.join(name),
        target,
        profile: ModelProfile::Recorded(script.to_vec()),
        pause_after_tool: pause,
    }
}

async fn next(feed: &mut impl Feed<Committed>) -> Committed {
    tokio::time::timeout(Duration::from_secs(15), feed.next())
        .await
        .expect("session made no progress")
        .unwrap()
        .unwrap()
}

async fn until(feed: &mut impl Feed<Committed>, wanted: impl Fn(&Change) -> bool) -> Committed {
    loop {
        let event = next(feed).await;
        if wanted(&event.change) {
            return event;
        }
        assert!(
            !matches!(
                event.change,
                Change::Failed { .. } | Change::Answer { .. } | Change::ReconciliationRequired
            ),
            "{event:?}"
        );
    }
}

struct Fixture {
    temp: tempfile::TempDir,
    package: InspectorPackage,
    source: SessionId,
    cursors: Vec<Cursor>,
}

impl Fixture {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        fs::create_dir(dir.join("repo")).unwrap();
        fs::write(dir.join("repo/sibling.txt"), "sibling evidence\n").unwrap();
        let state = dir.join("source-state");
        let owner = Session::scripted_at(state.clone(), PRIVATE.into())
            .await
            .unwrap();
        let source = owner.id();
        let client = owner.handle();
        let mut first = client.subscribe(None);
        client
            .submit(CommandId(1), ask("source question"))
            .await
            .unwrap();
        let accepted = next(&mut first).await.cursor;
        let answer = until(&mut first, |c| matches!(c, Change::Answer { .. }))
            .await
            .cursor;
        owner.shutdown().await.unwrap();
        let cursors = vec![accepted.clone(), accepted, answer.clone(), answer];
        let mut package = InspectorPackage::default();
        package
            .install(state.clone(), source, cursors.clone(), |_| Ok(()))
            .await
            .unwrap();
        Self {
            temp,
            package,
            source,
            cursors,
        }
    }

    async fn completed(&self, guest: bool) -> (OpenOptions, InspectorGrant, Vec<Committed>) {
        let grant = self.package.grant().unwrap();
        let name = format!("complete-{guest}");
        let script = [
            response(vec![call("inspect-1", grant.trace().unwrap(), guest)]),
            response(vec![]),
        ];
        let config = |target| options(self.temp.path(), &name, target, &script, false);
        let owner = Session::open(config(Target::New).with_inspector(&grant))
            .await
            .unwrap();
        let client = owner.handle();
        let mut feed = client.subscribe(None);
        client
            .submit(CommandId(1), ask("Inspect deliveries"))
            .await
            .unwrap();
        until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
        let events = client.snapshot().await.unwrap().recent;
        let existing = config(Target::Existing(owner.id()));
        owner.shutdown().await.unwrap();
        (existing, grant, events)
    }
}

fn rejected_batch(trace: &str, guest: bool) -> Response {
    let invalid = if guest {
        (
            "bad".into(),
            "fabric_exec".into(),
            json!({"source":"let x ="}).to_string(),
        )
    } else {
        (
            "bad".into(),
            "read".into(),
            json!({"handle":"unissued","count":1}).to_string(),
        )
    };
    response(vec![call("skipped", trace, guest), invalid])
}

#[tokio::test]
async fn returned_report_supports_an_answer_after_correction() {
    let f = Fixture::new().await;
    let grant = f.package.grant().unwrap();
    for &guest in routes() {
        let trace = grant.trace().unwrap();
        let script = [
            rejected_batch(trace, guest),
            response(vec![call("fixed", trace, guest)]),
            response(vec![]),
        ];
        let name = format!("repair-{guest}");
        let config = options(f.temp.path(), &name, Target::New, &script, false);
        let owner = Session::open(config.with_inspector(&grant)).await.unwrap();
        let client = owner.handle();
        let mut feed = client.subscribe(None);
        client
            .submit(CommandId(1), ask("Inspect deliveries"))
            .await
            .unwrap();
        until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
        let id = owner.id();
        owner.shutdown().await.unwrap();
        let events = Session::history(f.temp.path().join(name), id, None)
            .await
            .unwrap()
            .events;
        assert!(events.iter().any(|e| matches!(
            e.change,
            Change::BatchRejected {
                count: 2,
                remaining: 1
            }
        )));
        assert!(
            events
                .iter()
                .any(|e| matches!(&e.change, Change::Answer {cites,..} if cites.is_empty())),
            "{events:?}"
        );
    }
}

#[tokio::test]
async fn skipped_or_discarded_report_cannot_support_a_repaired_answer() {
    let f = Fixture::new().await;
    let grant = f.package.grant().unwrap();
    let trace = grant.trace().unwrap();
    for &guest in routes() {
        let correction = if guest {
            let source =
                format!(r#"{{ let _report = kaji.duplicates("{trace}").await?; Ok(true) }}"#);
            (
                "discard".into(),
                "fabric_exec".into(),
                json!({"source":source}).to_string(),
            )
        } else {
            (
                "search".into(),
                "grep".into(),
                json!({"query":"sibling"}).to_string(),
            )
        };
        let script = [
            rejected_batch(trace, guest),
            response(vec![correction]),
            response(vec![]),
        ];
        let name = format!("repair-{guest}");
        let config = options(f.temp.path(), &name, Target::New, &script, false);
        let owner = Session::open(config.with_inspector(&grant)).await.unwrap();
        let client = owner.handle();
        let mut feed = client.subscribe(None);
        client
            .submit(CommandId(1), ask("Inspect deliveries"))
            .await
            .unwrap();
        until(&mut feed, |c| matches!(c, Change::Failed { .. })).await;
        let id = owner.id();
        owner.shutdown().await.unwrap();
        let events = Session::history(f.temp.path().join(name), id, None)
            .await
            .unwrap()
            .events;
        assert!(events.iter().any(|e| matches!(
            e.change,
            Change::BatchRejected {
                count: 2,
                remaining: 1
            }
        )));
        assert!(
            events
                .iter()
                .any(|e| matches!(e.change, Change::GuestComplete | Change::ToolSettled { .. })),
            "{events:?}"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(&e.change, Change::Failed{code} if code=="invalid_call"))
        );
    }
}

#[tokio::test]
async fn recovered_report_matches_the_prepared_request_without_file_citations() {
    let f = Fixture::new().await;
    for &guest in routes() {
        let grant = f.package.grant().unwrap();
        let trace = grant.trace().unwrap();
        let dir = f.temp.path();
        let name = format!("session-{guest}");
        let script = [
            response(vec![call("inspect-1", trace, guest)]),
            response(vec![]),
        ];
        let new = options(dir, &name, Target::New, &script, true);
        let owner = Session::open(new.with_inspector(&grant)).await.unwrap();
        let id = owner.id();
        let client = owner.handle();
        let mut feed = client.subscribe(None);
        let turn = client
            .submit(CommandId(1), ask("Inspect deliveries"))
            .await
            .unwrap()
            .turn
            .unwrap();
        until(&mut feed, |c| {
            if guest {
                matches!(c, Change::GuestSettled { ordinal: 0 })
            } else {
                matches!(c, Change::ToolSettled { .. })
            }
        })
        .await;
        client
            .submit(CommandId(2), Command::Stop { turn })
            .await
            .unwrap();
        until(&mut feed, |c| *c == Change::Stopped).await;
        let held = client.snapshot().await.unwrap();
        assert_eq!(held.status, Status::Held(turn));
        owner.shutdown().await.unwrap();
        let existing = || options(dir, &name, Target::Existing(id), &script, false);
        assert!(matches!(
            Session::open(existing()).await,
            Err(Error::Denied)
        ));
        let owner = Session::open(existing().with_inspector(&grant))
            .await
            .unwrap();
        let client = owner.handle();
        let mut feed = client.subscribe(None);
        let resume = Command::Resume {
            turn,
            expected: held.revision,
        };
        client.submit(CommandId(3), resume).await.unwrap();
        let answer = until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
        assert!(matches!(answer.change,Change::Answer{cites,..} if cites.is_empty()));
        owner.shutdown().await.unwrap();
        let events = Session::history(dir.join(&name), id, None)
            .await
            .unwrap()
            .events;
        let settlements = events.iter().filter(|e| {
            matches!(
                e.change,
                Change::ToolSettled { .. } | Change::GuestSettled { .. }
            )
        });
        assert_eq!(settlements.count(), 1);
        assert!(
            !events
                .iter()
                .any(|e| matches!(e.change, Change::Source { .. }))
        );
        let verified = Session::verify(dir.join(&name), id).await.unwrap();
        assert_eq!(verified.commands, 3);
        assert_eq!(verified.cursor, answer.cursor);
        let view = Session::context(existing().with_inspector(&grant), 32768, None)
            .await
            .unwrap();
        let digest = blake3::hash(&view.input).to_hex().to_string();
        assert!(events.iter().any(
            |e| matches!(&e.change, Change::Prepared { digest: sent, .. } if sent == &digest)
        ));
    }
}

#[tokio::test]
async fn report_uses_the_advertised_schema_and_call_id() {
    let f = Fixture::new().await;
    for &guest in routes() {
        let (config, grant, _) = f.completed(guest).await;
        let trace = grant.trace().unwrap();
        let ModelProfile::Recorded(script) = &config.profile else {
            unreachable!();
        };
        let name = format!("complete-{guest}");
        let open = || options(f.temp.path(), &name, config.target, script, false);
        let view = Session::context(open().with_inspector(&grant), 32768, None)
            .await
            .unwrap();
        let request: Value = serde_json::from_slice(&view.input).unwrap();
        let messages = request["messages"].as_array().unwrap();
        assert_eq!(messages[2]["tool_calls"][0]["id"], "inspect-1");
        assert_eq!(messages[3]["tool_call_id"], "inspect-1");
        let result: Value = serde_json::from_str(messages[3]["content"].as_str().unwrap()).unwrap();
        let expected = json!({"trace":trace,"repeated":[1,3],"total":2,"truncated":false});
        if guest {
            assert_eq!(result, json!({"Ok":expected}));
            let help = request["tools"][0]["function"]["description"]
                .as_str()
                .unwrap();
            assert!(help.contains(&format!("kaji.duplicates({trace:?}).await?")));
        } else {
            assert_eq!(result, expected);
            assert_eq!(
                request["tools"][3]["function"]["parameters"],
                json!({
                    "type":"object","additionalProperties":false,"required":["trace"],
                    "properties":{"trace":{"type":"string","enum":[trace]}}
                })
            );
        }
        for format in [RequestFormat::Responses, RequestFormat::Messages] {
            let bytes =
                Session::preview_request(open().with_inspector(&grant), None, format, 32768)
                    .await
                    .unwrap();
            let preview: Value = serde_json::from_slice(&bytes).unwrap();
            let (call, reply, call_id, reply_id, content, schema) = match format {
                RequestFormat::Responses => {
                    let items = &preview["input"];
                    assert_eq!(items[1]["type"], "function_call");
                    assert_eq!(items[2]["type"], "function_call_output");
                    (
                        &items[1],
                        &items[2],
                        "call_id",
                        "call_id",
                        "output",
                        "parameters",
                    )
                }
                RequestFormat::Messages => {
                    let messages = &preview["messages"];
                    let call = &messages[1]["content"][0];
                    let reply = &messages[2]["content"][0];
                    assert_eq!(call["type"], "tool_use");
                    assert_eq!(reply["type"], "tool_result");
                    (call, reply, "id", "tool_use_id", "content", "input_schema")
                }
            };
            let tool = &preview["tools"][if guest { 0 } else { 3 }];
            let tool_name = if guest { "fabric_exec" } else { "duplicates" };
            assert_eq!(tool["name"], tool_name);
            if guest {
                assert!(tool["description"].as_str().unwrap().contains(trace));
            } else {
                assert_eq!(tool[schema], request["tools"][3]["function"]["parameters"]);
            }
            assert_eq!(call["name"], tool_name);
            let id = call[call_id].as_str().unwrap();
            assert!(!id.is_empty());
            assert_eq!(reply[reply_id], id);
            let rendered: Value = serde_json::from_str(reply[content].as_str().unwrap()).unwrap();
            assert_eq!(rendered, result);
            assert!(matches!(
                Session::preview_request(open(), None, format, 32768).await,
                Err(Error::Denied)
            ));
        }
        grant.revoke();
        for format in [RequestFormat::Responses, RequestFormat::Messages] {
            assert!(matches!(
                Session::preview_request(open().with_inspector(&grant), None, format, 32768).await,
                Err(Error::Denied)
            ));
        }
    }
}

#[tokio::test]
async fn neither_the_feed_nor_the_model_receives_source_identifiers() {
    let f = Fixture::new().await;
    for &guest in routes() {
        let (options, grant, events) = f.completed(guest).await;
        let public = serde_json::to_string(&events).unwrap();
        assert!(!public.contains(grant.trace().unwrap()));
        let view = Session::context(options.with_inspector(&grant), 32768, None)
            .await
            .unwrap();
        for text in [public.as_str(), std::str::from_utf8(&view.input).unwrap()] {
            assert!(!text.contains(PRIVATE));
            assert!(!text.contains(&f.source.to_string()));
            assert!(!text.contains(f.temp.path().join("source-state").to_str().unwrap()));
            for cursor in &f.cursors {
                assert!(!text.contains(cursor.as_str()));
            }
        }
    }
}

#[cfg(all(feature = "guest", feature = "deepseek"))]
#[tokio::test]
async fn metadata_disclosure_does_not_replace_or_extend_inspector_authority() {
    use kaji_runtime::program::import::{Catalog, ToolSummary};
    let f = Fixture::new().await;
    let grant = f.package.grant().unwrap();
    let trace = grant.trace().unwrap().to_owned();
    let tool = ToolSummary {
        alias: "docs.check".into(),
        digest: "d".repeat(64),
        input: None,
        output: Some("status".into()),
    };
    let catalog = Catalog::new(&"a".repeat(64), "docs", &json!({}), vec![tool]).unwrap();
    let source = r#"{ Ok(kaji.tool_output("docs.check")) }"#;
    let script = [
        response(vec![(
            "discover".into(),
            "fabric_exec".into(),
            json!({"source":source}).to_string(),
        )]),
        response(vec![call("report", &trace, true)]),
        response(vec![]),
    ];
    let open = |target| {
        options(f.temp.path(), "mixed", target, &script, false)
            .with_inspector(&grant)
            .with_catalog(&catalog, catalog.digest())
            .unwrap()
    };
    let owner = Session::open(open(Target::New)).await.unwrap();
    let client = owner.handle();
    let mut feed = client.subscribe(None);
    client
        .submit(CommandId(1), ask("Review the deliveries"))
        .await
        .unwrap();
    until(&mut feed, |c| matches!(c, Change::Answer { .. })).await;
    let existing = Target::Existing(owner.id());
    owner.shutdown().await.unwrap();
    let view = Session::context(open(existing), 32768, None).await.unwrap();
    let request: Value = serde_json::from_slice(&view.input).unwrap();
    let result = |i: usize| {
        serde_json::from_str::<Value>(request["messages"][i]["content"].as_str().unwrap()).unwrap()
    };
    assert_eq!(result(3), json!({"Ok":"status"}));
    assert_eq!(result(5)["Ok"]["trace"], trace);
    grant.revoke();
    assert!(matches!(
        Session::context(open(existing), 32768, None).await,
        Err(Error::Denied)
    ));
}

#[tokio::test]
async fn revocation_denies_context_after_a_completed_answer() {
    let f = Fixture::new().await;
    for &guest in routes() {
        let (options, grant, _) = f.completed(guest).await;
        grant.revoke();
        assert!(matches!(
            Session::context(options.with_inspector(&grant), 32768, None).await,
            Err(Error::Denied)
        ));
    }
}

#[tokio::test]
async fn wrong_or_disabled_handle_denies_the_entire_batch() {
    let f = Fixture::new().await;
    let grant = f.package.grant().unwrap();
    let trace = grant.trace().unwrap();
    let mut wrong = trace.to_owned();
    wrong.replace_range(..1, if trace.starts_with('0') { "1" } else { "0" });
    for &guest in routes() {
        for disabled in [false, true] {
            let denied = call("denied", if disabled { trace } else { &wrong }, guest);
            let sibling = if guest {
                ("sibling".into(), "fabric_exec".into(), json!({"source":r#"{ let h = kaji.grep("sibling").await?; Ok(kaji.read(h, 1).await?) }"#}).to_string())
            } else {
                (
                    "sibling".into(),
                    "grep".into(),
                    json!({"query":"sibling"}).to_string(),
                )
            };
            let script = vec![response(vec![sibling, denied])];
            let name = format!("denied-{guest}-{disabled}");
            let config = options(f.temp.path(), &name, Target::New, &script, false);
            let owner = if disabled {
                Session::open(config).await.unwrap()
            } else {
                Session::open(config.with_inspector(&grant)).await.unwrap()
            };
            let id = owner.id();
            let client = owner.handle();
            let mut feed = client.subscribe(None);
            client
                .submit(CommandId(1), ask("Inspect deliveries"))
                .await
                .unwrap();
            let failed = until(&mut feed, |c| matches!(c, Change::Failed { .. })).await;
            assert!(matches!(failed.change,Change::Failed{code} if code == "invalid_call"));
            let events = client.snapshot().await.unwrap().recent;
            assert!(!events.iter().any(|e| matches!(
                e.change,
                Change::CallsAccepted { .. }
                    | Change::ToolSettled { .. }
                    | Change::GuestWaiting { .. }
            )));
            if guest {
                assert!(
                    events
                        .iter()
                        .any(|e| matches!(&e.change, Change::GuestRejected(d) if d.code == "A002"))
                );
            }
            owner.shutdown().await.unwrap();
            assert_eq!(
                Session::verify(f.temp.path().join(name), id)
                    .await
                    .unwrap()
                    .commands,
                1
            );
        }
    }
}
