//! A downstream client auditing committed events delivered across a reconnect.
#![cfg(all(feature = "local", target_os = "linux"))]

use kaji_runtime::session::*;
use std::time::Duration;

async fn next(feed: &mut impl Feed<Committed>) -> Committed {
    tokio::time::timeout(Duration::from_secs(10), feed.next())
        .await
        .expect("session made no progress")
        .unwrap()
        .unwrap()
}

async fn answer(feed: &mut impl Feed<Committed>) -> Committed {
    loop {
        let event = next(feed).await;
        match &event.change {
            Change::Answer { .. } => return event,
            Change::Failed { .. } | Change::ReconciliationRequired => panic!("{event:?}"),
            _ => {}
        }
    }
}

#[tokio::test]
async fn overlapping_subscriptions_report_redeliveries_without_changing_the_session() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let owner = Session::scripted_at(state.clone(), "offline".into())
        .await
        .unwrap();
    let id = owner.id();
    let client = owner.handle();
    let initial = client.snapshot().await.unwrap();
    assert!(matches!(
        Session::deliveries(state.clone(), id, vec![initial.cursor.clone()]).await,
        Err(Error::ExpiredCursor)
    ));
    assert_eq!(Session::inspect(state.clone(), id).await.unwrap(), initial);

    let mut first = client.subscribe(None);
    client
        .submit(
            CommandId(1),
            Command::Ask {
                text: "where?".into(),
            },
        )
        .await
        .unwrap();
    let first_answer = answer(&mut first).await;
    let branch = Command::Branch {
        from: first_answer.cursor.clone(),
        expected: first_answer.revision,
        text: "what next?".into(),
    };
    let receipt = client.submit(CommandId(2), branch.clone()).await.unwrap();
    let accepted = next(&mut first).await;
    assert_eq!(accepted.change, Change::Accepted(CommandId(2)));

    let mut reconnected = client.subscribe(Some(first_answer.cursor.clone()));
    let accepted_again = next(&mut reconnected).await;
    let branched = next(&mut first).await;
    let branched_again = next(&mut reconnected).await;
    assert_eq!(
        branched.change,
        Change::Branched {
            from: first_answer.cursor
        }
    );
    assert_eq!(accepted_again, accepted);
    assert_eq!(branched_again, branched);
    assert_eq!(accepted.revision, branched.revision);
    assert_ne!(accepted.cursor, branched.cursor);
    assert_eq!(receipt.cursor, branched.cursor);
    answer(&mut first).await;
    assert_eq!(client.submit(CommandId(2), branch).await, Ok(receipt));

    let before = Session::inspect(state.clone(), id).await.unwrap();
    let verified = Session::verify(state.clone(), id).await.unwrap();
    assert_eq!(verified.commands, 2);
    assert_eq!(
        before
            .recent
            .iter()
            .filter(|event| matches!(event.change, Change::Reserved(_)))
            .count(),
        2
    );
    let cursors = vec![
        accepted.cursor.clone(),
        accepted_again.cursor,
        branched.cursor,
        branched_again.cursor,
    ];
    let report = Session::deliveries(state.clone(), id, cursors)
        .await
        .unwrap();
    assert_eq!(report.deliveries, 4);
    assert_eq!(report.distinct, 2);
    assert_eq!(report.repeated, vec![1, 3]);

    assert!(matches!(
        Session::deliveries(state.clone(), id, vec![accepted.cursor; 257]).await,
        Err(Error::Denied)
    ));

    assert_eq!(Session::inspect(state.clone(), id).await.unwrap(), before);
    assert_eq!(Session::verify(state, id).await.unwrap(), verified);
    owner.shutdown().await.unwrap();
}
