//! Offline specification of one physical resource on one enrolled target.
//! Values stand for complete normalized entries or tree digests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Keep,
    Install,
    Replace,
    Remove,
    Conflict,
    Unowned,
    Hold,
    Stale,
    Block,
}

#[derive(Clone, Copy)]
struct Target {
    generation: u64,
    online: bool,
    approved: bool,
    qualified: bool,
    base: Option<&'static str>,
    live: Option<&'static str>,
}

impl Target {
    fn plan(self, generation: u64, wants: &[&'static str]) -> Action {
        use Action::*;
        if generation != self.generation {
            return Stale;
        }
        if !self.online {
            return Hold;
        }
        if !self.approved || !self.qualified {
            return Block;
        }
        let desired = wants.first().copied();
        if wants.iter().any(|v| Some(*v) != desired) {
            return Conflict;
        }
        if self.base.is_none() && self.live.is_some() {
            return Unowned;
        }
        if self.live != self.base {
            return Conflict;
        }
        match (self.live, desired) {
            (a, b) if a == b => Keep,
            (None, Some(_)) => Install,
            (Some(_), None) => Remove,
            _ => Replace,
        }
    }
}

const VPS: Target = Target {
    generation: 8,
    online: true,
    approved: true,
    qualified: true,
    base: Some("v1"),
    live: Some("v1"),
};

#[test]
fn converges_after_verified_apply() {
    assert_eq!(VPS.plan(8, &["v2"]), Action::Replace);
    let verified = Target {
        base: Some("v2"),
        live: Some("v2"),
        ..VPS
    };
    assert_eq!(verified.plan(8, &["v2"]), Action::Keep);
}

#[test]
fn never_adopt_an_existing_entry_by_coincidence() {
    let target = Target { base: None, ..VPS };
    assert_eq!(target.plan(8, &["v1"]), Action::Unowned);
    assert_eq!(target.plan(8, &[]), Action::Unowned);
}

#[test]
fn protect_local_edits_and_deletions_even_on_rollback() {
    for live in [None, Some("local")] {
        let target = Target { live, ..VPS };
        for wants in [&["v2"][..], &["v1"], &["local"], &[]] {
            assert_eq!(target.plan(8, wants), Action::Conflict);
        }
    }
}

#[test]
fn codex_and_pi_share_one_skill_tree() {
    let clean = Target {
        base: None,
        live: None,
        ..VPS
    };
    assert_eq!(clean.plan(8, &["v1", "v1"]), Action::Install);
    assert_eq!(VPS.plan(8, &["v1", "v2"]), Action::Conflict);
    assert_eq!(VPS.plan(8, &["v1"]), Action::Keep);
    assert_eq!(VPS.plan(8, &[]), Action::Remove);
}

#[test]
fn offline_and_replaced_workers_cannot_apply() {
    let offline = Target {
        online: false,
        ..VPS
    };
    assert_eq!(offline.plan(8, &["v2"]), Action::Hold);
    let replacement = Target {
        generation: 9,
        ..VPS
    };
    assert_eq!(replacement.plan(8, &["v2"]), Action::Stale);
}

#[test]
fn approval_and_capability_are_independent() {
    for target in [
        Target {
            approved: false,
            ..VPS
        },
        Target {
            qualified: false,
            ..VPS
        },
    ] {
        assert_eq!(target.plan(8, &["v2"]), Action::Block);
    }
}

// Project only a closed set of typed identifiers into a remote report.
#[derive(Debug, PartialEq)]
struct Report {
    generation: u64,
    action: Action,
}

#[test]
fn report_excludes_native_entry_values() {
    let target = Target {
        live: Some("synthetic-private-value"),
        ..VPS
    };
    let report = Report {
        generation: target.generation,
        action: target.plan(8, &["v2"]),
    };
    assert_eq!(
        report,
        Report {
            generation: 8,
            action: Action::Conflict
        }
    );
    assert!(!format!("{report:?}").contains("synthetic-private-value"));
}
