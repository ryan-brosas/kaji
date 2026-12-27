//! Loop bytecode experiment for the closed collection grammar. Trusted frames only.
use super::*;
use std::collections::VecDeque;

const INIT: u8 = 16;
const PAIR: u8 = 17;
const SUBMIT: u8 = 18;
const WAIT: u8 = 19;
const NEXT: u8 = 20;
const MATCH: u8 = 21;
const PUSH: u8 = 22;
const FAIL: u8 = 23;
const DROP: u8 = 24;
const RETURN: u8 = 25;
type Word = [u8; 4];

struct Program {
    code: Vec<Word>,
    pairs: Vec<[String; 2]>,
}
fn lower(source: &str) -> Result<Program> {
    let Plan {
        cap,
        pairs,
        break_on_miss,
    } = compile(source)?;
    let miss = if break_on_miss { 8 } else { 4 };
    let code = vec![
        [INIT, cap as u8, 0, 0],
        [PAIR, 9, 0, 0],
        [SUBMIT, 0, 0, 0],
        [WAIT, 0, 0, 0],
        [NEXT, 8, 0, 0],
        [MATCH, 6, miss, 7],
        [PUSH, 4, 0, 0],
        [FAIL, 0, 0, 0],
        [DROP, 1, 0, 0],
        [RETURN, 0, 0, 0],
    ];
    verify(&code)?;
    Ok(Program { code, pairs })
}

// Each bit is an owned implicit register. Require identical live sets at a merge.
// Only NEXT consumes a lane. Only PAIR advances the outer iterator.
fn verify(code: &[Word]) -> Result<()> {
    const OUT: u8 = 1;
    const QUERIES: u8 = 2;
    const TICKET: u8 = 4;
    const LANES: u8 = 8;
    const ITEM: u8 = 16;
    const HIT: u8 = 32;
    const ERR: u8 = 64;
    if code.len() != 10 {
        return Err(Error::Invalid);
    }
    let mut seen = [None; 10];
    let mut work = VecDeque::from([(0u8, 0u8)]);
    while let Some((pc, live)) = work.pop_front() {
        let i = pc as usize;
        let entry = seen.get_mut(i).ok_or(Error::Invalid)?;
        if let Some(prev) = entry {
            if *prev != live {
                return Err(Error::Invalid);
            }
            continue;
        }
        *entry = Some(live);
        let mut edge = |target: u8, owned: u8| work.push_back((target, owned));
        match code[i] {
            [INIT, 1..=8, 0, 0] if pc == 0 && live == 0 => edge(1, OUT),
            [PAIR, end, 0, 0] if pc == 1 && live == OUT => {
                edge(pc + 1, live | QUERIES);
                edge(end, live);
            }
            [SUBMIT, 0, 0, 0] if pc == 2 && live == OUT | QUERIES => edge(pc + 1, OUT | TICKET),
            [WAIT, 0, 0, 0] if pc == 3 && live == OUT | TICKET => edge(pc + 1, OUT | LANES),
            [NEXT, end, 0, 0] if pc == 4 && live == OUT | LANES => {
                edge(pc + 1, live | ITEM);
                edge(end, live);
            }
            [MATCH, hit, miss, err] if pc == 5 && live == OUT | LANES | ITEM => {
                edge(hit, OUT | LANES | HIT);
                edge(miss, OUT | LANES);
                edge(err, OUT | LANES | ERR);
            }
            [PUSH, next, 0, 0] if pc == 6 && live == OUT | LANES | HIT => edge(next, live & !HIT),
            [FAIL, 0, 0, 0] if pc == 7 && live == OUT | LANES | ERR => (),
            [DROP, next, 0, 0] if pc == 8 && live == OUT | LANES => edge(next, live & !LANES),
            [RETURN, 0, 0, 0] if pc == 9 && live == OUT => (),
            _ => return Err(Error::Invalid),
        }
    }
    if seen.iter().any(Option::is_none) {
        return Err(Error::Invalid);
    }
    // Ownership alone cannot distinguish exit from another iteration.
    if code[1][1] != 9
        || code[4][1] != 8
        || !matches!(code[5][2], 4 | 8)
        || code[6][1] != 4
        || code[8][1] != 1
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Frame {
    pc: u8,
    outer: usize,
    inner: usize,
    fuel: u16,
    credits: usize,
    out: Vec<usize>,
    cap: usize,
    join: Option<Join>,
    item: Option<Lane>,
    hit: Option<usize>,
    error: Option<Error>,
    terminal: bool,
}
enum Step {
    Run,
    Submit(usize),
    Pending,
    Done,
}
impl Frame {
    fn new() -> Self {
        Self {
            pc: 0,
            outer: 0,
            inner: 0,
            fuel: 128,
            credits: 8,
            out: vec![],
            cap: 0,
            join: None,
            item: None,
            hit: None,
            error: None,
            terminal: false,
        }
    }
    fn restore(&self) -> Self {
        serde_json::from_slice(&serde_json::to_vec(self).unwrap()).unwrap()
    }
    fn receive(&mut self, group: usize, lane: usize, value: Lane) -> Result<()> {
        if self.pc != 3 || self.terminal {
            return Err(Error::Protocol);
        }
        self.join
            .as_mut()
            .ok_or(Error::Protocol)?
            .accept(group, lane, value)
    }
    fn step(&mut self, p: &Program) -> Result<Step> {
        if self.terminal {
            return Err(Error::Protocol);
        }
        let result = self.tick(p);
        if result.is_err() || matches!(result, Ok(Step::Done)) {
            self.terminal = true
        }
        result
    }
    fn tick(&mut self, p: &Program) -> Result<Step> {
        let [op, a, b, c] = p.code[self.pc as usize];
        if op == WAIT
            && self
                .join
                .as_ref()
                .ok_or(Error::Protocol)?
                .slots
                .iter()
                .any(Option::is_none)
        {
            return Ok(Step::Pending);
        }
        self.fuel = self.fuel.checked_sub(1).ok_or(Error::Limit)?;
        let mut next = self.pc + 1;
        match op {
            INIT => self.cap = a.into(),
            PAIR => {
                if self.outer == p.pairs.len() {
                    next = a
                } else {
                    self.outer += 1
                }
            }
            SUBMIT => {
                self.credits = self.credits.checked_sub(2).ok_or(Error::Limit)?;
                let group = self.outer - 1;
                self.join = Some(Join {
                    group,
                    slots: [None, None],
                });
                self.pc = next;
                return Ok(Step::Submit(group));
            }
            WAIT => self.inner = 0,
            NEXT => {
                if self.inner == 2 {
                    next = a
                } else {
                    self.item = self.join.as_mut().ok_or(Error::Protocol)?.slots[self.inner].take();
                    self.inner += 1;
                }
            }
            MATCH => match self.item.take().ok_or(Error::Protocol)? {
                Ok(Some(hit)) => {
                    self.hit = Some(hit);
                    next = a
                }
                Ok(None) => next = b,
                Err(e) => {
                    self.error = Some(e);
                    next = c
                }
            },
            PUSH => {
                if self.out.len() >= self.cap {
                    return Err(Error::Limit);
                }
                self.out.push(self.hit.take().ok_or(Error::Protocol)?);
                next = a;
            }
            FAIL => return Err(self.error.take().ok_or(Error::Protocol)?),
            DROP => {
                self.join = None;
                self.inner = 0;
                next = a
            }
            RETURN => return Ok(Step::Done),
            _ => return Err(Error::Protocol),
        }
        self.pc = next;
        Ok(Step::Run)
    }
}

async fn drive(source: &str, first: usize) -> Result<(Vec<usize>, Vec<(usize, usize)>)> {
    let p = lower(source)?;
    let mut f = Frame::new();
    let mut trace = vec![];
    loop {
        match f.step(&p)? {
            Step::Run => (),
            Step::Submit(group) => {
                let mut tasks = JoinSet::new();
                let (tx, rx) = oneshot::channel();
                let mut gate = Some(rx);
                for (lane, q) in p.pairs[group].clone().into_iter().enumerate() {
                    let wait = if lane == first { None } else { gate.take() };
                    tasks.spawn(async move {
                        if let Some(g) = wait {
                            g.await.unwrap()
                        }
                        let value = if q == "fixture_failure" {
                            Err(Error::Failed)
                        } else {
                            Ok(FILE.lines().position(|s| s.contains(&q)).map(|n| n + 1))
                        };
                        (lane, value)
                    });
                }
                let (lane, value) = tasks.join_next().await.unwrap().unwrap();
                trace.push((group, lane));
                f.receive(group, lane, value)?;
                let budget = (f.credits, f.fuel);
                f = f.restore();
                assert!(matches!(f.step(&p), Ok(Step::Pending)));
                assert_eq!(budget, (f.credits, f.fuel));
                tx.send(()).unwrap();
                let (lane, value) = tasks.join_next().await.unwrap().unwrap();
                trace.push((group, lane));
                f.receive(group, lane, value)?;
            }
            Step::Pending => return Err(Error::Protocol),
            Step::Done => return Ok((f.out, trace)),
        }
        // Simulate dropping the interpreter between every pair of instructions.
        f = f.restore();
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
}

#[test]
fn both_orders_match_compiled_rust_through_every_checkpoint() {
    rt().block_on(async {
        let expected = reference(&mut Host::default()).await.unwrap();
        for first in [0, 1] {
            let (out, trace) = drive(SOURCE, first).await.unwrap();
            assert_eq!(out, expected.lines);
            assert_eq!(
                trace,
                [(0, first), (0, 1 - first), (1, first), (1, 1 - first)]
            );
        }
    })
}

#[test]
fn invalid_back_edges_and_tag_flows_are_rejected() {
    for (pc, field, value) in [
        (6, 1, 6),
        (6, 1, 1),
        (8, 1, 4),
        (5, 2, 6),
        (5, 3, 4),
        (4, 1, 4),
        (1, 1, 1),
        (5, 1, 7),
        (2, 0, RETURN),
    ] {
        let mut p = lower(SOURCE).unwrap();
        p.code[pc][field] = value;
        assert!(verify(&p.code).is_err(), "{pc}:{field}");
    }
}

#[test]
fn break_drops_remaining_lanes_but_keeps_outer_collector() {
    let src = SOURCE
        .replace("shows_usage_by_default", "absent")
        .replace("missing_case", "reports_runtime_version")
        .replace("continue", "break");
    let (actual, trace) = rt().block_on(drive(&src, 1)).unwrap();
    let expected = run(&src, &mut Host::default()).unwrap();
    assert_eq!(actual, expected.lines);
    assert_eq!(trace.len(), 4);
}

#[test]
fn partial_join_rejects_duplicate_and_prior_iteration() {
    let p = lower(SOURCE).unwrap();
    let mut f = Frame::new();
    for group in 0..2 {
        while matches!(f.step(&p), Ok(Step::Run)) {}
        assert_eq!(f.pc, 3);
        f.receive(group, 1, Ok(None)).unwrap();
        f = f.restore();
        assert!(f.receive(group, 1, Ok(Some(99))).is_err());
        if group == 1 {
            assert!(f.receive(0, 0, Ok(None)).is_err())
        }
        f.receive(group, 0, Ok(Some(7))).unwrap();
    }
}

#[test]
fn failed_lane_and_full_collector_terminate() {
    for first in [0, 1] {
        for (src, reason) in [
            (
                SOURCE.replace("reports_runtime_version", "fixture_failure"),
                Error::Failed,
            ),
            (SOURCE.replace("collector(4)", "collector(1)"), Error::Limit),
        ] {
            assert_eq!(rt().block_on(drive(&src, first)), Err(reason));
        }
    }
}

#[test]
fn exhausted_budget_cannot_restart_or_admit_half_a_pair() {
    let p = lower(SOURCE).unwrap();
    let mut f = Frame::new();
    f.credits = 1;
    f.step(&p).unwrap();
    f.step(&p).unwrap();
    assert!(matches!(f.step(&p), Err(Error::Limit)));
    assert!(f.join.is_none());
    assert_eq!(f.credits, 1);
    assert!(matches!(f.restore().step(&p), Err(Error::Protocol)));
    let mut f = Frame::new();
    f.fuel = 0;
    assert!(matches!(f.step(&p), Err(Error::Limit)));
}

#[test]
fn resume_second_join_in_fresh_process() {
    const KEY: &str = "KAJI_FIXTURE_CHILD_FRAME";
    let p = lower(SOURCE).unwrap();
    let first = FILE
        .lines()
        .position(|s| s.contains("shows_usage_by_default"))
        .unwrap()
        + 1;
    let second = FILE
        .lines()
        .position(|s| s.contains("reports_runtime_version"))
        .unwrap()
        + 1;
    let last = FILE
        .lines()
        .position(|s| s.contains("rejects_extra_arguments"))
        .unwrap()
        + 1;
    if let Ok(raw) = std::env::var(KEY) {
        let mut f: Frame = serde_json::from_str(&raw).unwrap();
        assert!(matches!(f.step(&p), Ok(Step::Pending)));
        assert_eq!(f.out, [first, second]);
        assert_eq!(f.credits, 4);
        // Simulate a supervisor delivering the missing receipt after reattachment.
        f.receive(1, 0, Ok(None)).unwrap();
        loop {
            match f.step(&p).unwrap() {
                Step::Run => (),
                Step::Done => break,
                _ => panic!("unexpected redispatch or wait"),
            }
        }
        assert_eq!(f.out, [first, second, last]);
        assert_eq!(f.credits, 4);
        println!("restored second join");
        return;
    }
    let mut f = Frame::new();
    loop {
        match f.step(&p).unwrap() {
            Step::Run => (),
            Step::Submit(0) => {
                f.receive(0, 0, Ok(Some(first))).unwrap();
                f.receive(0, 1, Ok(Some(second))).unwrap();
            }
            Step::Submit(1) => {
                f.receive(1, 1, Ok(Some(last))).unwrap();
                break;
            }
            _ => panic!("unexpected state"),
        }
    }
    let snapshot = serde_json::to_string(&f).unwrap();
    drop(f);
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "loop_vm::resume_second_join_in_fresh_process",
            "--nocapture",
        ])
        .env_clear()
        .env(KEY, snapshot)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("restored second join"));
}
