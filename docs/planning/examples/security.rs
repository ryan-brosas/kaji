//! In-memory decision model only. The host supplies authenticated, resolved facts.
#![forbid(unsafe_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Effect {
    Read,
    Apply,
    Export,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Intent {
    actor: u64,
    task: u64,
    attempt: u64,
    lease: u64,
    owner_epoch: u64,
    policy_revision: u64,
    plugin_generation: u64,
    worker: u64,
    snapshot: u64,
    payload: u64,
    effect: Effect,
}
#[derive(Clone, Copy)]
struct Authority {
    // The host intersects grants before constructing this fixture.
    current: Intent,
    parent: bool,
    task: bool,
    isolated: bool,
    cancelled: bool,
    remaining: u32,
    now: u64,
}
#[derive(Debug, PartialEq)]
enum Rule {
    Deny,
    Allow,
    Ask,
}
fn evaluate(a: &Authority, i: Intent) -> Rule {
    if i != a.current || !a.parent || !a.task || !a.isolated || a.cancelled || a.remaining == 0 {
        return Rule::Deny;
    }
    match i.effect {
        Effect::Read => Rule::Allow,
        Effect::Apply => Rule::Ask,
        Effect::Export => Rule::Deny,
    }
}
#[derive(Debug, PartialEq)]
enum State {
    Pending,
    Approved,
    Rejected,
    Consumed,
    Invalid,
}
struct Request {
    intent: Intent,
    expires: u64,
    state: State,
}
impl Request {
    fn open(a: &Authority, i: Intent, expires: u64) -> Option<Self> {
        (evaluate(a, i) == Rule::Ask && a.now < expires).then_some(Self {
            intent: i,
            expires,
            state: State::Pending,
        })
    }
    fn valid(&mut self, a: &Authority) -> bool {
        if a.now >= self.expires || evaluate(a, self.intent) != Rule::Ask {
            self.state = State::Invalid;
            return false;
        }
        true
    }
    fn decide(&mut self, a: &Authority, authorized_operator: bool, approve: bool) -> bool {
        if !authorized_operator || self.state != State::Pending || !self.valid(a) {
            return false;
        }
        self.state = if approve {
            State::Approved
        } else {
            State::Rejected
        };
        true
    }
}
// One critical section for the current authority, request and budget.
// No external effect is executed here.
fn reserve(a: &mut Authority, i: Intent, request: Option<&mut Request>) -> bool {
    match request {
        Some(r) => {
            if r.state != State::Approved || r.intent != i || !r.valid(a) {
                return false;
            }
            r.state = State::Consumed;
        }
        None if evaluate(a, i) != Rule::Allow => return false,
        None => {}
    }
    a.remaining -= 1;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{Arc, Barrier, Mutex},
        thread,
    };
    fn fixture() -> Authority {
        Authority {
            current: Intent {
                actor: 1,
                task: 17,
                attempt: 2,
                lease: 3,
                owner_epoch: 4,
                policy_revision: 5,
                plugin_generation: 6,
                worker: 7,
                snapshot: 8,
                payload: 9,
                effect: Effect::Apply,
            },
            parent: true,
            task: true,
            isolated: true,
            cancelled: false,
            remaining: 2,
            now: 10,
        }
    }
    fn approved(a: &Authority) -> Request {
        let mut r = Request::open(a, a.current, 20).unwrap();
        assert!(!r.decide(a, false, true));
        assert!(r.decide(a, true, true));
        r
    }
    #[test]
    fn hard_denials_never_prompt() {
        let a = fixture();
        for blocked in [
            Authority { parent: false, ..a },
            Authority { task: false, ..a },
            Authority {
                isolated: false,
                ..a
            },
            Authority {
                cancelled: true,
                ..a
            },
            Authority { remaining: 0, ..a },
            Authority {
                current: Intent {
                    effect: Effect::Export,
                    ..a.current
                },
                ..a
            },
        ] {
            assert_eq!(evaluate(&blocked, blocked.current), Rule::Deny);
            assert!(Request::open(&blocked, blocked.current, 20).is_none());
        }
    }
    #[test]
    fn read_spends_last_slot() {
        let mut a = fixture();
        a.current.effect = Effect::Read;
        a.remaining = 1;
        let i = a.current;
        assert!(reserve(&mut a, i, None));
        assert!(!reserve(&mut a, i, None));
        assert_eq!(a.remaining, 0);
    }
    #[test]
    fn rejected_is_terminal() {
        let mut a = fixture();
        let i = a.current;
        assert!(!reserve(&mut a, i, None));
        let mut r = Request::open(&a, i, 20).unwrap();
        assert!(r.decide(&a, true, false));
        assert!(!r.decide(&a, true, true));
        assert!(!reserve(&mut a, i, Some(&mut r)));
    }
    #[test]
    fn invalidate_before_dispatch() {
        let a = fixture();
        let i = a.current;
        for mut changed in [
            Authority { now: 20, ..a },
            Authority { task: false, ..a },
            Authority {
                isolated: false,
                ..a
            },
            Authority {
                cancelled: true,
                ..a
            },
            Authority { remaining: 0, ..a },
        ] {
            let mut r = approved(&a);
            let before = changed.remaining;
            assert!(!reserve(&mut changed, i, Some(&mut r)));
            assert_eq!(r.state, State::Invalid);
            assert_eq!(changed.remaining, before);
        }
    }
    #[test]
    fn no_transfer_between_intents() {
        let mut a = fixture();
        let i = a.current;
        for other in [
            Intent { actor: 99, ..i },
            Intent { task: 99, ..i },
            Intent { attempt: 99, ..i },
            Intent { lease: 99, ..i },
            Intent {
                owner_epoch: 99,
                ..i
            },
            Intent {
                policy_revision: 99,
                ..i
            },
            Intent {
                plugin_generation: 99,
                ..i
            },
            Intent { worker: 99, ..i },
            Intent { snapshot: 99, ..i },
            Intent { payload: 99, ..i },
            Intent {
                effect: Effect::Read,
                ..i
            },
        ] {
            a.current = i;
            let mut r = approved(&a);
            a.current = other;
            assert!(!reserve(&mut a, other, Some(&mut r)));
            assert!(!reserve(&mut a, i, Some(&mut r)));
            assert_eq!(r.state, State::Invalid);
        }
    }
    #[test]
    fn one_winning_decision_and_reservation() {
        let a = fixture();
        let i = a.current;
        let shared = Arc::new(Mutex::new((a, Request::open(&a, i, 20).unwrap())));
        for deciding in [true, false] {
            let barrier = Arc::new(Barrier::new(2));
            let threads: Vec<_> = (0..2)
                .map(|_| {
                    let shared = shared.clone();
                    let barrier = barrier.clone();
                    thread::spawn(move || {
                        barrier.wait();
                        let mut guard = shared.lock().unwrap();
                        let (a, r) = &mut *guard;
                        if deciding {
                            r.decide(a, true, true)
                        } else {
                            reserve(a, i, Some(r))
                        }
                    })
                })
                .collect();
            assert_eq!(
                threads
                    .into_iter()
                    .map(|t| t.join().unwrap() as usize)
                    .sum::<usize>(),
                1
            );
        }
        let guard = shared.lock().unwrap();
        assert_eq!(guard.0.remaining, 1);
        assert_eq!(guard.1.state, State::Consumed);
    }
}
