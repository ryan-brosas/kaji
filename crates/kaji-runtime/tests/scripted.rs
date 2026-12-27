#![cfg(feature = "local")]
use kaji_runtime::session::*;

#[tokio::test]
async fn scripted_turn_publishes_one_answer_and_replays_after_shutdown() {
    let session = Session::scripted("offline".into()).await.unwrap();
    let client = session.handle();
    let other = client.clone();
    let receipt = tokio::spawn(async move {
        other
            .submit(
                CommandId(7),
                Command::Ask {
                    text: "where?".into(),
                },
            )
            .await
    })
    .await
    .unwrap()
    .unwrap();
    let mut feed = client.subscribe(Some(receipt.cursor));
    let event = feed.next().await.unwrap().unwrap();
    assert_eq!(
        event.change,
        Change::Answer {
            text: "offline".into(),
            cites: vec![]
        }
    );
    assert_eq!(
        client.snapshot().await.unwrap().status,
        Status::Finished(receipt.turn.unwrap())
    );
    session.shutdown().await.unwrap();
    assert!(feed.next().await.unwrap().is_none());
    assert_eq!(client.snapshot().await.unwrap().recent.len(), 2);
}
