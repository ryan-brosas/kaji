//! Deterministic scheduling model, one session. Inputs are normalized by a provider.
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Phase {
    Prepare,
    Streaming,
    Tools,
    Interrupted,
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Slot {
    Ready,
    Running,
    Unknown,
    Done(u8),
    Cancelled,
}

#[derive(Serialize, Deserialize)]
struct State {
    phase: Phase,
    attempt: u32,
    steer: VecDeque<u32>,
    follow: VecDeque<u32>,
    delivered: Vec<u32>,
    revision: u32,
    stopped: bool,
    slots: Vec<Slot>,
}

struct Driver {
    state: State,
    // Provisional arguments never enter the persisted state.
    draft: String,
}

impl Driver {
    fn new() -> Self {
        Self {
            state: State {
                phase: Phase::Prepare,
                attempt: 0,
                steer: VecDeque::new(),
                follow: VecDeque::new(),
                delivered: vec![],
                revision: 0,
                stopped: false,
                slots: vec![],
            },
            draft: String::new(),
        }
    }

    fn restart(&self) -> Self {
        let raw = serde_json::to_vec(&self.state).unwrap();
        let mut state: State = serde_json::from_slice(&raw).unwrap();
        if state.phase == Phase::Streaming {
            state.phase = Phase::Interrupted;
        }
        for slot in &mut state.slots {
            if *slot == Slot::Running {
                *slot = Slot::Unknown;
            }
        }
        Self {
            state,
            draft: String::new(),
        }
    }

    fn steer(&mut self, command: u32) {
        self.state.steer.push_back(command);
        self.state.revision += 1;
    }

    fn begin(&mut self, prepared_revision: u32) -> bool {
        let s = &mut self.state;
        if s.stopped || s.phase != Phase::Prepare || s.revision != prepared_revision {
            return false;
        }
        if let Some(id) = s.steer.pop_front() {
            s.delivered.push(id);
        }
        s.attempt += 1;
        s.revision += 1;
        s.phase = Phase::Streaming;
        true
    }

    fn delta(&mut self, attempt: u32, piece: &str) {
        if self.state.phase == Phase::Streaming && attempt == self.state.attempt {
            self.draft.push_str(piece);
        }
    }

    // None is an incomplete response. Some(0) is a successful final answer.
    fn terminal(&mut self, attempt: u32, validated_calls: Option<usize>) {
        let s = &mut self.state;
        if s.phase != Phase::Streaming || attempt != s.attempt {
            return;
        }
        self.draft.clear();
        match validated_calls {
            None => s.phase = Phase::Interrupted,
            Some(0) if !s.steer.is_empty() => s.phase = Phase::Prepare,
            Some(0) => s.phase = Phase::Idle,
            Some(count) => {
                s.slots = vec![Slot::Ready; count];
                s.phase = Phase::Tools;
            }
        }
    }

    fn promote_follow_up(&mut self) {
        let s = &mut self.state;
        if !s.stopped
            && s.phase == Phase::Idle
            && s.steer.is_empty()
            && let Some(id) = s.follow.pop_front()
        {
            s.delivered.push(id);
            s.revision += 1;
            s.phase = Phase::Prepare;
        }
    }

    fn launch(&mut self, attempt: u32, index: usize) -> bool {
        let s = &mut self.state;
        if s.stopped
            || s.phase != Phase::Tools
            || attempt != s.attempt
            || s.slots.contains(&Slot::Unknown)
            || s.slots.get(index) != Some(&Slot::Ready)
        {
            return false;
        }
        s.slots[index] = Slot::Running;
        true
    }

    fn settle(&mut self, attempt: u32, index: usize, result: u8) {
        let s = &mut self.state;
        if s.phase != Phase::Tools
            || attempt != s.attempt
            || !matches!(s.slots.get(index), Some(Slot::Running | Slot::Unknown))
        {
            return;
        }
        s.slots[index] = Slot::Done(result);
        self.advance();
    }

    fn advance(&mut self) {
        let s = &mut self.state;
        if s.slots
            .iter()
            .all(|slot| matches!(slot, Slot::Done(_) | Slot::Cancelled))
        {
            s.phase = if s.stopped {
                Phase::Idle
            } else {
                Phase::Prepare
            };
        }
    }

    fn stop(&mut self) {
        self.draft.clear();
        self.state.stopped = true;
        if self.state.phase == Phase::Tools {
            for slot in &mut self.state.slots {
                if *slot == Slot::Ready {
                    *slot = Slot::Cancelled;
                }
            }
            self.advance();
        } else if self.state.phase != Phase::Interrupted {
            self.state.phase = Phase::Idle;
        }
    }
}

fn streaming() -> Driver {
    let mut d = Driver::new();
    assert!(d.begin(0));
    d
}

#[test]
fn steer_invalidates_unsent_plan_and_is_consumed_once() {
    let mut d = Driver::new();
    d.steer(10);
    assert!(!d.begin(0));
    assert!(d.begin(1));
    let d = d.restart();
    assert_eq!(d.state.delivered, [10]);
    assert!(d.state.steer.is_empty());
    assert_eq!(d.state.phase, Phase::Interrupted);
}

#[test]
fn complete_looking_delta_never_admits_a_call() {
    let mut d = streaming();
    d.delta(1, "{}");
    assert!(!d.launch(1, 0));
    assert!(d.restart().draft.is_empty());
    d.terminal(1, None);
    d.terminal(1, Some(1));
    assert_eq!(d.state.phase, Phase::Interrupted);
    assert!(d.state.slots.is_empty());
}

#[test]
fn steering_precedes_follow_up_across_restart() {
    let mut d = streaming();
    d.state.follow.push_back(20);
    d.steer(10);
    d.terminal(1, Some(2));
    assert!(d.launch(1, 0) && d.launch(1, 1));
    d.settle(1, 1, 8);
    d.promote_follow_up();
    assert!(d.state.delivered.is_empty());
    d.settle(1, 0, 7);
    let mut d = d.restart();
    assert_eq!(d.state.slots, [Slot::Done(7), Slot::Done(8)]);
    assert!(d.begin(d.state.revision));
    d.delta(1, "stale");
    d.terminal(1, Some(1));
    assert!(d.draft.is_empty());
    assert_eq!(d.state.phase, Phase::Streaming);
    assert_eq!(d.state.delivered, [10]);
    d.terminal(2, Some(0));
    d.promote_follow_up();
    d.promote_follow_up();
    assert_eq!(d.state.delivered, [10, 20]);
}

#[test]
fn answer_with_pending_steering_stays_active() {
    let mut d = streaming();
    d.steer(10);
    d.steer(11);
    d.terminal(1, Some(0));
    assert!(d.begin(d.state.revision));
    assert_eq!(d.state.delivered, [10]);
    assert_eq!(d.state.steer.front(), Some(&11));
}

#[test]
fn stop_at_each_batch_boundary_preserves_real_effects() {
    for cut in 0..=3 {
        let mut d = streaming();
        d.state.follow.push_back(20);
        if cut >= 1 {
            d.terminal(1, Some(2));
        }
        if cut >= 2 {
            assert!(d.launch(1, 0));
        }
        if cut >= 3 {
            d.settle(1, 0, 7);
        }
        d.stop();
        d.terminal(1, Some(2));
        assert!(!d.launch(1, 1));
        d.settle(1, 0, 7);
        d.settle(1, 0, 9);
        d.promote_follow_up();
        assert_eq!(d.state.phase, Phase::Idle);
        assert_eq!(d.state.follow.front(), Some(&20));
        match cut {
            0 => assert!(d.state.slots.is_empty()),
            1 => assert_eq!(d.state.slots, [Slot::Cancelled; 2]),
            _ => assert_eq!(d.state.slots, [Slot::Done(7), Slot::Cancelled]),
        }
    }
}

#[test]
fn uncertain_effect_blocks_dispatch_until_reconciled() {
    let mut d = streaming();
    d.terminal(1, Some(2));
    assert!(d.launch(1, 0));
    let mut d = d.restart();
    assert!(!d.launch(1, 0) && !d.launch(1, 1));
    d.settle(1, 0, 7);
    assert!(!d.launch(1, 0));
    assert!(d.launch(1, 1));
}
