//! Offline authorization model. No secret values or network calls.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Placement {
    ToolsOnly,
    TrustedHost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Operation {
    ReadSnapshot(u64),
    Model(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Binding {
    project: u64,
    attempt: u64,
    worker_generation: u64,
    writer_epoch: u64,
    policy_revision: u64,
    account_generation: u64,
    placement: Placement,
}

#[derive(Clone, Copy)]
struct Grant {
    binding: Binding,
    operation: Operation,
    until: u64,
}

#[derive(Clone, Copy)]
struct Authority {
    current: Binding,
    online: bool,
    revoked: bool,
    deadline: u64,
}

impl Authority {
    fn issue(self, operation: Operation, now: u64) -> Option<Grant> {
        if !self.online || self.revoked || now >= self.deadline {
            return None;
        }
        // Operations come from the approved plan in production.
        if self.current.placement == Placement::ToolsOnly
            && matches!(operation, Operation::Model(_))
        {
            return None;
        }
        Some(Grant {
            binding: self.current,
            operation,
            until: self.deadline.min(now.saturating_add(30)),
        })
    }

    fn permits(self, grant: Grant, caller: Binding, operation: Operation, now: u64) -> bool {
        self.online
            && !self.revoked
            && self.current == caller
            && grant.binding == caller
            && operation == grant.operation
            && now < grant.until
            && now < self.deadline
    }

    fn renew(self, grant: Grant, caller: Binding, now: u64) -> Option<Grant> {
        if !self.permits(grant, caller, grant.operation, now) {
            return None;
        }
        self.issue(grant.operation, now)
    }
}

const BOX: Binding = Binding {
    project: 1,
    attempt: 2,
    worker_generation: 3,
    writer_epoch: 4,
    policy_revision: 5,
    account_generation: 6,
    placement: Placement::ToolsOnly,
};
const AUTH: Authority = Authority {
    current: BOX,
    online: true,
    revoked: false,
    deadline: 50,
};
const READ: Operation = Operation::ReadSnapshot(7);

#[test]
fn box_can_only_use_its_assigned_snapshot_grant() {
    let grant = AUTH.issue(READ, 0).unwrap();
    assert!(AUTH.permits(grant, BOX, READ, 1));
    assert!(!AUTH.permits(grant, BOX, Operation::ReadSnapshot(8), 1));
    assert!(!AUTH.permits(grant, BOX, Operation::Model(1), 1));
    assert!(AUTH.issue(Operation::Model(1), 0).is_none());
}

#[test]
fn renewal_is_bounded_by_job_deadline() {
    let grant = AUTH.issue(READ, 0).unwrap();
    let next = AUTH.renew(grant, BOX, 25).unwrap();
    assert_eq!(next.until, 50);
    assert!(!AUTH.permits(next, BOX, READ, 50));
    assert!(AUTH.renew(grant, BOX, 30).is_none());
}

#[test]
fn wrong_caller_cannot_use_or_renew() {
    let grant = AUTH.issue(READ, 0).unwrap();
    for other in [Binding { project: 9, ..BOX }, Binding { attempt: 9, ..BOX }] {
        assert!(!AUTH.permits(grant, other, READ, 1));
        assert!(AUTH.renew(grant, other, 1).is_none());
    }
}

#[test]
fn replacement_move_and_policy_change_fence_old_grants() {
    let grant = AUTH.issue(READ, 0).unwrap();
    for current in [
        Binding {
            worker_generation: 9,
            ..BOX
        },
        Binding {
            writer_epoch: 9,
            ..BOX
        },
        Binding {
            policy_revision: 9,
            ..BOX
        },
    ] {
        let changed = Authority { current, ..AUTH };
        for caller in [current, BOX] {
            assert!(!changed.permits(grant, caller, READ, 1));
            assert!(changed.renew(grant, caller, 1).is_none());
        }
    }
}

#[test]
fn offline_or_cancelled_blocks_new_broker_effects() {
    let grant = AUTH.issue(READ, 0).unwrap();
    for changed in [
        Authority {
            online: false,
            ..AUTH
        },
        Authority {
            revoked: true,
            ..AUTH
        },
    ] {
        assert!(changed.issue(READ, 1).is_none());
        assert!(!changed.permits(grant, BOX, READ, 1));
        assert!(changed.renew(grant, BOX, 1).is_none());
    }
}

#[test]
fn host_model_grant_cannot_outlive_account_rotation() {
    let host = Binding {
        placement: Placement::TrustedHost,
        ..BOX
    };
    let auth = Authority {
        current: host,
        ..AUTH
    };
    let model = Operation::Model(11);
    let grant = auth.issue(model, 0).unwrap();
    assert!(auth.permits(grant, host, model, 1));
    assert!(!auth.permits(grant, host, Operation::Model(12), 1));
    let rotated = Authority {
        current: Binding {
            account_generation: 7,
            ..host
        },
        ..auth
    };
    assert!(!rotated.permits(grant, host, model, 1));
    assert!(rotated.renew(grant, host, 1).is_none());
}
