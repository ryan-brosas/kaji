use super::*;
use crate::session::{
    CacheCounters, Command, CommandId, Committed, Error, Feed, ReviewedUsage, SessionHandle,
    Snapshot, Status,
};

fn reply(mut socket: TcpStream, route: Route, attempt: u64, complete: bool, report: bool) {
    let model = if route == Route::Zro {
        ZRO_MODEL
    } else {
        REVISION
    };
    let id = format!("response-{attempt}");
    let text = if complete {
        "replacement answer"
    } else {
        "partial"
    };
    let mut chunk = json!({"model":model,"id":id,"choices":[{"index":0,
        "delta":{"content":text},"finish_reason":"stop"}]});
    let (input, output, cached) = (149 + attempt, 29 + attempt, 4 + attempt);
    if report && route == Route::Native {
        chunk["usage"] = json!({"prompt_tokens":input,"completion_tokens":output,
            "prompt_cache_hit_tokens":cached});
    }
    let mut body = format!("data: {chunk}\n\n");
    if report && route == Route::Zro {
        let usage = json!({"model":model,"id":id,"choices":[],"usage":{
            "prompt_tokens":input,"completion_tokens":output,"total_tokens":input+output,
            "prompt_tokens_details":{"cached_tokens":cached},"cost":0.000005}});
        body.push_str(&format!("data: {usage}\n\n"));
    }
    if complete {
        body.push_str("data: [DONE]\n\n");
    }
    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
}

fn usage(route: Route, attempt: u64) -> Change {
    let cached = Some(4 + attempt);
    Change::Usage {
        input: 149 + attempt,
        output: 29 + attempt,
        cache: Some(if route == Route::Zro {
            CacheCounters {
                cached_tokens: cached,
                ..Default::default()
            }
        } else {
            CacheCounters {
                hits: cached,
                ..Default::default()
            }
        }),
    }
}

fn changes(snapshot: &Snapshot) -> impl Iterator<Item = &Change> {
    snapshot.recent.iter().map(|event| &event.change)
}

fn reports(snapshot: &Snapshot) -> Vec<Change> {
    changes(snapshot)
        .filter(|change| matches!(change, Change::Usage { .. }))
        .cloned()
        .collect()
}

async fn wait_for(feed: &mut impl Feed<Committed>, predicate: impl Fn(&Change) -> bool) {
    timeout(Duration::from_secs(5), async {
        loop {
            let event = feed.next().await.unwrap().unwrap();
            if predicate(&event.change) {
                break;
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn replacement_owner_requires_budget_and_sends_only_one_fresh_request() {
    for (route, guest) in [
        (Route::Native, false),
        (Route::Zro, false),
        (Route::Zro, true),
    ]
    .into_iter()
    .filter(|(_, guest)| !guest || cfg!(feature = "guest"))
    {
        for report in [false, true] {
            for funded in [false, true] {
                let (mut model, listener) = local(route);
                model.options.guest = guest;
                // In the funded case, a third attempt cannot be hidden by the limit.
                model.options.max_cost_microusd =
                    if funded { 4 } else { 1 } * model.options.request_bound_microusd;
                assert_eq!(
                    model.budget_after(1),
                    Some((40, if funded { 120 } else { 0 }))
                );
                let first_server = serve(&listener, move |socket, body| {
                    assert_eq!(body.contains("fabric_exec"), guest);
                    reply(socket, route, 1, false, report);
                });
                let owner = loopback_owner(model).await;
                let handle = owner.handle();
                let mut feed = handle.subscribe(None);
                let ask = handle
                    .submit(
                        CommandId(1),
                        Command::Ask {
                            text: "lookup".into(),
                        },
                    )
                    .await
                    .unwrap();
                let turn = ask.turn.unwrap();
                wait_for(&mut feed, |change| {
                    matches!(change, Change::ReconciliationRequired)
                })
                .await;
                first_server.join().unwrap();
                let interrupted = handle.snapshot().await.unwrap();
                assert_eq!(interrupted.status, Status::Uncertain(turn));
                assert!(changes(&interrupted).any(|change| *change == Change::Reserved(1)));
                let mut expected_reports = if report {
                    vec![usage(route, 1)]
                } else {
                    vec![]
                };
                assert_eq!(reports(&interrupted), expected_reports);
                let replace = Command::ReplaceUncertain {
                    turn,
                    attempt: 1,
                    expected: interrupted.revision,
                };

                if !funded {
                    assert_eq!(
                        handle.submit(CommandId(2), replace).await,
                        Err(Error::Denied)
                    );
                    assert_eq!(handle.receipt(CommandId(2)).await.unwrap(), None);
                    assert_eq!(handle.snapshot().await.unwrap(), interrupted);
                    owner.shutdown().await.unwrap();
                    no_more(listener);
                    continue;
                }

                assert_ne!(ask.revision, interrupted.revision);
                let stale_attempt = Command::ReplaceUncertain {
                    turn,
                    attempt: 0,
                    expected: interrupted.revision,
                };
                let stale_revision = Command::ReplaceUncertain {
                    turn,
                    attempt: 1,
                    expected: ask.revision,
                };
                assert_eq!(
                    handle.submit(CommandId(3), stale_attempt).await,
                    Err(Error::Conflict)
                );
                assert_eq!(
                    handle.submit(CommandId(4), stale_revision).await,
                    Err(Error::Conflict)
                );
                assert_eq!(handle.snapshot().await.unwrap(), interrupted);
                no_more(listener.try_clone().unwrap());
                listener.set_nonblocking(false).unwrap();

                let second_server = serve(&listener, move |socket, body| {
                    assert_eq!(body.contains("fabric_exec"), guest);
                    reply(socket, route, 2, true, true);
                });
                let receipt = handle.submit(CommandId(2), replace.clone()).await.unwrap();
                assert_eq!(receipt.turn, Some(turn));
                assert_eq!(
                    handle.submit(CommandId(2), replace.clone()).await,
                    Ok(receipt.clone())
                );
                wait_for(&mut feed, |change| matches!(change, Change::Answer { .. })).await;
                assert_eq!(
                    handle.submit(CommandId(2), replace.clone()).await,
                    Ok(receipt.clone())
                );
                assert_eq!(
                    handle.submit(CommandId(5), replace).await,
                    Err(Error::Conflict)
                );
                assert_eq!(handle.receipt(CommandId(2)).await.unwrap(), Some(receipt));
                let finished = handle.snapshot().await.unwrap();
                assert_eq!(finished.status, Status::Finished(turn));
                owner.shutdown().await.unwrap();
                second_server.join().unwrap();
                no_more(listener);

                let decisions: Vec<_> = changes(&finished)
                    .filter(|change| {
                        matches!(
                            change,
                            Change::Reserved(_)
                                | Change::ReconciliationRequired
                                | Change::ReplacementApproved(_)
                        )
                    })
                    .cloned()
                    .collect();
                assert_eq!(
                    decisions,
                    [
                        Change::Reserved(1),
                        Change::ReconciliationRequired,
                        Change::ReplacementApproved(1),
                        Change::Reserved(2)
                    ]
                );
                expected_reports.push(usage(route, 2));
                assert_eq!(reports(&finished), expected_reports);
                assert!(changes(&finished).any(|change| matches!(change,
                    Change::Answer { text, .. } if text == "replacement answer")));
            }
        }
    }
}

#[tokio::test]
async fn replacement_owner_respects_retry_after_without_releasing_the_hold() {
    for route in [Route::Native, Route::Zro] {
        let (model, listener) = local(route);
        assert_eq!(model.budget_after(2), Some((40, 20)));
        let server = serve(&listener, |mut socket, _| {
            write!(socket, "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 3600\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let owner = loopback_owner(model).await;
        let handle = owner.handle();
        let mut feed = handle.subscribe(None);
        let ask = handle
            .submit(
                CommandId(1),
                Command::Ask {
                    text: "lookup".into(),
                },
            )
            .await
            .unwrap();
        wait_for(&mut feed, |c| *c == Change::ReconciliationRequired).await;
        server.join().unwrap();
        let hold = handle.snapshot().await.unwrap();
        let replace = Command::ReplaceUncertain {
            turn: ask.turn.unwrap(),
            attempt: 1,
            expected: hold.revision,
        };
        assert_eq!(
            handle.submit(CommandId(2), replace).await,
            Err(Error::Denied)
        );
        assert_eq!(handle.snapshot().await.unwrap(), hold);
        assert_eq!(handle.receipt(CommandId(2)).await.unwrap(), None);
        owner.shutdown().await.unwrap();
        no_more(listener);
    }
}

#[tokio::test]
async fn late_usage_during_replacement_does_not_change_the_new_attempt() {
    for (route, guest) in [
        (Route::Native, false),
        (Route::Native, true),
        (Route::Zro, false),
        (Route::Zro, true),
    ]
    .into_iter()
    .filter(|(_, guest)| !guest || cfg!(feature = "guest"))
    {
        let (mut model, listener) = local(route);
        model.options.guest = guest;
        model.options.max_cost_microusd = 4 * model.options.request_bound_microusd;
        let first_server = serve(&listener, move |socket, body| {
            assert_eq!(body.contains("fabric_exec"), guest);
            reply(socket, route, 1, false, false);
        });
        let owner = loopback_owner(model).await;
        let handle = owner.handle();
        let mut feed = handle.subscribe(None);
        let turn = handle
            .submit(
                CommandId(1),
                Command::Ask {
                    text: "lookup".into(),
                },
            )
            .await
            .unwrap()
            .turn
            .unwrap();
        wait_for(&mut feed, |change| {
            *change == Change::ReconciliationRequired
        })
        .await;
        first_server.join().unwrap();
        let interrupted = handle.snapshot().await.unwrap();
        assert_eq!(interrupted.status, Status::Uncertain(turn));
        assert!(reports(&interrupted).is_empty());
        let first_reserved_event = interrupted
            .recent
            .iter()
            .find(|event| event.change == Change::Reserved(1))
            .unwrap();
        let report = ReviewedUsage {
            turn,
            attempt: 1,
            reserved_cursor: first_reserved_event.cursor.clone(),
            report_digest: "a".repeat(64),
            input: 150,
            output: 30,
            cache: Some(CacheCounters {
                hits: Some(5),
                ..Default::default()
            }),
        };

        let (arrived_tx, arrived_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(1);
        let second_server = serve(&listener, move |socket, body| {
            assert_eq!(body.contains("fabric_exec"), guest);
            arrived_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(15)).unwrap();
            reply(socket, route, 2, true, true);
        });
        handle
            .submit(
                CommandId(2),
                Command::ReplaceUncertain {
                    turn,
                    attempt: 1,
                    expected: interrupted.revision,
                },
            )
            .await
            .unwrap();
        timeout(Duration::from_secs(5), arrived_rx)
            .await
            .unwrap()
            .unwrap();

        let record = Command::RecordUsage(report.clone());
        let receipt = timeout(
            Duration::from_secs(5),
            handle.submit(CommandId(3), record.clone()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(receipt.turn, Some(turn));
        assert_eq!(
            handle.submit(CommandId(3), record.clone()).await,
            Ok(receipt.clone())
        );
        let mut conflicting = report.clone();
        conflicting.output += 1;
        assert_eq!(
            handle
                .submit(CommandId(3), Command::RecordUsage(conflicting.clone()))
                .await,
            Err(Error::Conflict)
        );
        assert_eq!(
            timeout(
                Duration::from_secs(5),
                handle.submit(CommandId(4), Command::RecordUsage(conflicting)),
            )
            .await
            .unwrap(),
            Err(Error::Conflict)
        );
        assert_eq!(handle.receipt(CommandId(4)).await.unwrap(), None);
        let pending = handle.snapshot().await.unwrap();
        assert_eq!(pending.status, Status::Running(turn));
        assert!(reports(&pending).is_empty());
        assert!(changes(&pending).any(|change| *change == Change::LateUsage(report.clone())));
        assert!(!changes(&pending).any(|change| matches!(change, Change::Answer { .. })));

        release_tx.send(()).unwrap();
        wait_for(&mut feed, |change| matches!(change, Change::Answer { .. })).await;
        assert_eq!(
            handle.submit(CommandId(3), record).await,
            Ok(receipt.clone())
        );
        assert_eq!(handle.receipt(CommandId(3)).await.unwrap(), Some(receipt));
        let finished = handle.snapshot().await.unwrap();
        assert_eq!(finished.status, Status::Finished(turn));
        assert_eq!(
            changes(&finished)
                .filter(|change| matches!(change, Change::LateUsage(_)))
                .cloned()
                .collect::<Vec<_>>(),
            vec![Change::LateUsage(report)]
        );
        assert_eq!(
            changes(&finished)
                .filter(|change| matches!(change, Change::Reserved(_)))
                .count(),
            2
        );
        assert_eq!(reports(&finished), vec![usage(route, 2)]);
        assert!(changes(&finished).any(|change| matches!(change,
            Change::Answer { text, .. } if text == "replacement answer")));
        owner.shutdown().await.unwrap();
        second_server.join().unwrap();
        no_more(listener);
    }
}
