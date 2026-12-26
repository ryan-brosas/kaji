//! Pure planning exercise. Only the next proposed action is returned.
//! All observations and times are supplied by a synthetic controller.
#![forbid(unsafe_code)]

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ownership {
    Attached,
    Managed { create_key: u64, expires: u64 },
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Observation {
    Unknown,
    Absent,
    Present {
        instance: u64,
        create_key: Option<u64>,
    },
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Job {
    Idle,
    Running,
    Uncertain,
    Finished { exported: bool },
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Refuse,
    RecordCreate(u64),
    Lookup(u64),
    Bind(u64),
    Inspect,
    Prepare,
    Claim,
    Wait,
    ReconcileJob,
    Export,
    Detach,
    RequestDelete(u64),
    ConfirmDeletion,
    Closed { incomplete: bool },
    Quarantine,
}
#[derive(Clone, Copy)]
struct State {
    ownership: Ownership,
    bound: Option<u64>,
    create_sent: bool,
    delete_sent: bool,
    desired: bool,
    approved: bool,
    ready: bool,
    reserved: u64,
    ceiling: u64,
    now: u64,
    job: Job,
}
fn next(s: State, actual: Observation) -> Action {
    use Action::*;
    use Job::*;
    use Observation::*;
    use Ownership::*;

    let expired = matches!(s.ownership,Managed{expires,..} if s.now>=expires);
    let eligible = s.desired && s.approved && s.reserved <= s.ceiling && !expired;
    let incomplete = matches!(s.job, Running | Uncertain | Finished { exported: false });
    let Some(id) = s.bound else {
        let Managed { create_key, .. } = s.ownership else {
            return Refuse;
        };
        if !s.create_sent {
            return if eligible && actual == Absent {
                RecordCreate(create_key)
            } else {
                Refuse
            };
        }
        return match actual {
            Present {
                instance,
                create_key: Some(k),
            } if k == create_key => Bind(instance),
            Present { .. } => Quarantine,
            Unknown | Absent => Lookup(create_key),
        };
    };

    if s.delete_sent {
        return match (s.ownership, actual) {
            (Attached, _) => Quarantine,
            (_, Absent) => Closed { incomplete },
            (
                Managed { create_key, .. },
                Present {
                    instance,
                    create_key: Some(k),
                },
            ) if instance == id && k == create_key => ConfirmDeletion,
            (_, Unknown) => ConfirmDeletion,
            _ => Quarantine,
        };
    }
    match actual {
        Unknown => return Inspect,
        Absent => return Closed { incomplete },
        Present { instance, .. } if instance != id => return Quarantine,
        Present { create_key: k, .. } if matches!(s.ownership,Managed{create_key,..} if k!=Some(create_key)) => {
            return Quarantine;
        }
        _ => {}
    }
    // A hard provider expiry wins even when evidence could not be recovered.
    if expired {
        return RequestDelete(id);
    }
    match s.job {
        Running => Wait,
        Uncertain => ReconcileJob,
        Finished { exported: false } => Export,
        Idle if eligible && !s.ready => Prepare,
        Idle if eligible => Claim,
        _ if s.ownership == Attached => Detach,
        _ => RequestDelete(id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::*;
    use Job::*;
    use Observation::*;
    use Ownership::*;
    const VM: Observation = Present {
        instance: 42,
        create_key: Some(9),
    };
    fn state() -> State {
        State {
            ownership: Managed {
                create_key: 9,
                expires: 60,
            },
            bound: Some(42),
            create_sent: true,
            delete_sent: false,
            desired: true,
            approved: true,
            ready: true,
            reserved: 80,
            ceiling: 100,
            now: 1,
            job: Idle,
        }
    }
    #[test]
    fn lost_create_reply_even_after_cancel() {
        let mut s = State {
            bound: None,
            create_sent: false,
            ..state()
        };
        assert_eq!(next(s, Absent), RecordCreate(9));
        s.create_sent = true;
        s.desired = false;
        assert_eq!(next(s, Unknown), Lookup(9));
        assert_eq!(next(s, Absent), Lookup(9));
        assert_eq!(next(s, VM), Bind(42));
        s.bound = Some(42);
        assert_eq!(next(s, VM), RequestDelete(42));
    }
    #[test]
    fn cost_and_approval_before_create() {
        let s = State {
            bound: None,
            create_sent: false,
            ..state()
        };
        assert_eq!(next(State { reserved: 101, ..s }, Absent), Refuse);
        assert_eq!(
            next(
                State {
                    approved: false,
                    ..s
                },
                Absent
            ),
            Refuse
        );
        assert_eq!(next(State { now: 60, ..s }, Absent), Refuse);
    }
    #[test]
    fn readiness_and_draining() {
        let mut s = State {
            ready: false,
            ..state()
        };
        assert_eq!(next(s, VM), Prepare);
        s.ready = true;
        assert_eq!(next(s, VM), Claim);
        s.desired = false;
        s.job = Running;
        assert_eq!(next(s, VM), Wait);
        s.job = Uncertain;
        assert_eq!(next(s, VM), ReconcileJob);
    }
    #[test]
    fn export_before_normal_cleanup() {
        let mut s = State {
            job: Finished { exported: false },
            ..state()
        };
        assert_eq!(next(s, VM), Export);
        s.job = Finished { exported: true };
        assert_eq!(next(s, VM), RequestDelete(42));
        s.delete_sent = true;
        assert_eq!(next(s, Unknown), ConfirmDeletion);
        assert_eq!(next(s, VM), ConfirmDeletion);
        assert_eq!(next(s, Absent), Closed { incomplete: false });
    }
    #[test]
    fn hard_expiry_preserves_incomplete_status() {
        let mut s = State {
            job: Finished { exported: false },
            now: 60,
            ..state()
        };
        assert_eq!(next(s, VM), RequestDelete(42));
        s.delete_sent = true;
        assert_eq!(next(s, Absent), Closed { incomplete: true });
    }
    #[test]
    fn never_delete_attached_vps() {
        let s = State {
            ownership: Attached,
            desired: false,
            now: 90,
            ..state()
        };
        assert_eq!(next(s, VM), Detach);
        for job in [
            Idle,
            Running,
            Uncertain,
            Finished { exported: true },
            Finished { exported: false },
        ] {
            assert!(!matches!(next(State { job, ..s }, VM), RequestDelete(_)));
        }
    }
    #[test]
    fn wrong_instance_or_owner_is_quarantined() {
        let s = State {
            desired: false,
            ..state()
        };
        for obs in [
            Present {
                instance: 43,
                create_key: Some(9),
            },
            Present {
                instance: 42,
                create_key: Some(10),
            },
        ] {
            assert_eq!(next(s, obs), Quarantine);
        }
    }
}
