use super::scripted;

use kaji_runtime::session::{
    Change, Command, CommandId, Committed, Feed, OpenOptions, Session, SessionHandle, SessionId,
    Status, Target,
};
use std::{path::Path, time::Duration};

async fn wait(feed: &mut impl Feed<Committed>, ready: impl Fn(&Change) -> bool) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let event = feed.next().await.unwrap().expect("session feed closed");
            if ready(&event.change) {
                return;
            }
            match event.change {
                Change::Failed { code } => panic!("session failed: {code}"),
                Change::ReconciliationRequired => panic!("session requires reconciliation"),
                Change::Answer { .. } | Change::Stopped => panic!("unexpected terminal event"),
                _ => {}
            }
        }
    })
    .await
    .expect("session did not reach the expected event");
}

pub(super) fn options(root: &Path, state: &Path, mode: &str, target: Target) -> OpenOptions {
    let guest = match mode {
        "direct" => false,
        "guest" => true,
        _ => panic!("unsupported mode: {mode}"),
    };
    OpenOptions {
        root: root.to_owned(),
        allowed: vec!["src/main.rs".into(), "tests/cli.rs".into()],
        allow_directories: false,
        state_dir: state.to_owned(),
        target,
        profile: scripted::recording(super::QUESTION, guest).unwrap(),
        pause_after_tool: false,
    }
}

pub(super) async fn run(root: &Path, state: &Path, mode: &str, interrupt: bool) -> SessionId {
    let mut start = options(root, state, mode, Target::New);
    start.pause_after_tool = interrupt;
    let mut owner = Session::open(start).await.unwrap();
    let id = owner.id();
    let mut client = owner.handle();
    let mut feed = client.subscribe(None);
    let turn = client
        .submit(
            CommandId(1),
            Command::Ask {
                text: super::QUESTION.into(),
            },
        )
        .await
        .unwrap()
        .turn
        .unwrap();

    if interrupt {
        wait(&mut feed, |change| {
            matches!(
                change,
                Change::GuestSettled { .. } | Change::ToolSettled { .. }
            )
        })
        .await;
        client
            .submit(CommandId(2), Command::Stop { turn })
            .await
            .unwrap();
        wait(&mut feed, |change| matches!(change, Change::Stopped)).await;
        let held = client.snapshot().await.unwrap();
        assert_eq!(held.status, Status::Held(turn));
        owner.shutdown().await.unwrap();
        assert_eq!(Session::inspect(state.to_owned(), id).await.unwrap(), held);

        owner = Session::open(options(root, state, mode, Target::Existing(id)))
            .await
            .unwrap();
        assert_eq!(owner.id(), id);
        client = owner.handle();
        assert_eq!(client.snapshot().await.unwrap(), held);
        feed = client.subscribe(Some(held.cursor.clone()));
        client
            .submit(
                CommandId(3),
                Command::Resume {
                    turn,
                    expected: held.revision,
                },
            )
            .await
            .unwrap();
    }
    wait(&mut feed, |change| matches!(change, Change::Answer { .. })).await;
    assert_eq!(
        client.snapshot().await.unwrap().status,
        Status::Finished(turn)
    );
    owner.shutdown().await.unwrap();
    id
}
