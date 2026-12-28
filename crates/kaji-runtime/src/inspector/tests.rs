use super::*;
use crate::{
    actions::{Fault, Inspector},
    session::{Command, CommandId, SessionHandle},
};

pub(crate) async fn fixture() -> (InspectorPackage, tempfile::TempDir, SessionId, Cursor) {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("source");
    let owner = Session::scripted_at(state.clone(), "private answer".into())
        .await
        .unwrap();
    let id = owner.id();
    let cursor = owner
        .handle()
        .submit(
            CommandId(1),
            Command::Ask {
                text: "private question".into(),
            },
        )
        .await
        .unwrap()
        .cursor;
    owner.shutdown().await.unwrap();
    let mut package = InspectorPackage::default();
    package
        .install(state, id, vec![cursor.clone(); 2], |_| Ok(()))
        .await
        .unwrap();
    (package, dir, id, cursor)
}

#[tokio::test]
async fn rejecting_each_contribution_keeps_the_previous_handler_and_descriptor() {
    let (mut package, dir, id, cursor) = fixture().await;
    let old = package.grant().unwrap();
    let raw = json!({"trace":old.trace().unwrap()}).to_string();
    for rejected in 1..=if cfg!(feature = "guest") { 3 } else { 2 } {
        let mut calls = 0;
        let result = package
            .install(
                dir.path().join("source"),
                id,
                vec![cursor.clone()],
                |item| {
                    calls += 1;
                    match item {
                        InspectorContribution::Snapshot(report) => {
                            assert!(report.repeated.is_empty())
                        }
                        InspectorContribution::DirectTool(tool) => assert_ne!(tool, old.tool()),
                        #[cfg(feature = "guest")]
                        InspectorContribution::GuestHelp(help) => assert_ne!(help, old.help()),
                    }
                    if calls == rejected {
                        Err(Error::Denied)
                    } else {
                        Ok(())
                    }
                },
            )
            .await;
        assert_eq!(result, Err(Error::Denied));
        assert_eq!(calls, rejected);
        let current = package.grant().unwrap();
        assert_eq!(current.tool(), old.tool());
        #[cfg(feature = "guest")]
        assert_eq!(current.help(), old.help());
        let mut dispatcher = Inspector::simulated();
        dispatcher.grant = Some(current);
        assert_eq!(dispatcher.duplicates(&raw).unwrap().repeated, [1]);
    }
}

#[tokio::test]
async fn replacement_preserves_pins_and_revocation_applies_to_every_clone() {
    let (mut package, dir, id, cursor) = fixture().await;
    let old = package.grant().unwrap();
    let raw = json!({"trace":old.trace().unwrap()}).to_string();
    let mut dispatcher = Inspector::simulated();
    dispatcher.grant = Some(old.clone());
    package
        .install(dir.path().join("source"), id, vec![cursor], |_| Ok(()))
        .await
        .unwrap();
    let new = package.grant().unwrap();
    let replacement = json!({"trace":new.trace().unwrap()}).to_string();
    assert_ne!(raw, replacement);
    assert_eq!(new.read(&raw), Err(Error::Denied));
    assert_eq!(dispatcher.duplicates(&raw).unwrap().total, 1);
    old.revoke();
    assert_eq!(dispatcher.duplicates(&raw), Err(Fault::Denied));
    assert_eq!(new.read(&replacement).unwrap().total, 0);
}

#[tokio::test]
async fn duplicate_reads_and_file_calls_share_one_turn_limit() {
    let (package, ..) = fixture().await;
    let grant = package.grant().unwrap();
    let raw = json!({"trace":grant.trace().unwrap()}).to_string();
    let mut inspector = Inspector::simulated();
    inspector.grant = Some(grant);
    inspector.execute("find", r#"{"glob":"**/*.rs"}"#).unwrap();
    for _ in 1..32 {
        inspector.duplicates(&raw).unwrap();
    }
    assert_eq!(inspector.duplicates(&raw), Err(Fault::Limit));
    assert_eq!(inspector.calls(), 32);
}

#[test]
fn only_one_explicit_trace_field_is_accepted() {
    let t = "a".repeat(64);
    for raw in [
        json!([t]).to_string(),
        json!({"trace":t, "session":"other"}).to_string(),
        json!({"trace":t.to_uppercase()}).to_string(),
        json!({"trace":"abc"}).to_string(),
        format!(r#"{{"trace":"{t}","trace":"{t}"}}"#),
    ] {
        assert!(argument(&raw).is_none(), "{raw}");
    }
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn revocation_blocks_dispatch_and_continuation_from_a_settled_receipt() {
    use crate::guest::{
        execute::{Advance, advance},
        validate_for,
    };
    let (package, ..) = fixture().await;
    let grant = package.grant().unwrap();
    let trace = grant.trace().unwrap();
    let raw = json!({"source": format!("{{ Ok(kaji.duplicates({trace:?}).await?) }}")}).to_string();
    let image = validate_for(&raw, Some(trace)).unwrap();
    let mut inspector = Inspector::simulated();
    inspector.grant = Some(grant.clone());
    let step = |i: &mut Inspector, prior| advance(i, &raw, "fixture", prior, Some(&image));
    let Advance::Suspend(waiting) = step(&mut inspector, None).unwrap().remove(0).0 else {
        panic!("expected wait")
    };
    let Advance::Suspend(received) = step(&mut inspector, Some(&waiting)).unwrap().remove(0).0
    else {
        panic!("expected receipt")
    };
    grant.revoke();
    assert_eq!(
        step(&mut inspector, Some(&received)),
        Err("guest_inspector_denied")
    );
    let mut fresh = Inspector::simulated();
    fresh.grant = Some(grant);
    assert_eq!(
        step(&mut fresh, Some(&waiting)),
        Err("guest_inspector_denied")
    );
    assert_eq!(fresh.calls(), 0);
}
