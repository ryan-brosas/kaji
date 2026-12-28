//! Public host projections of repeated deliveries from a recovered session.
#![cfg(all(feature = "local", target_os = "linux"))]

use kaji_runtime::session::*;
use serde_json::json;
use std::{path::PathBuf, time::Duration};

const QUESTION: &str = "PRIVATE_SOURCE_QUESTION";
const ANSWER: &str = "PRIVATE_SOURCE_ANSWER";

async fn through_answer(feed: &mut impl Feed<Committed>) -> Vec<Committed> {
    let mut events = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(15), feed.next())
            .await
            .expect("session made no progress")
            .unwrap()
            .unwrap();
        let finished = matches!(&event.change, Change::Answer { .. });
        assert!(
            !matches!(
                &event.change,
                Change::Failed { .. } | Change::ReconciliationRequired
            ),
            "{event:?}"
        );
        events.push(event);
        if finished {
            return events;
        }
    }
}

struct Fixture {
    package: InspectorPackage,
    state: PathBuf,
    source: SessionId,
    observed: Vec<Cursor>,
    before: Snapshot,
    verified: Verification,
    _temp: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().join("source-state");
        let owner = Session::scripted_at(state.clone(), ANSWER.into())
            .await
            .unwrap();
        let source = owner.id();
        let client = owner.handle();
        let mut feed = client.subscribe(None);
        client
            .submit(
                CommandId(1),
                Command::Ask {
                    text: QUESTION.into(),
                },
            )
            .await
            .unwrap();
        let first = through_answer(&mut feed).await;
        owner.shutdown().await.unwrap();
        let before = Session::inspect(state.clone(), source).await.unwrap();
        let verified = Session::verify(state.clone(), source).await.unwrap();

        let owner = Session::scripted_at(state.clone(), ANSWER.into())
            .await
            .unwrap();
        let client = owner.handle();
        let second = through_answer(&mut client.subscribe(None)).await;
        let third = through_answer(&mut client.subscribe(None)).await;
        owner.shutdown().await.unwrap();

        let find = |events: &[Committed], predicate: fn(&Change) -> bool| {
            events
                .iter()
                .find(|event| predicate(&event.change))
                .unwrap()
                .cursor
                .clone()
        };
        let accepted = |change: &Change| matches!(change, Change::Accepted(CommandId(1)));
        let reserved = |change: &Change| matches!(change, Change::Reserved(_));
        let answer = |change: &Change| matches!(change, Change::Answer { .. });
        let observed = vec![
            find(&first, answer),
            find(&first, accepted),
            find(&first, reserved),
            find(&second, accepted),
            find(&second, answer),
            find(&third, accepted),
        ];
        let mut package = InspectorPackage::default();
        package
            .install(state.clone(), source, observed.clone(), |_| Ok(()))
            .await
            .unwrap();
        Self {
            package,
            state,
            source,
            observed,
            before,
            verified,
            _temp: temp,
        }
    }
}

#[tokio::test]
async fn report_expands_reordered_deliveries_as_exact_public_json() {
    let f = Fixture::new().await;
    let grant = f.package.grant().unwrap();
    let report: &InspectorReport = grant.report().unwrap();
    assert_eq!(report.trace, grant.trace().unwrap());
    assert_eq!(
        serde_json::to_value(report).unwrap(),
        json!({"trace":report.trace,"repeated":[1,2],"total":2,"truncated":false})
    );

    let answer: InspectorEvent<'_> = grant.expand(&report.trace, 1).await.unwrap();
    assert_eq!(
        serde_json::to_value(&answer).unwrap(),
        json!({"trace":report.trace,"first":1,"observations":[1,5],"kind":"answer"})
    );

    let accepted = grant.expand(&report.trace, 2).await.unwrap();
    assert_eq!(
        serde_json::to_value(&accepted).unwrap(),
        json!({"trace":report.trace,"first":2,"observations":[2,4,6],"kind":"accepted"})
    );
}

#[tokio::test]
async fn host_views_exclude_private_session_identifiers_and_text() {
    let f = Fixture::new().await;
    let grant = f.package.grant().unwrap();
    let report = grant.report().unwrap();
    let answer = grant.expand(&report.trace, 1).await.unwrap();
    let accepted = grant.expand(&report.trace, 2).await.unwrap();
    for public in [
        serde_json::to_string(report).unwrap(),
        serde_json::to_string(&answer).unwrap(),
        serde_json::to_string(&accepted).unwrap(),
    ] {
        assert!(!public.contains(QUESTION));
        assert!(!public.contains(ANSWER));
        assert!(!public.contains(&f.source.to_string()));
        assert!(!public.contains(f.state.to_str().unwrap()));
        for cursor in &f.observed {
            assert!(!public.contains(cursor.as_str()));
        }
    }
}

#[tokio::test]
async fn expansion_rejects_a_different_trace() {
    let f = Fixture::new().await;
    let grant = f.package.grant().unwrap();
    let report = grant.report().unwrap();
    let mut wrong = report.trace.clone();
    wrong.replace_range(..1, if wrong.starts_with('0') { "1" } else { "0" });
    assert!(matches!(grant.expand(&wrong, 1).await, Err(Error::Denied)));
}

#[tokio::test]
async fn expansion_rejects_non_first_unique_and_invalid_positions() {
    let f = Fixture::new().await;
    let grant = f.package.grant().unwrap();
    let report = grant.report().unwrap();
    // Only positions 1 and 2 are first observations of repeated events.
    for first in [0, 3, 4, 5, 6, 7, usize::MAX] {
        assert!(
            matches!(grant.expand(&report.trace, first).await, Err(Error::Denied)),
            "position {first} must be denied"
        );
    }
}

#[tokio::test]
async fn revocation_after_report_denies_expansion() {
    let f = Fixture::new().await;
    let grant = f.package.grant().unwrap();
    let trace = grant.report().unwrap().trace.clone();
    grant.revoke();
    assert!(matches!(grant.report(), Err(Error::Denied)));
    assert!(matches!(grant.expand(&trace, 1).await, Err(Error::Denied)));
}

#[tokio::test]
async fn reconnect_and_host_reads_leave_the_source_unchanged() {
    let f = Fixture::new().await;
    assert_eq!(f.observed[0], f.observed[4]);
    assert_eq!(f.observed[1], f.observed[3]);
    assert_eq!(f.observed[1], f.observed[5]);
    let grant = f.package.grant().unwrap();
    let report = grant.report().unwrap();
    grant.expand(&report.trace, 1).await.unwrap();
    grant.expand(&report.trace, 2).await.unwrap();
    assert_eq!(f.verified.commands, 1);
    assert_eq!(
        Session::inspect(f.state.clone(), f.source).await.unwrap(),
        f.before
    );
    assert_eq!(
        Session::verify(f.state.clone(), f.source).await.unwrap(),
        f.verified
    );
}
