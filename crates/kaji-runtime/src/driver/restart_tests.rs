//! Crash the actual recorded owner on both sides of every SQLite commit.
use super::*;
use crate::session::{Change, Response, Revision, Status};
use std::{env, fs, io::Write, path::Path, time::Duration};

const ID: CommandId = CommandId(17);
const ANSWER: &str = "The wildcard match arm in src/main.rs exits with 2. tests/cli.rs covers it in rejects_extra_arguments.";
const PATHS: [&str; 2] = ["src/main.rs", "tests/cli.rs"];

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

#[tokio::test]
async fn recorded_restart_matrix() {
    if let Some(root) = env::var_os("KAJI_MATRIX_ROOT") {
        let root = Path::new(&root);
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
        }
    }
}
