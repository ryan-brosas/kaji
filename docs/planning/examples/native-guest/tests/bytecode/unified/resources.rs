//! Admission experiment for verified, trusted read-only fixtures.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tool {
    Read,
    Exists,
    Lookup,
}

#[derive(Debug, Default, Clone)]
struct Cost {
    calls: u32,
    fuel: u32,
    lanes: u32,
    bytes: u32,
    effects: BTreeSet<Tool>,
}

impl Cost {
    fn either(mut self, b: Self) -> Self {
        self.calls = self.calls.max(b.calls);
        self.fuel = self.fuel.max(b.fuel);
        self.lanes = self.lanes.max(b.lanes);
        self.bytes = self.bytes.max(b.bytes);
        self.effects.extend(b.effects);
        self
    }
}

// Logical payload accounting, not allocator or process RSS. Include a staging
// buffer while a result coexists with the current instruction's inputs.
pub(super) fn bytes(v: &Verified, pc: usize) -> u32 {
    let [op, d, _, _] = v.image.words[pc];
    let may = v.maps[pc].1;
    let slot = |k| match k {
        Bool => 1,
        Page => 1024,
        Out => 72,
        Pair => 16,
        Lanes => 32,
        Item => 16,
        Hit => 8,
    };
    let live: u32 = v
        .image
        .types
        .iter()
        .enumerate()
        .filter(|(i, _)| may & (1 << i) != 0)
        .map(|(_, k)| slot(*k))
        .sum();
    live + match op {
        1 | 4 | 6 | 7 | 9 | 10 => slot(v.image.types[d as usize]),
        8 => 32 + 2 * 128,
        _ => 0,
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct State {
    pc: usize,
    // Pair cursor offsets and remaining lane counts, indexed by register.
    counts: [usize; 32],
}

fn analyze(v: &Verified) -> Result<Cost> {
    fn visit(
        v: &Verified,
        mut state: State,
        depth: u32,
        memo: &mut BTreeMap<State, Option<Cost>>,
    ) -> Result<Cost> {
        if depth >= 128 {
            return Err("fuel");
        }
        if let Some(entry) = memo.get(&state) {
            return entry.clone().ok_or("cycle");
        }
        if memo.len() >= 4096 {
            return Err("analysis limit");
        }
        let key = state.clone();
        memo.insert(key.clone(), None);
        let pc = state.pc;
        let [op, a, b, c] = v.image.words[pc];
        let (d, s) = (a as usize, b as usize);
        state.pc += 1;
        let mut effect = None;
        let mut alternate = None;
        match op {
            1 => {
                effect = Some(if v.image.types[d] == Page {
                    Tool::Read
                } else {
                    Tool::Exists
                })
            }
            2 => alternate = Some(s),
            3 => state.pc = d,
            4 if v.image.types[d] == Lanes => {
                state.counts[d] = std::mem::take(&mut state.counts[s])
            }
            4 | 5 | 6 | 11 | 13 => {}
            7 => {
                let (start, end) = v.image.ranges[&a];
                if state.counts[d] == end - start {
                    state.counts[d] = 0;
                    state.pc = s
                } else {
                    state.counts[d] += 2;
                }
            }
            8 => {
                effect = Some(Tool::Lookup);
                state.counts[d] = 2;
            }
            9 => {
                if state.counts[s] == 0 {
                    state.pc = c.into()
                } else {
                    state.counts[s] -= 1
                }
            }
            10 => alternate = Some(c.into()),
            12 => state.counts[d] = 0,
            _ => return Err("unpriced opcode"),
        }
        let mut cost = if op == 5 {
            Cost::default()
        } else {
            visit(v, state.clone(), depth + 1, memo)?
        };
        if let Some(other) = alternate {
            state.pc = other;
            cost = cost.either(visit(v, state, depth + 1, memo)?)
        }
        if let Some(tool) = effect {
            let width = if tool == Tool::Lookup { 2 } else { 1 };
            cost.calls = cost.calls.checked_add(width).ok_or("overflow")?;
            cost.lanes = cost.lanes.max(width);
            cost.effects.insert(tool);
        }
        cost.fuel = cost.fuel.checked_add(1).ok_or("overflow")?;
        cost.bytes = cost.bytes.max(bytes(v, pc));
        memo.insert(key, Some(cost.clone()));
        Ok(cost)
    }
    visit(
        v,
        State {
            pc: 0,
            counts: [0; 32],
        },
        0,
        &mut BTreeMap::new(),
    )
}

pub(super) struct Limits {
    calls: u32,
    pub(super) fuel: u32,
    lanes: u32,
    pub(super) bytes: u32,
    snapshot: &'static str,
    allowed: BTreeSet<Tool>,
}
impl Limits {
    fn grant(&self, tool: Tool) -> Result<()> {
        if self.snapshot != "cli-fixture" || !self.allowed.contains(&tool) {
            return Err("denied");
        }
        Ok(())
    }
    fn admit(&self, v: &Verified) -> Result<Cost> {
        let cost = analyze(v)?;
        for tool in &cost.effects {
            self.grant(*tool)?
        }
        if cost.calls > self.calls {
            return Err("calls");
        }
        if cost.lanes > self.lanes {
            return Err("lanes");
        }
        if cost.bytes > self.bytes {
            return Err("memory");
        }
        if cost.fuel > self.fuel.min(128) {
            return Err("fuel");
        }
        Ok(cost)
    }
    pub(super) fn authorize(&self, req: &Request) -> Result<()> {
        self.grant(match req {
            Request::Lookup(_) => Tool::Lookup,
            Request::Exists(_) => Tool::Exists,
            Request::Read(_) => Tool::Read,
        })
    }
    pub(super) fn reserve(
        &self,
        tx: &rusqlite::Transaction<'_>,
        requests: &[Request],
    ) -> Result<()> {
        for req in requests {
            self.authorize(req)?
        }
        let used: u32 = tx
            .query_row("SELECT count(*) FROM ops", [], |row| row.get(0))
            .map_err(|_| "ledger")?;
        let width = u32::try_from(requests.len()).map_err(|_| "overflow")?;
        if width > self.lanes {
            return Err("lanes");
        }
        if used.checked_add(width).ok_or("overflow")? > self.calls {
            return Err("calls");
        }
        Ok(())
    }
}

pub(super) fn admitted_fixture(v: &Verified) -> Limits {
    let l = limits();
    l.admit(v).unwrap();
    l
}

fn limits() -> Limits {
    Limits {
        calls: 4,
        lanes: 2,
        fuel: 128,
        bytes: 4096,
        snapshot: "cli-fixture",
        allowed: [Tool::Lookup].into(),
    }
}
fn run(v: &Verified, limits: &Limits, reverse: bool) -> Result<(V, u32, u32)> {
    limits.admit(v)?;
    let mut db = open(Path::new(":memory:"), v);
    loop {
        let f = load(&db).1;
        if let Some(out) = f.done {
            let used = db
                .query_row("SELECT count(*) FROM ops", [], |r| r.get(0))
                .unwrap();
            return Ok((out, 128 - f.fuel, used));
        }
        step(&mut db, v, Some(limits), reverse)?;
    }
}

#[test]
fn cost_bounds_and_completion_order() {
    let v = frontend::compile(LOOP).unwrap();
    let mut l = limits();
    let c = l.admit(&v).unwrap();
    println!("{c:?}");
    assert_eq!((c.calls, c.lanes), (4, 2));
    l.fuel = c.fuel;
    l.bytes = c.bytes;
    let a = run(&v, &l, true).unwrap();
    assert_eq!(a, run(&v, &l, false).unwrap());
    assert_eq!((c.fuel, c.bytes, a.1), (40, 376, 38));
    assert_eq!(a.2, 4);
}
#[test]
fn reject_each_dimension_before_execution() {
    let v = frontend::compile(LOOP).unwrap();
    let c = analyze(&v).unwrap();
    for (l, reason) in [
        (
            Limits {
                calls: 3,
                ..limits()
            },
            "calls",
        ),
        (
            Limits {
                lanes: 1,
                ..limits()
            },
            "lanes",
        ),
        (
            Limits {
                bytes: c.bytes - 1,
                ..limits()
            },
            "memory",
        ),
        (
            Limits {
                fuel: c.fuel - 1,
                ..limits()
            },
            "fuel",
        ),
        (
            Limits {
                snapshot: "different",
                ..limits()
            },
            "denied",
        ),
    ] {
        assert_eq!(l.admit(&v).unwrap_err(), reason)
    }
}
#[test]
fn exclusive_branches_share_budget_but_require_both_grants() {
    let v = frontend::compile(
        r#"{Ok(if kaji.exists("fn ").await? {kaji.read(1).await?} else {kaji.read(2).await?})}"#,
    )
    .unwrap();
    let mut l = Limits {
        calls: 2,
        allowed: [Tool::Exists].into(),
        ..limits()
    };
    assert_eq!(l.admit(&v).unwrap_err(), "denied");
    l.allowed.insert(Tool::Read);
    assert_eq!(l.admit(&v).unwrap().calls, 2);
    assert_eq!(run(&v, &l, true).unwrap().2, 2);
}
#[test]
fn live_group_denial_rolls_back_and_revocation_keeps_reservations() {
    let v = frontend::compile(LOOP).unwrap();
    let mut db = open(Path::new(":memory:"), &v);
    let mut l = limits();
    l.admit(&v).unwrap();
    while v.image.words[load(&db).1.pc][0] != 8 {
        step(&mut db, &v, Some(&l), true).unwrap();
    }
    let before = load(&db).0;
    l.calls = 1;
    assert_eq!(step(&mut db, &v, Some(&l), true), Err("calls"));
    assert_eq!(load(&db).0, before);
    let count = |db: &Connection| {
        db.query_row("SELECT count(*) FROM ops", [], |r| r.get::<_, u32>(0))
            .unwrap()
    };
    assert_eq!(count(&db), 0);
    l.calls = 4;
    step(&mut db, &v, Some(&l), true).unwrap();
    step(&mut db, &v, Some(&l), true).unwrap();
    l.allowed.clear();
    assert_eq!(step(&mut db, &v, Some(&l), true), Err("denied"));
    assert_eq!(count(&db), 2);
    assert_eq!(
        db.query_row("SELECT count(receipt) FROM ops", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        1
    );
}

#[test]
fn early_exit_does_not_refund_admitted_lanes() {
    let v = frontend::compile(&LOOP.replace("continue", "break")).unwrap();
    let (_, fuel, used) = run(&v, &limits(), true).unwrap();
    assert_eq!(used, 4);
    assert!(fuel < 38);
}

#[test]
fn capacity_error_retains_paid_reads() {
    let v = frontend::compile(&LOOP.replace("collector(4)", "collector(2)")).unwrap();
    let l = limits();
    l.admit(&v).unwrap();
    let mut db = open(Path::new(":memory:"), &v);
    loop {
        if let Err(err) = step(&mut db, &v, Some(&l), true) {
            assert_eq!(err, "capacity");
            break;
        }
    }
    assert_eq!(
        db.query_row("SELECT count(receipt) FROM ops", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        4
    );
}

#[test]
fn reopening_a_frame_preserves_spent_call_credits() {
    let v = frontend::compile(LOOP).unwrap();
    let mut l = limits();
    l.admit(&v).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "kaji-credits-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("db");
    {
        let mut db = open(&path, &v);
        while load(&db).1.ordinal == 0 {
            step(&mut db, &v, Some(&l), true).unwrap();
        }
    }
    {
        let mut db = open(&path, &v);
        l.calls = 3;
        while v.image.words[load(&db).1.pc][0] != 8 || load(&db).1.pending.is_some() {
            step(&mut db, &v, Some(&l), false).unwrap();
        }
        assert_eq!(step(&mut db, &v, Some(&l), false), Err("calls"));
        assert_eq!(load(&db).1.ordinal, 1);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
