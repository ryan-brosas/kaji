//! Design fixture for one patch, two parallel checks and a review gate.
//! Each &mut operation models one serialized coordinator transaction.
#![forbid(unsafe_code)]
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Check {
    Test,
    Review,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Lease {
    patch: u64,
    check: Check,
    epoch: u64,
    owner: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Running(Lease),
    Uncertain(Lease),
    Accepted(Lease),
}

#[derive(Default)]
struct Board {
    patch: u64,
    epoch: u64,
    jobs: BTreeMap<Check, Status>,
    inbox: BTreeMap<u64, &'static str>,
    // One unit per claim. This fixture charges the full reservation on success.
    available: usize,
}

impl Board {
    fn claim(&mut self, patch: u64, check: Check, owner: &'static str) -> Option<Lease> {
        if self.patch != patch || self.jobs.contains_key(&check) || self.available == 0 {
            return None;
        }
        self.epoch += 1;
        self.available -= 1;
        let lease = Lease {
            patch,
            check,
            epoch: self.epoch,
            owner,
        };
        self.jobs.insert(check, Status::Running(lease));
        Some(lease)
    }

    fn lost_contact(&mut self, l: Lease) {
        if self.jobs.get(&l.check) == Some(&Status::Running(l)) {
            self.jobs.insert(l.check, Status::Uncertain(l));
        }
    }

    // Only the supervisor can supply proof that this attempt never started.
    fn confirmed_unstarted(&mut self, l: Lease) {
        if self.jobs.get(&l.check) == Some(&Status::Uncertain(l)) {
            self.jobs.remove(&l.check);
            self.available += 1;
        }
    }

    fn accept(&mut self, l: Lease, evidence_patch: u64) -> bool {
        if self.patch != evidence_patch || self.jobs.get(&l.check) != Some(&Status::Running(l)) {
            return false;
        }
        self.jobs.insert(l.check, Status::Accepted(l));
        true
    }

    fn replace_patch(&mut self) -> bool {
        if self
            .jobs
            .values()
            .any(|s| !matches!(s, Status::Accepted(_)))
        {
            return false;
        }
        self.patch += 1;
        self.jobs.clear();
        true
    }

    fn ready_for_operator(&self) -> bool {
        [Check::Test, Check::Review]
            .iter()
            .all(|c| matches!(self.jobs.get(c), Some(Status::Accepted(l)) if l.patch == self.patch))
    }

    fn deliver(&mut self, id: u64, body: &'static str) -> Result<bool, &'static str> {
        match self.inbox.get(&id) {
            Some(old) if *old == body => Ok(false),
            Some(_) => Err("conflicting delivery"),
            None => {
                self.inbox.insert(id, body);
                Ok(true)
            }
        }
    }
}

#[test]
fn only_one_claim_wins_either_order() {
    for order in [["a", "b"], ["b", "a"]] {
        let mut b = Board {
            available: 2,
            ..Board::default()
        };
        let winner = b.claim(0, Check::Review, order[0]).unwrap();
        assert_eq!(winner.owner, order[0]);
        assert!(b.claim(0, Check::Review, order[1]).is_none());
        assert_eq!(b.available, 1);
    }
}

#[test]
fn uncertainty_holds_the_slot_and_fences_late_results() {
    let mut b = Board {
        available: 1,
        ..Board::default()
    };
    let old = b.claim(0, Check::Test, "vps").unwrap();
    b.lost_contact(old);
    assert!(!b.replace_patch());
    assert!(b.claim(0, Check::Test, "box").is_none());
    assert!(b.claim(0, Check::Review, "peer").is_none());
    b.confirmed_unstarted(old);
    b.confirmed_unstarted(old);
    assert_eq!(b.available, 1);
    let new = b.claim(0, Check::Test, "vps").unwrap();
    assert_ne!(new.epoch, old.epoch);
    assert!(!b.accept(old, 0));
    assert!(b.accept(new, 0));
}

#[test]
fn chat_is_never_a_waiver() {
    let mut b = Board::default();
    assert_eq!(b.deliver(7, "approved"), Ok(true));
    assert_eq!(b.deliver(7, "approved"), Ok(false));
    assert!(b.deliver(7, "changed").is_err());
    assert_eq!(b.inbox.len(), 1);
    assert!(!b.ready_for_operator());
}

#[test]
fn parallel_join_is_order_independent_and_revision_specific() {
    for order in [[Check::Test, Check::Review], [Check::Review, Check::Test]] {
        let mut b = Board {
            available: 4,
            ..Board::default()
        };
        let a = b.claim(0, order[0], "a").unwrap();
        let z = b.claim(0, order[1], "z").unwrap();
        assert!(!b.accept(a, 1));
        assert!(b.accept(a, 0));
        assert!(!b.accept(a, 0));
        assert!(!b.ready_for_operator());
        assert!(b.accept(z, 0));
        assert!(b.ready_for_operator());
        assert!(b.replace_patch());
        assert!(!b.ready_for_operator());
        assert!(b.claim(0, Check::Test, "late").is_none());
        assert!(!b.accept(z, 0));
    }
}
