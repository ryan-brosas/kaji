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

#[tokio::test]
async fn stop_uses_reserved_capacity() {
    let session = Session::scripted("answer".into()).await.unwrap();
    let client = session.client.clone();
    // On a current-thread runtime the owner cannot poll until we yield.
    let mut replies = Vec::new();
    for i in 0..ADMISSIONS {
        let (reply, rx) = watch::channel(None);
        client
            .commands
            .try_send(Admission {
                id: CommandId(i as u128),
                command: ask(),
                reply,
            })
            .unwrap();
        replies.push(rx);
    }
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
    let mut profile = Profile::new(workspace, Arc::new(Scripted("answer".into())));
    profile.writer = |_| Err(crate::scope::ActivationError::Failed("writer"));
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
