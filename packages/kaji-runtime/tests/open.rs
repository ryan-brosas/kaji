//! A downstream client using only the public session interface.
#![cfg(all(feature = "local", target_os = "linux"))]
use kaji_runtime::session::*;
use std::{
    fs,
    future::{Future, poll_fn},
    path::Path,
    pin::pin,
    task::Poll,
    time::Duration,
};

const ASK: CommandId = CommandId(1);
const STOP: CommandId = CommandId(2);
const RESUME: CommandId = CommandId(3);

fn ask() -> Command {
    Command::Ask {
        text: "Which line exits?".into(),
    }
}

fn fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("main.rs"), "// test\nexit(2);\n").unwrap();
    fs::write(root.join("other.rs"), "unrelated").unwrap();
    temp
}

fn options(dir: &Path, target: Target) -> OpenOptions {
    let script = [
        ("", vec![("search", "grep", r#"{"query":"exit(2)"}"#)]),
        (
            "",
            vec![("excerpt", "read", r#"{"handle":"$last","count":1}"#)],
        ),
        ("Line two.", vec![]),
    ];
    let responses = script
        .into_iter()
        .map(|(text, calls)| Response {
            text: text.into(),
            calls: calls
                .into_iter()
                .map(|(id, name, args)| (id.into(), name.into(), args.into()))
                .collect(),
            usage: Some((12, 4)),
            interrupted: false,
        })
        .collect();
    OpenOptions {
        root: dir.join("repo"),
        state_dir: dir.join("state"),
        allowed: vec!["main.rs".into()],
        allow_directories: true,
        profile: ModelProfile::Recorded(responses),
        target,
        pause_after_tool: false,
    }
}

async fn next(events: &mut impl Feed<Committed>) -> Committed {
    tokio::time::timeout(Duration::from_secs(10), events.next())
        .await
        .expect("session made no progress")
        .unwrap()
        .unwrap()
}

#[cfg(all(feature = "deepseek", feature = "guest"))]
#[tokio::test]
async fn opening_a_native_guest_profile_keeps_the_recorded_owner_active() {
    let direct_dir = fixture();
    let direct = Session::open(options(direct_dir.path(), Target::New))
        .await
        .unwrap();
    let direct_composition =
        "writer=sqlite workspace=repository model=recorded tools=find,grep,read";
    assert_eq!(direct.composition(), direct_composition);

    let guest_dir = fixture();
    let mut config = options(guest_dir.path(), Target::New);
    config.profile = ModelProfile::DeepSeek(DeepSeekOptions {
        revision: "deepseek-fixture-20260228".into(),
        account: "test-account".into(),
        max_cost_microusd: 100,
        request_bound_microusd: 40,
        guest: true,
        approved_non_thinking_tools: true,
        revocation: Default::default(),
    });
    let guest = Session::open(config).await.unwrap();
    assert_eq!(
        guest.composition(),
        "writer=sqlite workspace=repository model=deepseek tools=fabric_exec"
    );
    assert_eq!(direct.composition(), direct_composition);

    let client = direct.handle();
    let mut events = client.subscribe(None);
    client.submit(ASK, ask()).await.unwrap();
    loop {
        match next(&mut events).await.change {
            Change::Answer { text, .. } => {
                assert_eq!(text, "Line two.");
                break;
            }
            change @ (Change::Failed { .. } | Change::ReconciliationRequired) => {
                panic!("{change:?}")
            }
            _ => {}
        }
    }
    direct.shutdown().await.unwrap();
    guest.shutdown().await.unwrap();
}

#[tokio::test]
async fn paused_owner_recovers_an_unacknowledged_ask_and_resumes_exactly_once() {
    let temp = fixture();
    let dir = temp.path();
    let mut config = options(dir, Target::New);
    config.pause_after_tool = true;
    let owner = Session::open(config).await.unwrap();
    assert_eq!(
        owner.composition(),
        "writer=sqlite workspace=repository model=recorded tools=find,grep,read"
    );
    let id = owner.id();
    let client = owner.handle();
    let mut events = client.subscribe(None);
    let mut slow = client.subscribe(None);
    // Drop the caller after enqueueing but before this single-threaded
    // runtime can poll the owner. Recover the receipt by identity below.
    {
        let mut submit = pin!(client.submit(ASK, ask()));
        poll_fn(|cx| {
            assert!(submit.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
    }
    let admitted = next(&mut events).await;
    assert_eq!(admitted.change, Change::Accepted(ASK));
    let receipt = client.receipt(ASK).await.unwrap().unwrap();
    assert_eq!(receipt.cursor, admitted.cursor);
    let turn = receipt.turn.unwrap();
    assert_eq!(client.submit(ASK, ask()).await, Ok(receipt.clone()));
    assert_eq!(
        client
            .submit(
                ASK,
                Command::Ask {
                    text: "Which line exits? ".into()
                }
            )
            .await,
        Err(Error::Conflict)
    );
    loop {
        match next(&mut events).await.change {
            Change::ToolSettled { .. } => break,
            change @ (Change::Answer { .. }
            | Change::Failed { .. }
            | Change::ReconciliationRequired) => panic!("{change:?}"),
            _ => {}
        }
    }
    let paused = Session::inspect(dir.join("state"), id).await.unwrap();
    assert_eq!(paused.status, Status::Running(turn));
    assert_eq!(paused, client.snapshot().await.unwrap());
    client.submit(STOP, Command::Stop { turn }).await.unwrap();
    while next(&mut events).await.change != Change::Stopped {}
    let held = client.snapshot().await.unwrap();
    assert_eq!(held.status, Status::Held(turn));
    owner.shutdown().await.unwrap();
    for expected in &held.recent {
        assert_eq!(&next(&mut slow).await, expected);
    }
    assert!(slow.next().await.unwrap().is_none());
    assert_eq!(Session::inspect(dir.join("state"), id).await.unwrap(), held);

    let owner = Session::open(options(dir, Target::Existing(id)))
        .await
        .unwrap();
    let client = owner.handle();
    assert_eq!(client.receipt(ASK).await.unwrap(), Some(receipt));
    assert_eq!(client.receipt(RESUME).await.unwrap(), None);
    let mut events = client.subscribe(Some(held.cursor));
    let resume = Command::Resume {
        turn,
        expected: held.revision,
    };
    let receipt = client.submit(RESUME, resume.clone()).await.unwrap();
    let first = next(&mut events).await;
    assert_eq!(first.change, Change::Accepted(RESUME));
    let mut reconnect = client.subscribe(Some(first.cursor));
    let second = next(&mut reconnect).await;
    assert_eq!(second.change, Change::Resumed(RESUME));
    assert_eq!(first.revision, second.revision);
    assert_eq!(receipt.cursor, second.cursor);
    loop {
        match next(&mut reconnect).await.change {
            Change::Answer { .. } => break,
            change @ (Change::Failed { .. } | Change::ReconciliationRequired) => {
                panic!("{change:?}")
            }
            _ => {}
        }
    }
    let done = client.snapshot().await.unwrap();
    assert_eq!(done.status, Status::Finished(turn));
    assert_eq!(client.submit(RESUME, resume).await, Ok(receipt));
    let count = |f: fn(&Change) -> bool| done.recent.iter().filter(|e| f(&e.change)).count();
    assert_eq!(count(|c| matches!(c, Change::Reserved(_))), 3);
    assert_eq!(count(|c| matches!(c, Change::ToolSettled { .. })), 2);
    assert_eq!(count(|c| matches!(c, Change::Answer { .. })), 1);
    assert_eq!(
        count(|c| matches!(
            c,
            Change::Source {
                first: 2,
                last: 2,
                ..
            }
        )),
        1
    );
    owner.shutdown().await.unwrap();

    let reopened = Session::open(options(dir, Target::Existing(id)))
        .await
        .unwrap();
    assert_eq!(reopened.handle().snapshot().await.unwrap(), done);
    reopened.shutdown().await.unwrap();
    assert_eq!(Session::inspect(dir.join("state"), id).await.unwrap(), done);
}

#[tokio::test]
async fn late_usage_requires_the_original_grants_and_an_exclusive_writer() {
    let temp = fixture();
    let dir = temp.path();
    let lost = |target| {
        let mut config = options(dir, target);
        let ModelProfile::Recorded(mut responses) = config.profile else {
            unreachable!()
        };
        responses[0].interrupted = true;
        responses[0].usage = None;
        config.profile = ModelProfile::Recorded(responses);
        config
    };
    let owner = Session::open(lost(Target::New)).await.unwrap();
    let id = owner.id();
    let existing = Target::Existing(id);
    let client = owner.handle();
    let mut events = client.subscribe(None);
    client.submit(ASK, ask()).await.unwrap();
    while next(&mut events).await.change != Change::ReconciliationRequired {}
    let before = client.snapshot().await.unwrap();
    let state = dir.join("state");
    let attempt = Session::outstanding(state.clone(), id)
        .await
        .unwrap()
        .outstanding
        .unwrap();
    let request = CommandId(80);
    let report = ReviewedUsage {
        turn: attempt.turn,
        attempt: attempt.attempt,
        reserved_cursor: attempt.reserved_cursor,
        report_digest: "c".repeat(64),
        input: 8,
        output: 2,
        cache: None,
    };
    assert_eq!(
        Session::record_usage(lost(existing), request, report.clone()).await,
        Err(Error::Busy)
    );
    owner.shutdown().await.unwrap();
    let mut changed = lost(existing);
    changed.allowed.push("other.rs".into());
    assert_eq!(
        Session::record_usage(changed, request, report.clone()).await,
        Err(Error::Denied)
    );
    assert_eq!(Session::inspect(state.clone(), id).await.unwrap(), before);
    let receipt = Session::record_usage(lost(existing), request, report)
        .await
        .unwrap();
    let (after, execution) = Session::reconnect(state, id).await.unwrap();
    assert_eq!(after.status, before.status);
    assert_eq!(after.cursor, receipt.cursor);
    assert_eq!(execution.unwrap().command, ASK);
}

#[tokio::test]
async fn writer_is_exclusive_and_inspection_requires_the_original_session_id() {
    let temp = fixture();
    let dir = temp.path();
    let mut second = options(dir, Target::New);
    second.state_dir = dir.join("other");
    let a = Session::open(options(dir, Target::New)).await.unwrap();
    let b = Session::open(second).await.unwrap();
    let (id, wrong) = (a.id(), b.id());
    assert_ne!(id, wrong);
    let snapshot = a.handle().snapshot().await.unwrap();
    let mut foreign = b.handle().subscribe(Some(snapshot.cursor.clone()));
    assert_eq!(foreign.next().await, Err(Error::ExpiredCursor));
    assert!(matches!(
        Session::open(options(dir, Target::Existing(id))).await,
        Err(Error::Busy)
    ));
    assert_eq!(
        Session::inspect(dir.join("state"), wrong).await,
        Err(Error::Denied)
    );
    assert_eq!(
        Session::inspect(dir.join("state"), id).await.unwrap(),
        snapshot
    );
    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
    assert!(matches!(
        Session::open(options(dir, Target::Existing(wrong))).await,
        Err(Error::Denied)
    ));
    assert!(matches!(
        Session::open(options(dir, Target::New)).await,
        Err(Error::Conflict)
    ));
    assert_eq!(
        Session::inspect(dir.join("state"), id).await.unwrap(),
        snapshot
    );
}

#[tokio::test]
async fn checkout_state_changed_grants_and_changed_recordings_are_denied() {
    let temp = fixture();
    let dir = temp.path();
    let mut unsafe_state = options(dir, Target::New);
    unsafe_state.state_dir = unsafe_state.root.join("state");
    assert!(matches!(
        Session::open(unsafe_state).await,
        Err(Error::Denied)
    ));
    assert!(!dir.join("repo/state").exists());

    let session = Session::open(options(dir, Target::New)).await.unwrap();
    let target = Target::Existing(session.id());
    session.shutdown().await.unwrap();
    let mut grants = options(dir, target);
    grants.allowed.push("other.rs".into());
    let mut profile = options(dir, target);
    profile.profile = ModelProfile::Recorded(Vec::new());
    let mut paused = options(dir, target);
    paused.pause_after_tool = true;
    for rejected in [grants, profile, paused] {
        assert!(matches!(Session::open(rejected).await, Err(Error::Denied)));
    }
    let reopened = Session::open(options(dir, target)).await.unwrap();
    assert_eq!(
        reopened.handle().snapshot().await.unwrap().status,
        Status::Idle
    );
    reopened.shutdown().await.unwrap();
}

#[cfg(not(feature = "guest"))]
#[tokio::test]
async fn unsupported_guest_recording_is_rejected_before_creating_state() {
    let temp = fixture();
    let mut config = options(temp.path(), Target::New);
    config.profile = ModelProfile::Recorded(vec![Response {
        text: String::new(),
        calls: vec![(
            "program".into(),
            "fabric_exec".into(),
            r#"{"source":"{ Ok(1) }"}"#.into(),
        )],
        usage: None,
        interrupted: false,
    }]);
    assert!(matches!(Session::open(config).await, Err(Error::Denied)));
    assert!(!temp.path().join("state").exists());
}

#[tokio::test]
async fn drill_pause_is_disarmed_by_stop_on_the_same_owner() {
    let temp = fixture();
    let mut config = options(temp.path(), Target::New);
    config.pause_after_tool = true;
    let owner = Session::open(config).await.unwrap();
    let client = owner.handle();
    let mut feed = client.subscribe(None);
    let turn = client.submit(ASK, ask()).await.unwrap().turn.unwrap();
    while !matches!(next(&mut feed).await.change, Change::ToolSettled { .. }) {}
    // Queue traffic can push the settlement out of the recent events.
    // Only a stop should release the pause, even after the snapshot rolls over.
    for id in 10..30 {
        let command = CommandId(id);
        let input = Command::FollowUp {
            text: "later".into(),
        };
        let expected = client.submit(command, input).await.unwrap().revision;
        let withdraw = Command::Withdraw { command, expected };
        client.submit(CommandId(id + 100), withdraw).await.unwrap();
    }
    assert!(
        client
            .snapshot()
            .await
            .unwrap()
            .recent
            .iter()
            .all(|e| matches!(e.change, Change::Accepted(_) | Change::Withdrawn(_)))
    );
    client.submit(STOP, Command::Stop { turn }).await.unwrap();
    while next(&mut feed).await.change != Change::Stopped {}
    let expected = client.snapshot().await.unwrap().revision;
    client
        .submit(RESUME, Command::Resume { turn, expected })
        .await
        .unwrap();
    loop {
        match next(&mut feed).await.change {
            Change::Answer { text, .. } => {
                assert_eq!(text, "Line two.");
                break;
            }
            change @ (Change::Failed { .. } | Change::ReconciliationRequired) => {
                panic!("{change:?}")
            }
            _ => {}
        }
    }
    assert_eq!(
        client.snapshot().await.unwrap().status,
        Status::Finished(turn)
    );
    owner.shutdown().await.unwrap();
}

#[tokio::test]
async fn grant_kinds_must_survive_recovery_without_widening() {
    for present in [true, false] {
        let temp = fixture();
        let dir = temp.path();
        let path = dir.join("repo/main.rs");
        if !present {
            fs::rename(&path, dir.join("original")).unwrap();
        }
        let owner = Session::open(options(dir, Target::New)).await.unwrap();
        let target = Target::Existing(owner.id());
        owner.shutdown().await.unwrap();
        if present {
            fs::rename(&path, dir.join("old")).unwrap();
        }
        fs::create_dir(&path).unwrap();
        fs::write(path.join("unexpected.rs"), "private").unwrap();
        assert!(matches!(
            Session::open(options(dir, target)).await,
            Err(Error::Denied)
        ));
    }
}

#[tokio::test]
async fn reopening_the_same_directory_grant_is_allowed_but_a_file_substitute_is_not() {
    let temp = fixture();
    let dir = temp.path();
    let path = dir.join("repo/main.rs");
    let saved = dir.join("file");
    fs::rename(&path, &saved).unwrap();
    fs::create_dir(&path).unwrap();
    let session = Session::open(options(dir, Target::New)).await.unwrap();
    let target = Target::Existing(session.id());
    session.shutdown().await.unwrap();
    Session::open(options(dir, target))
        .await
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    fs::rename(&path, dir.join("old")).unwrap();
    fs::rename(saved, &path).unwrap();
    assert!(matches!(
        Session::open(options(dir, target)).await,
        Err(Error::Denied)
    ));
}

#[tokio::test]
async fn replacement_root_with_the_same_paths_is_not_the_original_workspace() {
    let temp = fixture();
    let dir = temp.path();
    let session = Session::open(options(dir, Target::New)).await.unwrap();
    let target = Target::Existing(session.id());
    session.shutdown().await.unwrap();
    fs::rename(dir.join("repo"), dir.join("original")).unwrap();
    fs::create_dir(dir.join("repo")).unwrap();
    fs::copy(dir.join("original/main.rs"), dir.join("repo/main.rs")).unwrap();
    assert!(matches!(
        Session::open(options(dir, target)).await,
        Err(Error::Denied)
    ));
}

#[tokio::test]
async fn even_an_empty_private_checkout_cannot_be_its_own_state_directory() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = options(temp.path(), Target::New);
    config.root = temp.path().to_path_buf();
    config.state_dir = config.root.clone();
    assert!(matches!(Session::open(config).await, Err(Error::Denied)));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}
