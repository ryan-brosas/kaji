use super::*;
use crate::{
    actions::{Fault, Inspector},
    session::{Command, CommandId, Session, SessionHandle},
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
        dispatcher.grants.inspector = Some(current);
        assert_eq!(dispatcher.duplicates(&raw).unwrap().repeated, [1]);
    }
}

#[tokio::test]
async fn replacement_preserves_pins_and_revocation_applies_to_every_clone() {
    let (mut package, dir, id, cursor) = fixture().await;
    let old = package.grant().unwrap();
    let raw = json!({"trace":old.trace().unwrap()}).to_string();
    let mut dispatcher = Inspector::simulated();
    dispatcher.grants.inspector = Some(old.clone());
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
async fn replacement_cannot_retarget_a_displayed_event_link() {
    let (mut package, dir, id, cursor) = fixture().await;
    let original = package.grant().unwrap();
    let trace = original.trace().unwrap();
    package
        .install(dir.path().join("source"), id, vec![cursor; 3], |_| Ok(()))
        .await
        .unwrap();
    let replacement = package.grant().unwrap();
    assert_eq!(replacement.expand(trace, 1).await, Err(Error::Denied));
    assert_eq!(
        original.expand(trace, 1).await.unwrap().observations,
        [1, 2]
    );
    let current = replacement
        .expand(replacement.trace().unwrap(), 1)
        .await
        .unwrap();
    assert_eq!(current.observations, [1, 2, 3]);
}

#[tokio::test]
async fn an_unavailable_source_prevents_expansion_but_keeps_the_captured_report() {
    let (package, dir, ..) = fixture().await;
    let grant = package.grant().unwrap();
    let trace = grant.trace().unwrap();
    grant.expand(trace, 1).await.unwrap();
    dir.close().unwrap();
    assert!(grant.expand(trace, 1).await.is_err());
    assert_eq!(grant.report().unwrap().repeated, [1]);
}

#[test]
fn revocation_while_verification_is_pending_withholds_the_event() {
    use std::{future::poll_fn, pin::pin, task::Poll};
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            let (package, _dir, ..) = fixture().await;
            let grant = package.grant().unwrap();
            let mut read = pin!(grant.expand(grant.trace().unwrap(), 1));
            // Queue journal verification behind a barrier in the only blocking worker.
            let (release, wait) = std::sync::mpsc::channel::<()>();
            let barrier = tokio::task::spawn_blocking(move || wait.recv());
            poll_fn(|cx| {
                assert!(read.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            grant.revoke();
            release.send(()).unwrap();
            barrier.await.unwrap().unwrap();
            assert_eq!(read.await, Err(Error::Denied));
        });
}

#[tokio::test]
async fn duplicate_reads_and_file_calls_share_one_turn_limit() {
    let (package, ..) = fixture().await;
    let grant = package.grant().unwrap();
    let raw = json!({"trace":grant.trace().unwrap()}).to_string();
    let mut inspector = Inspector::simulated();
    inspector.grants.inspector = Some(grant);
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
    let mut inspector = Inspector::simulated();
    inspector.grants.inspector = Some(grant.clone());
    let image = validate_for(&raw, &inspector.grants).unwrap();
    #[cfg(feature = "deepseek")]
    {
        // Metadata adds no authority and does not change an unrelated image.
        let catalog =
            crate::program::import::Catalog::new(&"a".repeat(64), "docs", &json!({}), vec![])
                .unwrap();
        inspector.grants.catalog = Some(catalog);
        assert_eq!(
            validate_for(&raw, &inspector.grants).unwrap().id(),
            image.id()
        );
    }
    let step = |i: &mut Inspector, prior| advance(i, &raw, "fixture", prior, Some(&image));
    let Advance::Suspend(waiting) = step(&mut inspector, None).unwrap().remove(0).0 else {
        panic!("expected wait")
    };
    let Advance::Suspend(received) = step(&mut inspector, Some(&waiting)).unwrap().remove(0).0
    else {
        panic!("expected receipt")
    };
    grant.revoke();
    assert!(validate_for(&raw, &inspector.grants).is_err());
    assert_eq!(
        step(&mut inspector, Some(&received)),
        Err("guest_inspector_denied")
    );
    let mut fresh = Inspector::simulated();
    fresh.grants.inspector = Some(grant);
    assert_eq!(
        step(&mut fresh, Some(&waiting)),
        Err("guest_inspector_denied")
    );
    assert_eq!(fresh.calls(), 0);
}

#[cfg(feature = "guest")]
#[tokio::test]
async fn prepaid_guest_duplicates_consumes_one_charge_and_honors_revocation() {
    let (package, ..) = fixture().await;
    let grant = package.grant().unwrap();
    let trace = grant.trace().unwrap();
    let raw = json!({"trace":trace}).to_string();
    let mut inspector = Inspector::simulated();
    inspector.grants.inspector = Some(grant.clone());
    let mut held = inspector.ledger();
    held.hold_guest(&[("duplicates", &raw)], 1, 0).unwrap();
    assert_eq!(held.costs(), (1, 0));
    assert!(held.has_reservation());
    // A stop may arrive after the VM checks cancellation and before a
    // duplicates read starts. Reopen with the debit and retry it once.
    for prepaid in [true, false] {
        let mut interrupted = Inspector::simulated();
        interrupted.grants.inspector = Some(grant.clone());
        if prepaid {
            interrupted.restore(held.clone()).unwrap();
        }
        interrupted.cancellation()();
        assert_eq!(interrupted.guest_duplicates(&raw), Err(Fault::Cancelled));
        assert_eq!(interrupted.ledger().costs(), (1, 0));
        assert!(
            interrupted.matches_reservation(&[("duplicates", &raw)]),
            "prepaid={prepaid}"
        );
        let mut resumed = Inspector::simulated();
        resumed.grants.inspector = Some(grant.clone());
        resumed.restore(interrupted.ledger()).unwrap();
        assert_eq!(resumed.guest_duplicates(&raw).unwrap().total, 1);
        assert_eq!(resumed.ledger().costs(), (1, 0));
        assert!(!resumed.has_reservation());
    }
    inspector.restore(held.clone()).unwrap();
    assert_eq!(
        inspector.guest_duplicates(&raw),
        Ok(Duplicates {
            trace: trace.to_owned(),
            repeated: vec![1],
            total: 1,
            truncated: false,
        })
    );
    assert_eq!(inspector.ledger().costs(), (1, 0));
    assert!(!inspector.has_reservation());

    grant.revoke();
    let mut revoked = Inspector::simulated();
    revoked.grants.inspector = Some(grant);
    revoked.restore(held).unwrap();
    assert_eq!(revoked.guest_duplicates(&raw), Err(Fault::Denied));
    assert_eq!(revoked.ledger().costs(), (1, 0));
    assert!(!revoked.has_reservation());
}
