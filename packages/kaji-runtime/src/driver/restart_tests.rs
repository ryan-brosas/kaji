//! Crash the actual recorded owner on both sides of every SQLite commit.
use super::*;
use crate::session::{Change, Response, Revision, Status, TurnId};
use std::{cell::Cell, env, fs, io::Write, path::Path, time::Duration};

const ID: CommandId = CommandId(17);
const ANSWER: &str = "The wildcard match arm in src/main.rs exits with 2. tests/cli.rs covers it in rejects_extra_arguments.";
const PATHS: [&str; 2] = ["src/main.rs", "tests/cli.rs"];

// These tests and their owners run on the same current-thread Tokio runtime.
thread_local! {
    static CANCEL_AFTER_RESERVE: Cell<bool> = const { Cell::new(false) };
    static STOP_AFTER_RESERVE: Cell<Option<(mpsc::Sender<Admission>, Admission)>> = const { Cell::new(None) };
    static DISPATCHES: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn after_reserve(cancel: &tokio_util::sync::CancellationToken) {
    if CANCEL_AFTER_RESERVE.replace(false) {
        cancel.cancel();
    }
    if let Some((queue, admission)) = STOP_AFTER_RESERVE.take() {
        assert!(queue.try_send(admission).is_ok());
    }
}

pub(super) fn dispatch_started() {
    DISPATCHES.set(DISPATCHES.get() + 1);
}

// Outside both the checkout and journal, so a killed transaction cannot erase
// evidence that a provider or tool was actually dispatched.
pub(super) fn trace(effect: &str) {
    if let Some(root) = env::var_os("KAJI_MATRIX_ROOT") {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(Path::new(&root).join("effects"))
            .unwrap();
        writeln!(file, "{effect}").unwrap();
    }
}

fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (name, text) in PATHS.into_iter().zip([
        include_str!("../../../../tests/fixtures/inspect/repo/src/main.rs"),
        include_str!("../../../../tests/fixtures/inspect/repo/tests/cli.rs"),
    ]) {
        let path = root.path().join("repo").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    root
}

async fn open(root: &Path) -> Session {
    Session::recorded(
        root.join("repo"),
        PATHS.map(String::from).into(),
        vec![
            Response {
                text: String::new(),
                calls: vec![
                    (
                        "branch".into(),
                        "grep".into(),
                        r#"{"query":"ExitCode::from(2)"}"#.into(),
                    ),
                    (
                        "test".into(),
                        "grep".into(),
                        r#"{"query":"fn rejects_extra_arguments"}"#.into(),
                    ),
                ],
                usage: Some((100, 20)),
                interrupted: false,
            },
            Response {
                text: ANSWER.into(),
                calls: vec![],
                usage: Some((200, 30)),
                interrupted: false,
            },
        ],
        Some(root.join("state")),
    )
    .await
    .unwrap()
}

fn ask() -> Command {
    Command::Ask {
        text: "Where does this CLI reject extra arguments, and which test covers it?".into(),
    }
}

async fn finish(client: &Client) {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut events = client.subscribe(None);
        loop {
            match events.next().await.unwrap().unwrap().change {
                Change::Answer { text, .. } => {
                    assert_eq!(text, ANSWER);
                    break;
                }
                Change::Failed { code } => panic!("{code}"),
                _ => {}
            }
        }
    })
    .await
    .expect("recorded owner did not finish");
}

fn assert_counts(client: &Client, attempts: usize, settled: usize, answers: usize) {
    let journal = client.view.borrow();
    assert_eq!(journal.turn.attempts, attempts);
    let pages: Vec<_> = journal.turn.pages().collect();
    assert_eq!(pages.len(), settled);
    for (page, path) in pages.iter().zip(PATHS) {
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].path, path);
    }
    let snapshot = journal.snapshot();
    let count = |predicate: fn(&Change) -> bool| {
        snapshot
            .recent
            .iter()
            .filter(|row| predicate(&row.change))
            .count()
    };
    assert_eq!(count(|c| matches!(c, Change::Accepted(ID))), 1);
    assert_eq!(count(|c| matches!(c, Change::Reserved(_))), attempts);
    assert_eq!(count(|c| matches!(c, Change::ToolSettled { .. })), settled);
    assert_eq!(count(|c| matches!(c, Change::Answer { .. })), answers);
}

#[tokio::test]
async fn uninterrupted_recording_has_seven_revisions() {
    let root = fixture();
    let session = open(root.path()).await;
    session.client.submit(ID, ask()).await.unwrap();
    finish(&session.client).await;
    assert_counts(&session.client, 2, 2, 1);
    let snapshot = session.client.snapshot().await.unwrap();
    assert_eq!(snapshot.revision, Revision(7));
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn stop_keeps_the_completed_preparation_read() {
    preparation_read(false, false).await;
}

#[tokio::test]
async fn shutdown_keeps_the_completed_preparation_read() {
    preparation_read(true, false).await;
}

#[tokio::test]
async fn stop_keeps_discarded_and_rebuilt_preparation_reads() {
    preparation_read(false, true).await;
}

async fn preparation_read(shutdown: bool, invalidate: bool) {
    use crate::{
        actions::{Inspector, Repository},
        model::{Model, Running, recorded::Recorded},
    };
    use std::sync::atomic::AtomicBool;

    struct Gated {
        recording: Recorded,
        armed: AtomicBool,
        waiting: mpsc::UnboundedSender<std::sync::mpsc::Sender<()>>,
    }
    impl Model for Gated {
        fn run(&self, request: Request) -> Running<'_> {
            self.armed.store(request.exchange == 0, Ordering::Release);
            self.recording.run(request)
        }
        fn guest(&self) -> bool {
            // Projection selects the tool schema after rechecking evidence.
            if self.armed.swap(false, Ordering::AcqRel) {
                let (release, wait) = std::sync::mpsc::channel();
                self.waiting.send(release).unwrap();
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            self.recording.guest()
        }
    }

    for guest in [false, true]
        .into_iter()
        .filter(|g| !g || cfg!(feature = "guest"))
    {
        let root = fixture();
        let dir = root.path().join("state");
        let path = PATHS[0];
        let bytes = fs::metadata(root.path().join("repo").join(path))
            .unwrap()
            .len();
        let (waiting, mut ready) = mpsc::unbounded_channel();
        let (name, args) = if guest {
            (
                "fabric_exec",
                r#"{"source":"{ Ok(kaji.grep(\"ExitCode\").await?) }"}"#,
            )
        } else {
            ("grep", r#"{"query":"ExitCode"}"#)
        };
        let model = Arc::new(Gated {
            armed: AtomicBool::new(false),
            waiting,
            recording: Recorded(
                vec![
                    Response {
                        text: String::new(),
                        calls: vec![("one".into(), name.into(), args.into())],
                        usage: None,
                        interrupted: false,
                    },
                    Response {
                        text: ANSWER.into(),
                        calls: vec![],
                        usage: None,
                        interrupted: false,
                    },
                ],
                vec![],
            ),
        });
        let launch = || async {
            let (writer, journal) = Writer::open(dir.clone(), "recheck".into()).await.unwrap();
            let mut inspector =
                Inspector::open(&root.path().join("repo"), vec![path.into()]).unwrap();
            inspector.restore(journal.turn.ledger.clone()).unwrap();
            let profile = Profile::new(Arc::new(Repository(Mutex::new(inspector))), model.clone())
                .resolve()
                .unwrap();
            Session::launch(profile, journal.clone(), Some((writer, journal)))
                .await
                .unwrap()
        };

        let session = launch().await;
        let id = session.id();
        let client = session.client.clone();
        let turn = client.submit(ID, ask()).await.unwrap().turn.unwrap();
        let mut release = tokio::time::timeout(Duration::from_secs(8), ready.recv())
            .await
            .unwrap()
            .unwrap();
        let ledger =
            |client: &Client| serde_json::to_value(&client.view.borrow().turn.ledger).unwrap();
        let mut expected = ledger(&client);
        assert_eq!(expected["calls"], 1);
        let left = expected["remaining"].as_u64().unwrap();
        expected["remaining"] = (left - bytes).into();
        if invalidate {
            client
                .submit(
                    CommandId(18),
                    Command::Steer {
                        turn,
                        text: "check the tests".into(),
                    },
                )
                .await
                .unwrap();
            model.armed.store(true, Ordering::Release);
            release.send(()).unwrap();
            release = tokio::time::timeout(Duration::from_secs(8), ready.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(ledger(&client), expected, "discarded scan guest={guest}");
            assert_eq!(session.queued().steering, [CommandId(18)]);
            assert_eq!(client.view.borrow().attempt, 1);
            assert_eq!(
                client
                    .snapshot()
                    .await
                    .unwrap()
                    .recent
                    .iter()
                    .filter(|event| matches!(event.change, Change::PreparationDiscarded))
                    .count(),
                1
            );
            expected["remaining"] = (left - 2 * bytes).into();
        }
        if shutdown {
            let closing = tokio::spawn(session.shutdown());
            client.commands.closed().await;
            release.send(()).unwrap();
            closing.await.unwrap().unwrap();
        } else {
            let stop = client
                .submit(CommandId(19), Command::Stop { turn })
                .await
                .unwrap();
            release.send(()).unwrap();
            let mut feed = client.subscribe(Some(stop.cursor));
            assert_eq!(feed.next().await.unwrap().unwrap().change, Change::Stopped);
            session.shutdown().await.unwrap();
        }

        Session::verify(dir.clone(), id).await.unwrap();
        let reopened = launch().await;
        let client = &reopened.client;
        let snapshot = client.snapshot().await.unwrap();
        assert_eq!(snapshot.status, Status::Held(turn));
        assert_eq!(client.view.borrow().attempt, 1);
        assert_eq!(ledger(client), expected, "guest={guest}");
        if invalidate {
            assert_eq!(reopened.queued().steering, [CommandId(18)]);
        }
        client
            .submit(
                CommandId(20),
                Command::Resume {
                    turn,
                    expected: snapshot.revision,
                },
            )
            .await
            .unwrap();
        finish(client).await;
        assert_eq!(client.view.borrow().attempt, 2);
        expected["remaining"] = (left - (if invalidate { 3 } else { 2 }) * bytes).into();
        assert_eq!(ledger(client), expected);
        if invalidate {
            assert!(reopened.queued().steering.is_empty());
            assert_eq!(
                client
                    .snapshot()
                    .await
                    .unwrap()
                    .recent
                    .iter()
                    .filter(|event| event.change == Change::Steered(CommandId(18)))
                    .count(),
                1
            );
        }
        reopened.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn cancel_before_dispatch_after_durable_preparation() {
    cancel_before_dispatch(true, AtReservation::Cancel).await;
}

#[tokio::test]
async fn cancel_before_dispatch_after_scripted_reservation() {
    cancel_before_dispatch(false, AtReservation::Cancel).await;
}

#[test]
fn queued_stop_wins_over_ready_preparation_before_reserving() {
    use std::sync::mpsc::channel;
    tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let root = fixture();
            let session = open(root.path()).await;
            let client = &session.client;
            let (release, gate) = channel();
            tokio::task::spawn_blocking(move || {
                gate.recv_timeout(Duration::from_secs(10)).unwrap()
            });
            let turn = client.submit(ID, ask()).await.unwrap().turn.unwrap();

            // The only worker runs preparation between this gate and the
            // marker. Keep the owner off the current thread until both the
            // completion and Stop are ready for its next poll.
            let (ready, done) = channel();
            tokio::task::spawn_blocking(move || ready.send(()).unwrap());
            release.send(()).unwrap();
            done.recv_timeout(Duration::from_secs(10)).unwrap();
            DISPATCHES.set(0);
            // Queue the valid Stop at the back of a full channel. Rejecting
            // an earlier stale request must not reopen the send path.
            let mut stale = Vec::new();
            for i in 1..super::STOPS {
                let (reply, rx) = watch::channel(None);
                client
                    .stop
                    .try_send(Admission {
                        id: CommandId(20 + i as u128),
                        command: Command::Stop { turn: TurnId(999) },
                        reply,
                    })
                    .unwrap();
                stale.push(rx);
            }
            let (reply, mut rx) = watch::channel(None);
            client
                .stop
                .try_send(Admission {
                    id: CommandId(20),
                    command: Command::Stop { turn },
                    reply,
                })
                .unwrap();
            let mut feed = client.subscribe(None);
            tokio::time::timeout(Duration::from_secs(10), async {
                let receipt = rx
                    .wait_for(Option::is_some)
                    .await
                    .unwrap()
                    .clone()
                    .unwrap()
                    .unwrap();
                assert_eq!(receipt.turn, Some(turn));
                while feed.next().await.unwrap().unwrap().change != Change::Stopped {}
            })
            .await
            .unwrap();
            let held = client.snapshot().await.unwrap();
            assert_eq!(held.status, Status::Held(turn));
            for rx in stale {
                assert_eq!(*rx.borrow(), Some(Err(Error::Conflict)));
            }
            assert_eq!(client.view.borrow().attempt, 0);
            assert_eq!(DISPATCHES.get(), 0);
            session.shutdown().await.unwrap();
            let reopened = open(root.path()).await;
            assert_eq!(reopened.client.snapshot().await.unwrap(), held);
            reopened.shutdown().await.unwrap();
        });
}

#[tokio::test]
async fn queued_stop_before_dispatch_is_durable() {
    for tools in [false, true] {
        cancel_before_dispatch(tools, AtReservation::Stop).await;
    }
}

#[test]
fn stop_during_guided_reservation_keeps_the_next_steer_pending() {
    tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap()
        .block_on(cancel_before_dispatch(true, AtReservation::Guided));
}

#[tokio::test]
async fn stale_queued_stop_does_not_prevent_dispatch() {
    for tools in [false, true] {
        cancel_before_dispatch(tools, AtReservation::Stale).await;
    }
}

#[derive(Clone, Copy)]
enum AtReservation {
    Cancel,
    Stop,
    Guided,
    Stale,
}

async fn cancel_before_dispatch(tools: bool, action: AtReservation) {
    let root = fixture();
    let state = root.path().join("state");
    let launch = || async {
        if tools {
            open(root.path()).await
        } else {
            Session::scripted_at(state.clone(), ANSWER.into())
                .await
                .unwrap()
        }
    };
    let session = launch().await;
    let id = session.id();
    let client = session.handle();
    DISPATCHES.set(0);
    let stop = match action {
        AtReservation::Cancel => {
            CANCEL_AFTER_RESERVE.set(true);
            None
        }
        AtReservation::Stop | AtReservation::Guided | AtReservation::Stale => {
            let (reply, receiver) = watch::channel(None);
            STOP_AFTER_RESERVE.set(Some((
                session.client.stop.clone(),
                Admission {
                    id: CommandId(19),
                    command: Command::Stop {
                        turn: if matches!(action, AtReservation::Stop | AtReservation::Guided) {
                            TurnId(1)
                        } else {
                            TurnId(999)
                        },
                    },
                    reply,
                },
            )));
            Some(receiver)
        }
    };
    let release = matches!(action, AtReservation::Guided).then(|| {
        let (release, gate) = std::sync::mpsc::channel();
        tokio::task::spawn_blocking(move || gate.recv_timeout(Duration::from_secs(10)).unwrap());
        release
    });
    let receipt = client.submit(ID, ask()).await.unwrap();
    let turn = receipt.turn.unwrap();
    if let Some(release) = release {
        for (id, text) in [(20, "Check the test"), (21, "Check the exit code")] {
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
        release.send(()).unwrap();
    }
    let stop_receipt = if let Some(mut stop) = stop {
        let decision = tokio::time::timeout(Duration::from_secs(10), async {
            stop.wait_for(Option::is_some)
                .await
                .unwrap()
                .clone()
                .unwrap()
        })
        .await
        .expect("queued stop was not admitted");
        if matches!(action, AtReservation::Stale) {
            assert_eq!(decision, Err(Error::Conflict));
            finish(&session.client).await;
            let finished = client.snapshot().await.unwrap();
            assert_eq!(finished.status, Status::Finished(turn));
            assert!(
                !finished
                    .recent
                    .iter()
                    .any(|row| matches!(row.change, Change::NotSent(_)))
            );
            assert_eq!(client.receipt(CommandId(19)).await.unwrap(), None);
            assert_eq!(DISPATCHES.get(), if tools { 2 } else { 1 });
            session.shutdown().await.unwrap();
            let reopened = launch().await;
            assert_eq!(reopened.client.snapshot().await.unwrap(), finished);
            reopened.shutdown().await.unwrap();
            return;
        }
        let decision = decision.unwrap();
        assert_eq!(decision.turn, Some(turn));
        let mut feed = client.subscribe(Some(decision.cursor.clone()));
        tokio::time::timeout(Duration::from_secs(10), async {
            while feed.next().await.unwrap().unwrap().change != Change::Stopped {}
        })
        .await
        .expect("queued stop did not settle");
        Some(decision)
    } else {
        tokio::time::timeout(Duration::from_secs(10), session.cancel.cancelled())
            .await
            .expect("missed the durable reservation");
        None
    };
    session.shutdown().await.unwrap();
    assert_eq!(DISPATCHES.get(), 0);
    let held = client.snapshot().await.unwrap();
    assert_eq!(held.status, Status::Held(turn));
    if stop_receipt.is_some() {
        assert!(
            held.recent
                .iter()
                .any(|row| row.change == Change::StopRequested)
        );
    }
    let [.., unsent, stopped] = held.recent.as_slice() else {
        panic!("missing cancellation events");
    };
    if tools {
        assert!(
            held.recent
                .iter()
                .any(|row| matches!(row.change, Change::Prepared { .. }))
        );
    } else {
        assert!(
            held.recent
                .iter()
                .any(|row| row.change == Change::Reserved(1))
        );
    }
    assert_eq!(unsent.change, Change::NotSent(1));
    if matches!(action, AtReservation::Guided) {
        assert!(
            held.recent
                .iter()
                .any(|row| row.change == Change::Steered(CommandId(20)))
        );
    }
    assert_eq!(stopped.change, Change::Stopped);
    assert_eq!(unsent.revision, stopped.revision);
    assert_eq!((unsent.turn, stopped.turn), (Some(turn), Some(turn)));
    let usage = Session::usage(state.clone(), id).await.unwrap();
    assert_eq!(
        (usage.reservations, usage.missing_reports, usage.reports),
        (1, 1, 0)
    );
    assert_eq!(usage.first_missing, Some(1));
    assert!(usage.outstanding.is_none() && !usage.reconciliation_required);

    let reopened = launch().await;
    let client = &reopened.client;
    assert_eq!(client.snapshot().await.unwrap(), held);
    if matches!(action, AtReservation::Guided) {
        assert_eq!(reopened.queued().steering, [CommandId(21)]);
    }
    if tools {
        assert_eq!(client.view.borrow().turn.attempts, 1);
    }
    assert_eq!(client.submit(ID, ask()).await.unwrap(), receipt);
    assert_eq!(client.snapshot().await.unwrap(), held);
    if let Some(stop_receipt) = stop_receipt {
        assert_eq!(
            client
                .submit(CommandId(19), Command::Stop { turn })
                .await
                .unwrap(),
            stop_receipt
        );
        assert_eq!(client.snapshot().await.unwrap(), held);
    }
    assert_eq!(DISPATCHES.get(), 0);

    let resume = Command::Resume {
        turn,
        expected: held.revision,
    };
    client.submit(CommandId(18), resume).await.unwrap();
    finish(client).await;
    let done = client.snapshot().await.unwrap();
    assert_eq!(done.status, Status::Finished(turn));
    if matches!(action, AtReservation::Guided) {
        let mut events = client.subscribe(None);
        let mut steered = Vec::new();
        loop {
            match events.next().await.unwrap().unwrap().change {
                Change::Steered(id) => steered.push(id),
                Change::Answer { .. } => break,
                _ => {}
            }
        }
        assert_eq!(steered, [CommandId(20), CommandId(21)]);
        assert!(reopened.queued().steering.is_empty());
    }
    assert!(
        done.recent
            .iter()
            .any(|row| row.change == Change::Reserved(2))
    );
    assert_eq!(DISPATCHES.get(), if tools { 2 } else { 1 });
    reopened.shutdown().await.unwrap();
    let usage = Session::usage(state, id).await.unwrap();
    assert_eq!(
        (usage.reservations, usage.missing_reports, usage.reports),
        if tools { (3, 1, 2) } else { (2, 2, 0) }
    );
    assert_eq!(usage.first_missing, Some(1));
}

async fn recover(root: &Path, committed: usize) {
    let session = open(root).await;
    let client = &session.client;
    let recovered = client.snapshot().await.unwrap();
    let recovery_commit = usize::from((1..=6).contains(&committed));
    assert_eq!(
        recovered.revision,
        Revision((committed + recovery_commit) as u64)
    );
    if committed == 0 {
        assert_eq!(recovered.status, Status::Idle);
        assert_eq!(client.receipt(ID).await.unwrap(), None);
        client.submit(ID, ask()).await.unwrap();
    } else {
        let original = client.receipt(ID).await.unwrap().unwrap();
        let turn = original.turn.unwrap();
        assert_eq!(client.submit(ID, ask()).await.unwrap(), original);
        assert_eq!(client.snapshot().await.unwrap(), recovered);
        assert_counts(
            client,
            usize::from(committed >= 2) + usize::from(committed >= 6),
            committed.saturating_sub(3).min(2),
            usize::from(committed == 7),
        );
        let resume = Command::Resume {
            turn,
            expected: recovered.revision,
        };
        match committed {
            2 | 6 => {
                assert_eq!(recovered.status, Status::Uncertain(turn));
                // A cut before dispatch and a lost reply look alike on disk.
                // Attempt 2 must not inherit the first response's usage.
                let view = Session::outstanding(root.join("state"), session.id())
                    .await
                    .unwrap();
                assert_eq!(view.cursor, recovered.cursor);
                let pending = view.outstanding.unwrap();
                assert_eq!(pending.turn, turn);
                assert_eq!(pending.attempt, if committed == 2 { 1 } else { 2 });
                assert_eq!(pending.reserved_at, Revision(committed as u64));
                assert!(pending.reconciliation_required && pending.usage.is_none());
                assert_eq!(
                    client.submit(CommandId(18), resume).await,
                    Err(Error::Conflict)
                );
                assert_eq!(client.snapshot().await.unwrap(), recovered);
            }
            7 => assert_eq!(recovered.status, Status::Finished(turn)),
            _ => {
                assert_eq!(recovered.status, Status::Held(turn));
                let receipt = client.submit(CommandId(18), resume.clone()).await.unwrap();
                assert_eq!(client.submit(CommandId(18), resume).await.unwrap(), receipt);
            }
        }
    }
    if !matches!(committed, 2 | 6 | 7) {
        finish(client).await;
        assert_counts(client, 2, 2, 1);
    }
    let expected = client.snapshot().await.unwrap();
    session.shutdown().await.unwrap();
    let again = open(root).await;
    assert_eq!(again.client.snapshot().await.unwrap(), expected);
    again.shutdown().await.unwrap();
    fs::File::create_new(root.join("recovered")).unwrap();
}

async fn replace_after_restart(root: &Path) {
    let session = open(root).await;
    let state = root.join("state");
    let id = session.id();
    let view = Session::outstanding(state.clone(), id).await.unwrap();
    let pending = view.outstanding.unwrap();
    let replacement = Command::ReplaceUncertain {
        turn: pending.turn,
        attempt: pending.attempt,
        expected: view.revision,
    };
    let command = CommandId(19);
    let receipt = session
        .client
        .submit(command, replacement.clone())
        .await
        .unwrap();
    finish(&session.client).await;
    assert_counts(&session.client, 3, 2, 1);
    session.shutdown().await.unwrap();

    let again = open(root).await;
    let before = again.client.snapshot().await.unwrap();
    assert_eq!(before.status, Status::Finished(pending.turn));
    assert_eq!(
        again
            .client
            .submit(command, replacement.clone())
            .await
            .unwrap(),
        receipt
    );
    assert_eq!(
        again.client.submit(CommandId(20), replacement).await,
        Err(Error::Conflict)
    );
    assert_eq!(again.client.snapshot().await.unwrap(), before);
    again.shutdown().await.unwrap();
    let usage = Session::usage(state.clone(), id).await.unwrap();
    assert_eq!((usage.reservations, usage.reports), (3, 2));
    assert_eq!(usage.first_missing, Some(pending.attempt));
    assert!(usage.outstanding.is_none() && usage.reconciliation_required);
    assert_eq!(
        Session::verify(state, id).await.unwrap().cursor,
        before.cursor
    );
}

#[tokio::test]
async fn recorded_restart_matrix() {
    if let Some(root) = env::var_os("KAJI_MATRIX_ROOT") {
        let root = Path::new(&root);
        if env::var_os("KAJI_MATRIX_REPLACE").is_some() {
            replace_after_restart(root).await;
            return;
        }
        if let Ok(count) = env::var("KAJI_MATRIX_COMMITTED") {
            recover(root, count.parse().unwrap()).await;
            return;
        }
        let session = open(root).await;
        session.client.submit(ID, ask()).await.unwrap();
        finish(&session.client).await;
        panic!("missed commit cut");
    }
    for sequence in 1usize..=7 {
        for side in ["before", "after"] {
            let dir = fixture();
            let root = dir.path();
            let effects = root.join("effects");
            fs::File::create_new(&effects).unwrap();
            let child = || {
                let mut process = std::process::Command::new(env::current_exe().unwrap());
                process
                    .env_clear()
                    .env("KAJI_MATRIX_ROOT", root)
                    .args([
                        "--exact",
                        "driver::restart_tests::recorded_restart_matrix",
                        "--nocapture",
                    ])
                    .stdout(std::process::Stdio::null());
                process
            };
            let cut = format!("{side}-{sequence}");
            let status = child().env("KAJI_TEST_CUT", &cut).status().unwrap();
            assert_eq!(status.code(), Some(71), "{cut}");
            // Dispatch happens before committing its result. A crash on
            // either side of that commit has the same external prefix.
            let prefix = match sequence {
                1 | 2 => "",
                3 => "send-1\n",
                4 => "send-1\nbranch\n",
                5 | 6 => "send-1\nbranch\ntest\n",
                _ => "send-1\nbranch\ntest\nsend-2\n",
            };
            assert_eq!(fs::read_to_string(&effects).unwrap(), prefix, "{cut}");
            let committed = sequence - usize::from(side == "before");
            let status = child()
                .env("KAJI_MATRIX_COMMITTED", committed.to_string())
                .status()
                .unwrap();
            assert!(status.success(), "{cut}");
            assert!(root.join("recovered").is_file(), "{cut}");
            let suffix = match committed {
                0 | 1 => "send-1\nbranch\ntest\nsend-2\n",
                3 => "branch\ntest\nsend-2\n",
                4 => "test\nsend-2\n",
                5 => "send-2\n",
                _ => "",
            };
            assert_eq!(
                fs::read_to_string(&effects).unwrap(),
                format!("{prefix}{suffix}"),
                "{cut}"
            );
            // Recovery alone sent nothing. A separate operator decision
            // may start a fresh attempt without repeating either saved read.
            if matches!(committed, 2 | 6) {
                let status = child().env("KAJI_MATRIX_REPLACE", "1").status().unwrap();
                assert!(status.success(), "{cut}");
                let fresh = if committed == 2 {
                    "send-2\nbranch\ntest\n"
                } else {
                    ""
                };
                assert_eq!(
                    fs::read_to_string(&effects).unwrap(),
                    format!("{prefix}{fresh}send-3\n"),
                    "{cut}"
                );
            }
        }
    }
}

#[cfg(feature = "deepseek")]
#[tokio::test]
async fn response_binding_survives_commit_without_acknowledgement() {
    use crate::actions::{Inspector, Repository};

    const DIGEST: [u8; 32] = [0x71; 32];

    struct BindingModel;
    impl crate::model::Model for BindingModel {
        fn run(&self, mut request: Request) -> crate::model::Running<'_> {
            Box::pin(async move {
                trace("response-seen");
                request.bind_response(DIGEST).await?;
                trace("binding-acknowledged");
                std::future::pending().await
            })
        }
    }

    async fn launch(root: &Path) -> (Session, Snapshot) {
        let profile = Profile::new(
            Arc::new(Repository(Mutex::new(Inspector::simulated()))),
            Arc::new(BindingModel),
        )
        .resolve()
        .unwrap();
        let (writer, mut journal) = Writer::open(root.join("state"), "response-binding".into())
            .await
            .unwrap();
        let previous = journal.snapshot();
        if journal.needs_hold() {
            writer
                .append(&mut journal, Mutation::Recover)
                .await
                .unwrap();
        }
        let owner = Session::launch(profile, journal.clone(), Some((writer, journal)))
            .await
            .unwrap();
        (owner, previous)
    }

    if let Some(root) = env::var_os("KAJI_MATRIX_ROOT") {
        let (session, _) = launch(Path::new(&root)).await;
        session.client.submit(ID, ask()).await.unwrap();
        // The writer exits the process before the adapter receives an ack.
        tokio::time::sleep(Duration::from_secs(10)).await;
        panic!("missed response binding cut");
    }

    for (side, bound) in [("before", false), ("after", true)] {
        let dir = fixture();
        let root = dir.path();
        let effects = root.join("effects");
        fs::File::create_new(&effects).unwrap();
        let status = std::process::Command::new(env::current_exe().unwrap())
            .env_clear()
            .env("KAJI_MATRIX_ROOT", root)
            .env("KAJI_TEST_CUT", format!("{side}-3"))
            .args([
                "--exact",
                "driver::restart_tests::response_binding_survives_commit_without_acknowledgement",
                "--nocapture",
            ])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(71), "{side}");
        assert_eq!(
            fs::read_to_string(&effects).unwrap(),
            "send-1\nresponse-seen\n"
        );

        let (session, previous) = launch(root).await;
        let client = &session.client;
        let id = session.id();
        let state = root.join("state");
        let receipt = client.receipt(ID).await.unwrap().unwrap();
        let turn = receipt.turn.unwrap();
        assert_eq!(previous.status, Status::Running(turn));
        assert_eq!(previous.revision, Revision(if bound { 3 } else { 2 }));
        let recovered = client.snapshot().await.unwrap();
        assert_eq!(recovered.status, Status::Uncertain(turn));
        assert_eq!(recovered.revision, Revision(previous.revision.0 + 1));
        assert_eq!(client.submit(ID, ask()).await.unwrap(), receipt);
        assert_eq!(
            client
                .submit(
                    CommandId(18),
                    Command::Resume {
                        turn,
                        expected: recovered.revision
                    }
                )
                .await,
            Err(Error::Conflict)
        );
        assert_eq!(client.snapshot().await.unwrap(), recovered);
        let pending = Session::outstanding(state.clone(), id)
            .await
            .unwrap()
            .outstanding
            .unwrap();
        assert_eq!(
            (pending.turn, pending.attempt, pending.reserved_at),
            (turn, 1, Revision(2))
        );
        assert_eq!(pending.response_digest, bound.then_some(DIGEST));
        assert!(pending.usage.is_none() && pending.reconciliation_required);
        session.shutdown().await.unwrap();
        let verified = Session::verify(state.clone(), id).await.unwrap();
        assert_eq!(verified.cursor, recovered.cursor);
        assert_eq!(verified.events, if bound { 5 } else { 4 });
        assert_eq!(verified.commands, 1);
        let (again, reopened) = launch(root).await;
        assert_eq!(reopened, recovered);
        again.shutdown().await.unwrap();
        assert_eq!(Session::verify(state, id).await.unwrap(), verified);
        assert_eq!(
            fs::read_to_string(&effects).unwrap(),
            "send-1\nresponse-seen\n"
        );
    }
}
