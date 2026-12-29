use super::*;
use crate::{
    model::{Model, Running},
    session::{Change, Status},
};
use std::time::Duration;
use tokio::sync::Notify;

struct Waiting(Arc<Notify>);
impl Model for Waiting {
    fn run(&self, request: Request) -> Running<'_> {
        Box::pin(async move {
            for i in 0..PREVIEWS * 2 {
                request
                    .previews
                    .send(Preview {
                        turn: request.turn,
                        attempt: request.attempt,
                        text: i.to_string(),
                    })
                    .unwrap();
            }
            self.0.notify_one();
            std::future::pending().await
        })
    }
}

fn ask() -> Command {
    Command::Ask {
        text: "inspect".into(),
    }
}

async fn cycle() {
    let workspace = Arc::new(Memory);
    let released = Arc::downgrade(&workspace);
    let started = Arc::new(Notify::new());
    let model = Arc::new(Waiting(started.clone()));
    let drained = Arc::downgrade(&model);
    let session = Session::start(Profile::new(workspace, model))
        .await
        .unwrap();
    let client = session.client.clone();
    let mut fast = client.subscribe(None);
    let mut slow = client.subscribe(None);
    let mut previews = client.previews();
    let id = CommandId(1);
    let (a, b) = tokio::join!(client.submit(id, ask()), client.submit(id, ask()));
    let admitted = a.unwrap();
    assert_eq!(admitted, b.unwrap());
    let turn = admitted.turn.unwrap();
    started.notified().await;
    let first = fast.next().await.unwrap().unwrap();
    assert_eq!(first.change, Change::Accepted(id));
    client
        .submit(CommandId(2), Command::Stop { turn })
        .await
        .unwrap();
    let mut history = vec![first];
    loop {
        let event = fast.next().await.unwrap().unwrap();
        let stopped = event.change == Change::Stopped;
        history.push(event);
        if stopped {
            break;
        }
    }
    assert_eq!(client.snapshot().await.unwrap().status, Status::Held(turn));
    assert_eq!(client.receipt(id).await.unwrap(), Some(admitted));
    session.shutdown().await.unwrap();
    assert_eq!(fast.next().await.unwrap(), None);
    let mut caught_up = Vec::new();
    while let Some(event) = slow.next().await.unwrap() {
        caught_up.push(event)
    }
    assert_eq!(history, caught_up);
    assert_eq!(history.len(), 4);
    assert_eq!(history[1].change, Change::Accepted(CommandId(2)));
    assert_eq!(history[2].change, Change::StopRequested);
    let mut retained = 0;
    while previews.next().await.unwrap().is_some() {
        retained += 1;
    }
    assert_eq!(retained, PREVIEWS);
    assert_eq!(released.strong_count(), 0);
    assert_eq!(drained.strong_count(), 0);
    for queue in [&client.commands, &client.stop] {
        assert!(queue.is_closed());
        assert_eq!(queue.capacity(), queue.max_capacity());
    }
}

#[tokio::test]
async fn slow_subscriber_and_full_previews_never_block_stop() {
    tokio::time::timeout(Duration::from_secs(10), async {
        for _ in 0..100 {
            cycle().await;
        }
    })
    .await
    .unwrap();
}

// On a current-thread runtime the owner cannot poll until we yield.
fn fill_admissions(client: &Client) -> Vec<watch::Receiver<Decision>> {
    let mut replies = Vec::new();
    for i in 0..ADMISSIONS {
        let (reply, rx) = watch::channel(None);
        client
            .commands
            .try_send(Admission {
                id: CommandId(10 + i as u128),
                command: ask(),
                reply,
            })
            .unwrap();
        replies.push(rx);
    }
    replies
}

#[tokio::test]
async fn stop_uses_reserved_capacity() {
    let session = Session::scripted("answer".into()).await.unwrap();
    let client = session.client.clone();
    let mut replies = fill_admissions(&client);
    assert_eq!(client.submit(CommandId(90), ask()).await, Err(Error::Busy));
    let stop = Command::Stop {
        turn: crate::session::TurnId(1),
    };
    assert_eq!(
        client.submit(CommandId(91), stop).await,
        Err(Error::Conflict)
    );
    assert!(
        replies
            .remove(0)
            .wait_for(Option::is_some)
            .await
            .unwrap()
            .as_ref()
            .unwrap()
            .is_ok()
    );
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn writer_failure_prevents_activation() {
    let workspace = Arc::new(Memory);
    let released = Arc::downgrade(&workspace);
    let profile = Profile::new(workspace, Arc::new(Scripted("answer".into())))
        .with_writer(|_| Err(crate::scope::ActivationError::Failed("writer")));
    assert!(matches!(Session::start(profile).await, Err(Error::Closed)));
    assert_eq!(released.strong_count(), 0);
}

#[tokio::test]
async fn shutdown_drains_active_model_and_retries_bypass_full_queue() {
    let started = Arc::new(Notify::new());
    let model = Arc::new(Waiting(started.clone()));
    let drained = Arc::downgrade(&model);
    let session = Session::start(Profile::new(Arc::new(Memory), model))
        .await
        .unwrap();
    let client = session.client.clone();
    let _previews = client.previews();
    let admitted = client.submit(CommandId(1), ask()).await.unwrap();
    started.notified().await;
    let mut queued = Vec::new();
    for _ in 0..ADMISSIONS {
        let (reply, rx) = watch::channel(None);
        client
            .commands
            .try_send(Admission {
                id: CommandId(3),
                command: ask(),
                reply,
            })
            .unwrap();
        queued.push(rx);
    }
    assert_eq!(
        client.submit(CommandId(1), ask()).await,
        Ok(admitted.clone())
    );
    assert_eq!(
        client
            .submit(
                CommandId(1),
                Command::Ask {
                    text: "changed".into()
                }
            )
            .await,
        Err(Error::Conflict)
    );
    tokio::time::timeout(Duration::from_secs(2), session.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(drained.strong_count(), 0);
    assert_eq!(
        client.snapshot().await.unwrap().status,
        Status::Held(admitted.turn.unwrap())
    );
    assert_eq!(client.commands.capacity(), ADMISSIONS);
    assert!(client.pending.lock().unwrap().is_empty());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn scripted_crash_boundaries() {
    use std::{env, path::PathBuf, process};
    const ANSWER: &str = "persisted";
    if let Some(dir) = env::var_os("KAJI_TEST_PROJECT") {
        let session = Session::scripted_at(PathBuf::from(dir), ANSWER.into())
            .await
            .unwrap();
        let handle = session.handle();
        let mut events = handle.subscribe(None);
        handle.submit(CommandId(7), ask()).await.unwrap();
        while let Some(event) = events.next().await.unwrap() {
            assert!(!matches!(event.change, Change::Answer { .. }), "missed cut");
        }
        panic!("owner closed before cut");
    }
    for cut in [
        "before-1", "after-1", "before-2", "after-2", "before-3", "after-3",
    ] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let status = process::Command::new(env::current_exe().unwrap())
            .env_clear()
            .env("KAJI_TEST_PROJECT", &dir)
            .env("KAJI_TEST_CUT", cut)
            .args([
                "--exact",
                "driver::hosting_tests::scripted_crash_boundaries",
            ])
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(71), "{cut}");
        let previous = Session::inspect_scripted(dir.clone(), ANSWER)
            .await
            .unwrap();
        let session = Session::scripted_at(dir.clone(), ANSWER.into())
            .await
            .unwrap();
        let client = session.handle();
        let view = client.snapshot().await.unwrap();
        assert_eq!(
            Session::inspect_scripted(dir.clone(), ANSWER)
                .await
                .unwrap(),
            view
        );
        assert!(matches!(
            Session::scripted_at(dir.clone(), ANSWER.into()).await,
            Err(Error::Busy)
        ));
        if cut == "before-1" {
            assert_eq!(view.status, Status::Idle);
            assert_eq!(client.receipt(CommandId(7)).await.unwrap(), None);
        } else {
            let original = client.receipt(CommandId(7)).await.unwrap().unwrap();
            assert_eq!(client.submit(CommandId(7), ask()).await.unwrap(), original);
            assert_eq!(
                client
                    .submit(
                        CommandId(7),
                        Command::Ask {
                            text: "other".into()
                        }
                    )
                    .await,
                Err(Error::Conflict)
            );
            let turn = original.turn.unwrap();
            match cut {
                "after-1" | "before-2" => {
                    assert_eq!(view.status, Status::Held(turn));
                    let command = Command::Resume {
                        turn,
                        expected: view.revision,
                    };
                    let receipt = client.submit(CommandId(8), command.clone()).await.unwrap();
                    let mut events = client.subscribe(Some(receipt.cursor.clone()));
                    assert!(matches!(
                        events.next().await.unwrap().unwrap().change,
                        Change::Reserved(1)
                    ));
                    assert!(matches!(
                        events.next().await.unwrap().unwrap().change,
                        Change::Answer { .. }
                    ));
                    assert_eq!(client.submit(CommandId(8), command).await.unwrap(), receipt);
                }
                "after-2" | "before-3" => {
                    assert_eq!(view.status, Status::Uncertain(turn));
                    assert_eq!(
                        client
                            .submit(
                                CommandId(8),
                                Command::Resume {
                                    turn,
                                    expected: view.revision
                                }
                            )
                            .await,
                        Err(Error::Conflict)
                    );
                    assert_eq!(client.snapshot().await.unwrap(), view);
                }
                _ => {
                    assert_eq!(view.status, Status::Finished(turn));
                    assert_eq!(view, previous);
                }
            }
        }
        let expected = client.snapshot().await.unwrap();
        session.shutdown().await.unwrap();
        assert_eq!(
            Session::inspect_scripted(dir.clone(), "wrong").await,
            Err(Error::Denied)
        );
        let again = Session::scripted_at(dir, ANSWER.into()).await.unwrap();
        assert_eq!(again.handle().snapshot().await.unwrap(), expected);
        again.shutdown().await.unwrap();
    }
}

#[cfg(target_os = "linux")]
async fn reserved_session(dir: std::path::PathBuf) -> (Session, Receipt) {
    let started = Arc::new(Notify::new());
    let profile = Profile::new(Arc::new(Memory), Arc::new(Waiting(started.clone())))
        .resolve()
        .unwrap();
    let (writer, journal) = Writer::open(dir, Session::binding("test")).await.unwrap();
    let session = Session::launch(profile, journal.clone(), Some((writer, journal)))
        .await
        .unwrap();
    let client = session.handle();
    let _preview = client.previews();
    let receipt = client.submit(CommandId(1), ask()).await.unwrap();
    started.notified().await;
    (session, receipt)
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn backup_with_a_blocked_writer_preserves_only_confirmed_receipts() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    let copy = root.path().join("backup");
    let (session, receipt) = reserved_session(dir.clone()).await;
    let id = session.id();
    let client = session.client.clone();
    let before = client.snapshot().await.unwrap();
    let lock = rusqlite::Connection::open(dir.join("state.sqlite3")).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let queued = fill_admissions(&client);
    assert_eq!(client.submit(CommandId(90), ask()).await, Err(Error::Busy));
    let turn = receipt.turn.unwrap();
    let stop = || client.submit(CommandId(2), Command::Stop { turn });
    let (first, retry, backup) = tokio::join!(
        biased;
        stop(),
        stop(),
        async {
            // Wait for the owner to take the stop, with the write lock held.
            drop(client.stop.reserve_many(client.stop.max_capacity()).await.unwrap());
            assert_eq!(client.commands.capacity(), 0);
            assert_eq!(client.snapshot().await.unwrap(), before);
            Session::backup(dir.clone(), id, copy.clone()).await.unwrap()
        }
    );
    assert_eq!(first, Err(Error::Unconfirmed));
    assert_eq!(retry, first);
    assert_eq!(session.shutdown().await, Err(Error::Unconfirmed));
    assert!(queued.iter().all(|rx| rx.borrow().is_none()));
    assert_eq!(client.receipt(CommandId(2)).await.unwrap(), None);
    assert_eq!(client.snapshot().await.unwrap(), before);
    lock.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    assert_eq!(backup.verified.cursor, before.cursor);
    assert_eq!(backup.verified.commands, 1);
    assert_eq!(Session::verify_backup(copy, id).await.unwrap(), backup);
    assert_eq!(
        Session::verify(dir.clone(), id).await.unwrap(),
        backup.verified
    );

    let again = Session::scripted_at(dir, "test".into()).await.unwrap();
    let reopened = again.handle();
    assert_eq!(reopened.submit(CommandId(1), ask()).await.unwrap(), receipt);
    assert_eq!(reopened.receipt(CommandId(2)).await.unwrap(), None);
    assert_eq!(
        reopened.snapshot().await.unwrap().status,
        Status::Uncertain(turn)
    );
    again.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancelling_reserved_work_never_authorizes_resend() {
    for explicit in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let (session, receipt) = reserved_session(dir.clone()).await;
        let client = session.handle();
        let turn = receipt.turn.unwrap();
        if explicit {
            client
                .submit(CommandId(2), Command::Stop { turn })
                .await
                .unwrap();
        }
        session.shutdown().await.unwrap();
        let again = Session::scripted_at(dir, "test".into()).await.unwrap();
        assert_eq!(
            again.handle().snapshot().await.unwrap().status,
            Status::Uncertain(turn)
        );
        again.shutdown().await.unwrap();
    }
}

#[cfg(target_os = "linux")]
#[test]
fn shutdown_keeps_a_finished_direct_receipt_and_consumes_steering_once() {
    use crate::{
        actions::{Inspector, Repository},
        inspector::InspectorPackage,
        model::stream::{Call, Terminal},
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("allowed"), "word\n").unwrap();
            let dir = root.path().join("source");
            let source = Session::scripted_at(dir.clone(), "answer".into())
                .await
                .unwrap();
            let mut package = InspectorPackage::default();
            package
                .install(dir, source.id(), vec![], |_| Ok(()))
                .await
                .unwrap();
            let grant = package.grant().unwrap();
            source.shutdown().await.unwrap();

            for (name, arguments) in [
                ("grep", r#"{"query":"word"}"#.into()),
                (
                    "duplicates",
                    serde_json::json!({"trace":grant.trace().unwrap()}).to_string(),
                ),
            ] {
                let mut inspector = Inspector::open(root.path(), vec!["allowed".into()]).unwrap();
                inspector.grants.inspector = Some(grant.clone());
                let repo = Arc::new(Repository(Mutex::new(inspector)));
                let profile = Profile::new(repo.clone(), Arc::new(Scripted("unused".into())));
                let mut journal = Journal::new(SessionId(11));
                let turn = journal.submit(CommandId(1), ask()).unwrap().turn.unwrap();
                journal.reserve(turn, 1).unwrap();
                let call = Call {
                    #[cfg(feature = "guest")]
                    image: None,
                    name: name.into(),
                    arguments,
                    wire_id: "one".into(),
                    wire_arguments: None,
                };
                Mutation::Terminal(
                    turn,
                    Terminal {
                        text: String::new(),
                        calls: vec![call],
                        usage: None,
                    },
                )
                .apply(&mut journal)
                .unwrap();
                let session = Session::launch(profile.resolve().unwrap(), journal, None)
                    .await
                    .unwrap();
                let client = session.client.clone();

                // Queue the read behind a gate on the only blocking thread.
                // Keep the owner off the current thread while that read finishes.
                let (release, gate) = std::sync::mpsc::channel();
                let barrier = tokio::task::spawn_blocking(move || {
                    gate.recv_timeout(Duration::from_secs(5)).unwrap()
                });
                let steer = Command::Steer {
                    turn,
                    text: "extra".into(),
                };
                client.submit(CommandId(2), steer).await.unwrap();
                let (done, finished) = std::sync::mpsc::channel();
                let sentinel = tokio::task::spawn_blocking(move || done.send(()).unwrap());
                release.send(()).unwrap();
                finished.recv_timeout(Duration::from_secs(5)).unwrap();
                assert_eq!(repo.0.lock().unwrap().calls(), 1);
                assert!(client.view.borrow().turn.pending().is_some());
                session.shutdown().await.unwrap();
                barrier.await.unwrap();
                sentinel.await.unwrap();

                let held = client.snapshot().await.unwrap();
                assert_eq!(held.status, Status::Held(turn));
                let tail = &held.recent[held.recent.len() - 3..];
                assert!(matches!(tail[0].change, Change::ToolSettled { .. }));
                assert_eq!(tail[1].change, Change::Steered(CommandId(2)));
                assert_eq!(tail[0].revision, tail[1].revision);
                assert_eq!(tail[2].change, Change::Stopped);
                let state = client.view.borrow();
                assert_eq!(state.attempt, 1);
                assert!(!state.steering_pending());
                assert_eq!(state.turn.ledger, repo.0.lock().unwrap().ledger());
                assert!(state.turn.pending().is_none());
                assert_eq!(state.turn.exchanges().unwrap()[0].results.len(), 1);
            }
        });
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn withdrawal_during_the_rebuild_holds_remaining_input_without_a_send() {
    gated_steering_rebuild(false).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn stopping_during_the_rebuild_resumes_steering_in_order() {
    gated_steering_rebuild(true).await;
}

#[cfg(target_os = "linux")]
async fn gated_steering_rebuild(stop: bool) {
    use crate::actions::{Inspector, Workspace};
    use std::{sync::mpsc as sync, thread};

    struct Gated {
        owner: thread::ThreadId,
        inspector: Mutex<Inspector>,
        blocked: mpsc::UnboundedSender<sync::Sender<()>>,
    }
    impl Workspace for Gated {
        fn target(&self) -> &str {
            "repository"
        }
        fn inspector(&self) -> Option<&Mutex<Inspector>> {
            // Only pause the blocking worker, never the current-thread owner.
            if thread::current().id() != self.owner {
                let (release, ready) = sync::channel();
                self.blocked.send(release).unwrap();
                ready.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            Some(&self.inspector)
        }
    }

    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("allowed"), "text").unwrap();
    let (blocked, mut waits) = mpsc::unbounded_channel();
    let workspace = Gated {
        owner: thread::current().id(),
        inspector: Mutex::new(Inspector::open(root.path(), vec!["allowed".into()]).unwrap()),
        blocked,
    };
    let session = Session::start(Profile::new(
        Arc::new(workspace),
        Arc::new(Scripted("ok".into())),
    ))
    .await
    .unwrap();
    let client = session.handle();
    tokio::time::timeout(Duration::from_secs(8), async {
        let turn = client
            .submit(CommandId(1), ask())
            .await
            .unwrap()
            .turn
            .unwrap();
        let initial = waits.recv().await.unwrap();
        for (id, text) in [(2, "withdraw"), (3, "keep")] {
            client
                .submit(
                    CommandId(id),
                    Command::Steer {
                        turn,
                        text: text.into(),
                    },
                )
                .await
                .unwrap();
        }
        initial.send(()).unwrap();
        let retry = waits.recv().await.unwrap();
        assert_eq!(session.queued().steering, [CommandId(2), CommandId(3)]);
        let command = if stop {
            Command::Stop { turn }
        } else {
            Command::Withdraw {
                command: CommandId(2),
                expected: session.queued().revision,
            }
        };
        let cut = client.submit(CommandId(4), command).await.unwrap();
        retry.send(()).unwrap();
        let mut feed = client.subscribe(Some(cut.cursor));
        assert_eq!(
            feed.next().await.unwrap().unwrap().change,
            if stop {
                Change::Stopped
            } else {
                Change::Failed {
                    code: "steering_changed".into(),
                }
            }
        );
        assert_eq!(session.client.view.borrow().attempt, 0);
        assert_eq!(
            session.queued().steering,
            if stop {
                vec![CommandId(2), CommandId(3)]
            } else {
                vec![CommandId(3)]
            }
        );
        let held = client.snapshot().await.unwrap();
        assert_eq!(held.status, Status::Held(turn));
        client
            .submit(
                CommandId(5),
                Command::Resume {
                    turn,
                    expected: held.revision,
                },
            )
            .await
            .unwrap();
        let first = waits.recv().await.unwrap();
        if stop {
            assert_eq!(session.client.view.borrow().attempt, 0);
            assert_eq!(session.queued().steering, [CommandId(3)]);
        }
        first.send(()).unwrap();
        if stop {
            let second = waits.recv().await.unwrap();
            assert_eq!(session.client.view.borrow().attempt, 1);
            assert!(session.queued().steering.is_empty());
            second.send(()).unwrap();
        }
        loop {
            if matches!(
                feed.next().await.unwrap().unwrap().change,
                Change::Answer { .. }
            ) {
                break;
            }
        }
        assert_eq!(
            session.client.view.borrow().attempt,
            if stop { 2 } else { 1 }
        );
        assert!(session.queued().steering.is_empty());
        if stop {
            let snapshot = client.snapshot().await.unwrap();
            let prepared = snapshot
                .recent
                .iter()
                .filter_map(|event| match &event.change {
                    Change::Prepared { bytes, digest } => Some((*bytes, digest.clone())),
                    _ => None,
                })
                .collect::<Vec<_>>();
            let expected = ["inspect\nwithdraw", "inspect\nwithdraw\nkeep"].map(|text| {
                let input = crate::context::project(text, &[], 6912, |_| true).unwrap();
                (input.len(), blake3::hash(&input).to_hex().to_string())
            });
            assert_eq!(prepared, expected);
            assert_eq!(
                snapshot
                    .recent
                    .iter()
                    .filter_map(|event| match event.change {
                        Change::Steered(id) => Some(id),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                [CommandId(2), CommandId(3)]
            );
        }
    })
    .await
    .unwrap();
    session.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn steering_replaces_unsent_request_then_stop_bypasses_full_previews() {
    for extra in [false, true] {
        blocked_preparation_with_steering(extra).await;
    }
}

#[cfg(target_os = "linux")]
async fn blocked_preparation_with_steering(extra: bool) {
    use crate::actions::{Inspector, Repository};
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("allowed"), "text").unwrap();
    let inspector = Inspector::open(root.path(), vec!["allowed".into()]).unwrap();
    let repository = Arc::new(Repository(Mutex::new(inspector)));
    let started = Arc::new(Notify::new());
    let session = Session::start(Profile::new(
        repository.clone(),
        Arc::new(Waiting(started.clone())),
    ))
    .await
    .unwrap();
    let client = session.handle();
    let mut previews = client.previews();
    let (locked, ready) = tokio::sync::oneshot::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let barrier = tokio::task::spawn_blocking(move || {
        let _guard = repository.0.lock().unwrap();
        locked.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    ready.await.unwrap();
    let turn = client
        .submit(CommandId(1), ask())
        .await
        .unwrap()
        .turn
        .unwrap();
    client
        .submit(
            CommandId(2),
            Command::Steer {
                turn,
                text: "include tests".into(),
            },
        )
        .await
        .unwrap();
    let (steers, follow_ups) = if extra {
        client
            .submit(
                CommandId(3),
                Command::Steer {
                    turn,
                    text: "check examples".into(),
                },
            )
            .await
            .unwrap();
        client
            .submit(
                CommandId(4),
                Command::FollowUp {
                    text: "inspect docs".into(),
                },
            )
            .await
            .unwrap();
        (vec![CommandId(2), CommandId(3)], vec![CommandId(4)])
    } else {
        (vec![CommandId(2)], vec![])
    };
    let queued = session.queued();
    assert_eq!(queued.steering, steers);
    assert_eq!(queued.follow_ups, follow_ups);
    assert_eq!(session.client.view.borrow().attempt, 0);
    release.send(()).unwrap();
    barrier.await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    let prepared = crate::context::project("inspect\ninclude tests", &[], 6912, |_| true).unwrap();
    let snapshot = client.snapshot().await.unwrap();
    assert_eq!(session.client.view.borrow().attempt, 1);
    assert!(snapshot.recent.iter().any(|event| event.change
        == Change::Prepared {
            bytes: prepared.len(),
            digest: blake3::hash(&prepared).to_hex().to_string()
        }));
    assert_eq!(
        snapshot
            .recent
            .iter()
            .filter_map(|event| match event.change {
                Change::Steered(id) => Some(id),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [CommandId(2)]
    );
    let queued = session.queued();
    assert_eq!(queued.steering.as_slice(), &steers[1..]);
    assert_eq!(queued.follow_ups, follow_ups);
    let stop = client
        .submit(CommandId(5), Command::Stop { turn })
        .await
        .unwrap();
    let mut feed = client.subscribe(Some(stop.cursor));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), feed.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .change,
        Change::ReconciliationRequired
    );
    assert_eq!(session.queued().steering, queued.steering);
    assert_eq!(session.queued().follow_ups, queued.follow_ups);
    session.shutdown().await.unwrap();
    let mut retained = 0;
    while previews.next().await.unwrap().is_some() {
        retained += 1;
    }
    assert_eq!(retained, PREVIEWS);
}
