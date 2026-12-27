//! Trusted fixtures. A single register machine with SQLite-backed transitions.
#[path = "unified/async_runtime.rs"]
mod async_runtime;
#[path = "unified/frontend.rs"]
mod frontend;
#[path = "unified/resources.rs"]
mod resources;
use super::{FILE, Ir, SOURCE, Ty};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, path::Path};

const LOOP: &str = include_str!("../../collection-guest.rs");
type Result<T> = std::result::Result<T, &'static str>;
#[derive(Clone, Copy, Serialize, Debug, PartialEq)]
enum Kind {
    Bool,
    Page,
    Out,
    Pair,
    Lanes,
    Item,
    Hit,
}
use Kind::*;
type R = u8;
#[derive(Clone, Copy)]
enum Op {
    Call(R, u8),
    Choose(R, u8),
    Jump(u8),
    Assign(R, R),
    Return(R),
    New(R, u8),
    PairAt(R, u8),
    Join(R, R),
    Next(R, R, u8),
    Match(R, R, u8),
    Push(R, R),
    Drop(R),
    ClearBool(R),
}
struct Plan {
    types: Vec<Kind>,
    pool: Vec<String>,
    ranges: std::collections::BTreeMap<R, (usize, usize)>,
    code: Vec<Op>,
    output: Kind,
}

fn branch(src: &str) -> Result<Plan> {
    let b = super::lower(src)?;
    if b.code.len() > 128 {
        return Err("too long");
    }
    let types = b
        .types
        .iter()
        .map(|t| if *t == Ty::Page { Page } else { Bool })
        .collect();
    let code = b
        .code
        .into_iter()
        .map(|op| match op {
            Ir::Read(r, n) | Ir::Exists(r, n) => Op::Call(r.id, n),
            Ir::Assign(d, s) => Op::Assign(d.id, s.id),
            Ir::Unless(c, t) => Op::Choose(c.id, t as u8),
            Ir::Jump(t) => Op::Jump(t as u8),
            Ir::Return(r) => Op::Return(r.id),
        })
        .collect();
    Ok(Plan {
        types,
        pool: b.constants,
        ranges: Default::default(),
        code,
        output: Page,
    })
}

mod collection {
    use syn::{Block, Expr, Lit, Stmt};
    enum Error {
        Invalid,
        Limit,
    }
    type Result<T> = std::result::Result<T, Error>;
    include!("../support/collection_frontend.rs");

    pub(super) fn plan(src: &str) -> super::Result<super::Plan> {
        use super::{Kind::*, Op, Plan as Program};
        let p = compile(src).map_err(|_| "collection syntax")?;
        Ok(Program {
            types: vec![Out, Pair, Lanes, Item, Hit],
            ranges: [(1, (0, 2 * p.pairs.len()))].into(),
            pool: p.pairs.into_iter().flatten().collect(),
            output: Out,
            code: vec![
                Op::New(0, p.cap as u8),
                Op::PairAt(1, 9),
                Op::Join(2, 1),
                Op::Next(3, 2, 7),
                Op::Match(4, 3, if p.break_on_miss { 7 } else { 3 }),
                Op::Push(0, 4),
                Op::Jump(3),
                Op::Drop(2),
                Op::Jump(1),
                Op::Return(0),
            ],
        })
    }
}

#[derive(Serialize, Clone)]
struct Image {
    types: Vec<Kind>,
    pool: Vec<String>,
    ranges: std::collections::BTreeMap<R, (usize, usize)>,
    words: Vec<[u8; 4]>,
    output: Kind,
}
fn assemble(plan: Plan) -> Image {
    use Op::*;
    let words = plan
        .code
        .into_iter()
        .map(|op| match op {
            Call(d, n) => [1, d, n, 0],
            Choose(r, t) => [2, r, t, 0],
            Jump(t) => [3, t, 0, 0],
            Assign(d, s) => [4, d, s, 0],
            Return(r) => [5, r, 0, 0],
            New(d, n) => [6, d, n, 0],
            PairAt(d, t) => [7, d, t, 0],
            Join(d, s) => [8, d, s, 0],
            Next(d, s, t) => [9, d, s, t],
            Match(d, s, t) => [10, d, s, t],
            Push(d, s) => [11, d, s, 0],
            Drop(s) => [12, s, 0, 0],
            ClearBool(s) => [13, s, 0, 0],
        })
        .collect();
    Image {
        types: plan.types,
        pool: plan.pool,
        ranges: plan.ranges,
        words,
        output: plan.output,
    }
}

struct Verified {
    image: Image,
    maps: Vec<(u32, u32)>,
}
fn verify(image: Image) -> Result<Verified> {
    let n = image.words.len();
    if !(1..=128).contains(&n) || image.types.len() > 32 {
        return Err("layout");
    }
    for (pc, word) in image.words.iter().enumerate() {
        let target = match *word {
            [7, d, t, _] => {
                let &(start, end) = image.ranges.get(&d).ok_or("missing range")?;
                if start >= end || end > image.pool.len() || !(end - start).is_multiple_of(2) {
                    return Err("unpaired query");
                }
                Some(t)
            }
            [2, _, t, _] => Some(t),
            [3, t, _, _] => Some(t),
            [9 | 10, _, _, t] => Some(t),
            _ => None,
        };
        if let Some(t) = target
            && t as usize <= pc
            && !(matches!(word[0], 3 | 10) && matches!(image.words[t as usize][0], 7 | 9))
        {
            return Err("non-cursor back edge");
        }
    }
    let ty = |r: u8| image.types.get(r as usize).copied().ok_or("register");
    let bit = |r: u8, k: Kind| {
        if ty(r)? == k {
            Ok(1u32 << r)
        } else {
            Err("type")
        }
    };
    // Must own on all paths, may own on any path.
    let mut maps = vec![None; n];
    let mut q = VecDeque::from([(0usize, 0u32, 0u32)]);
    while let Some((pc, must, may)) = q.pop_front() {
        if pc >= n {
            return Err("target");
        }
        let (old_all, old_any) = maps[pc].unwrap_or((u32::MAX, 0));
        let (all, any) = (must & old_all, may | old_any);
        if maps[pc] == Some((all, any)) {
            continue;
        }
        maps[pc] = Some((all, any));
        let read = |r, k| -> Result<u32> {
            let mask = bit(r, k)?;
            if all & mask == 0 {
                return Err("not owned");
            }
            Ok(mask)
        };
        let fresh = |r, k| -> Result<u32> {
            let mask = bit(r, k)?;
            if any & mask != 0 {
                return Err("still owned");
            }
            Ok(mask)
        };
        let mut edge = |to: usize, take: u32, give: u32| {
            q.push_back((to, (all & !take) | give, (any & !take) | give))
        };
        let next = pc + 1;
        match image.words[pc] {
            [1, d, x, 0]
                if (ty(d)? == Page && x > 0)
                    || (ty(d)? == Bool && (x as usize) < image.pool.len()) =>
            {
                edge(next, 0, fresh(d, ty(d)?)?)
            }
            [2, r, t, 0] => {
                read(r, Bool)?;
                edge(next, 0, 0);
                edge(t.into(), 0, 0)
            }
            [3, t, 0, 0] => edge(t.into(), 0, 0),
            [4, d, s, 0] => {
                let k = ty(s)?;
                let src = read(s, k)?;
                edge(next, if k == Bool { 0 } else { src }, fresh(d, k)?)
            }
            [5, r, 0, 0] => {
                read(r, image.output)?;
            }
            [6, d, 1..=8, 0] => edge(next, 0, fresh(d, Out)?),
            [7, d, t, 0] => {
                edge(next, 0, fresh(d, Pair)?);
                edge(t.into(), 0, 0)
            }
            [8, d, s, 0] => edge(next, read(s, Pair)?, fresh(d, Lanes)?),
            [9, d, s, t] => {
                read(s, Lanes)?;
                edge(next, 0, fresh(d, Item)?);
                edge(t.into(), 0, 0)
            }
            [10, d, s, t] => {
                let item = read(s, Item)?;
                edge(next, item, fresh(d, Hit)?);
                edge(t.into(), item, 0)
            }
            [11, d, s, 0] => {
                read(d, Out)?;
                edge(next, read(s, Hit)?, 0)
            }
            [12, s, 0, 0] => edge(next, read(s, ty(s)?)?, 0),
            [13, s, 0, 0] => edge(next, bit(s, Bool)?, 0),
            _ => return Err("opcode"),
        }
    }
    let maps = maps
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or("unreachable")?;
    Ok(Verified { image, maps })
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
enum V {
    Flag(bool),
    Text(String),
    List(usize, Vec<usize>),
    Queries(usize),
    Rows(VecDeque<Option<usize>>),
    Row(Option<usize>),
    Line(usize),
}
impl V {
    fn kind(&self) -> Kind {
        match self {
            Self::Flag(_) => Bool,
            Self::Text(_) => Page,
            Self::List(..) => Out,
            Self::Queries(_) => Pair,
            Self::Rows(_) => Lanes,
            Self::Row(_) => Item,
            Self::Line(_) => Hit,
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Pending {
    group: usize,
    width: usize,
}
#[derive(Serialize, Deserialize)]
struct Frame {
    pc: usize,
    cursors: Vec<usize>,
    ordinal: usize,
    fuel: u32,
    regs: Vec<Option<V>>,
    pending: Option<Pending>,
    done: Option<V>,
}
impl Frame {
    fn validate(&self, v: &Verified) {
        let (must, may) = v.maps[self.pc];
        assert_eq!(self.regs.len(), v.image.types.len());
        let mut live = 0u32;
        for (i, r) in self.regs.iter().enumerate() {
            if let Some(x) = r {
                assert_eq!(x.kind(), v.image.types[i]);
                live |= 1 << i;
            }
        }
        assert_eq!(live & must, must);
        assert_eq!(live & !may, 0);
    }
}
#[derive(Serialize, Deserialize)]
enum Request {
    Read(u8),
    Exists(String),
    Lookup(String),
}
fn host(req: Request) -> V {
    match req {
        Request::Read(n) => V::Text(FILE.lines().nth(n as usize - 1).unwrap().into()),
        Request::Exists(q) => V::Flag(FILE.contains(&q)),
        Request::Lookup(q) => V::Row(FILE.lines().position(|s| s.contains(&q)).map(|i| i + 1)),
    }
}

fn open(path: &Path, v: &Verified) -> Connection {
    let mut db = Connection::open(path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS vm(id INTEGER PRIMARY KEY CHECK(id=1),image TEXT,revision INTEGER,frame TEXT);
        CREATE TABLE IF NOT EXISTS ops(g INTEGER,l INTEGER,request TEXT,receipt TEXT,PRIMARY KEY(g,l));
        CREATE TABLE IF NOT EXISTS events(revision INTEGER PRIMARY KEY,kind TEXT);").unwrap();
    let f = Frame {
        pc: 0,
        cursors: vec![0; v.image.types.len()],
        ordinal: 0,
        fuel: 128,
        regs: vec![None; v.image.types.len()],
        pending: None,
        done: None,
    };
    let image = serde_json::to_string(&v.image).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute(
        "INSERT OR IGNORE INTO vm VALUES(1,?,0,?)",
        params![image, serde_json::to_string(&f).unwrap()],
    )
    .unwrap();
    assert_eq!(
        tx.query_row("SELECT image FROM vm", [], |r| r.get::<_, String>(0))
            .unwrap(),
        image
    );
    tx.commit().unwrap();
    db
}
fn load(db: &Connection) -> (usize, Frame) {
    let (rev, raw): (usize, String) = db
        .query_row("SELECT revision,frame FROM vm", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    (rev, serde_json::from_str(&raw).unwrap())
}
fn cut(at: &str, kind: &str, rev: usize) {
    if std::env::var("KAJI_TEST_CUT").ok().as_deref() == Some(&format!("{at}-{kind}-{rev}")) {
        std::process::exit(71)
    }
}

// One transition per transaction. Only repeatable reads may be evaluated before the CAS.
fn tick(db: &mut Connection, v: &Verified) -> String {
    // Existing trusted fixtures use the original unrestricted test host.
    step(db, v, None, true).unwrap()
}

fn step(
    db: &mut Connection,
    v: &Verified,
    limits: Option<&resources::Limits>,
    reverse: bool,
) -> Result<String> {
    let (rev, f) = load(db);
    assert!(f.done.is_none());
    f.validate(v);
    let mut reply = None;
    if let Some(p) = &f.pending {
        for i in 0..p.width {
            let lane = if reverse { p.width - 1 - i } else { i };
            let (req, receipt): (String, Option<String>) = db
                .query_row(
                    "SELECT request,receipt FROM ops WHERE g=? AND l=?",
                    params![p.group, lane],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            if receipt.is_none() {
                let request: Request = serde_json::from_str(&req).unwrap();
                if let Some(limits) = limits {
                    limits.authorize(&request)?;
                    if let Request::Read(n) = &request {
                        let line = FILE.lines().nth(usize::from(*n) - 1).ok_or("line")?;
                        if line.len() > 1024 {
                            return Err("response");
                        }
                    }
                }
                reply = Some((p.group, lane, host(request)));
                break;
            }
        }
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    commit_step(tx, v, limits, rev, f, reply)
}

// Both the inline oracle and supervised worker commit the same VM transitions.
fn commit_step(
    tx: rusqlite::Transaction<'_>,
    v: &Verified,
    limits: Option<&resources::Limits>,
    rev: usize,
    mut f: Frame,
    reply: Option<(usize, usize, V)>,
) -> Result<String> {
    let image = &v.image;
    let [op, a, b, c] = image.words[f.pc];
    let (x, y) = (a as usize, b as usize);
    let kind;
    if let Some((group, lane, value)) = reply {
        kind = "receipt";
        assert_eq!(
            tx.execute(
                "UPDATE ops SET receipt=? WHERE g=? AND l=? AND receipt IS NULL",
                params![serde_json::to_string(&value).unwrap(), group, lane]
            )
            .unwrap(),
            1
        );
    } else if let Some(p) = f.pending.take() {
        kind = "resume";
        let mut rows = vec![];
        for lane in 0..p.width {
            let s: String = tx
                .query_row(
                    "SELECT receipt FROM ops WHERE g=? AND l=?",
                    params![p.group, lane],
                    |r| r.get(0),
                )
                .unwrap();
            rows.push(serde_json::from_str::<V>(&s).unwrap());
        }
        let result = if op == 8 {
            f.regs[y].take().unwrap();
            V::Rows(
                rows.into_iter()
                    .map(|r| match r {
                        V::Row(n) => n,
                        _ => panic!(),
                    })
                    .collect(),
            )
        } else {
            rows.pop().unwrap()
        };
        assert_eq!(result.kind(), image.types[x]);
        f.regs[x] = Some(result);
        f.pc += 1;
    } else {
        if let Some(limits) = limits {
            if 128 - f.fuel >= limits.fuel {
                return Err("fuel");
            }
            if resources::bytes(v, f.pc) > limits.bytes {
                return Err("memory");
            }
        }
        f.fuel = f.fuel.checked_sub(1).ok_or("fuel")?;
        let mut next = f.pc + 1;
        kind = match op {
            1 | 8 => {
                let requests = if op == 8 {
                    let Some(V::Queries(i)) = f.regs[y] else {
                        panic!()
                    };
                    image.pool[i..i + 2]
                        .iter()
                        .cloned()
                        .map(Request::Lookup)
                        .collect()
                } else if image.types[x] == Bool {
                    vec![Request::Exists(image.pool[y].clone())]
                } else {
                    vec![Request::Read(b)]
                };
                if let Some(limits) = limits {
                    limits.reserve(&tx, &requests)?;
                }
                f.pending = Some(Pending {
                    group: f.ordinal,
                    width: requests.len(),
                });
                for (lane, req) in requests.into_iter().enumerate() {
                    tx.execute(
                        "INSERT INTO ops VALUES(?,?,?,NULL)",
                        params![f.ordinal, lane, serde_json::to_string(&req).unwrap()],
                    )
                    .unwrap();
                }
                f.ordinal += 1;
                next = f.pc;
                "reserve"
            }
            2 => {
                if f.regs[x] == Some(V::Flag(false)) {
                    next = y
                }
                "branch"
            }
            3 => {
                next = x;
                "jump"
            }
            4 => {
                f.regs[x] = if image.types[y] == Bool {
                    f.regs[y].clone()
                } else {
                    f.regs[y].take()
                };
                "assign"
            }
            5 => {
                f.done = f.regs[x].take();
                "return"
            }
            6 => {
                f.regs[x] = Some(V::List(y, vec![]));
                "new"
            }
            7 => {
                let (start, end) = image.ranges[&a];
                let pos = start + f.cursors[x];
                if pos == end {
                    f.cursors[x] = 0;
                    next = y
                } else {
                    f.regs[x] = Some(V::Queries(pos));
                    f.cursors[x] += 2;
                }
                "pair"
            }
            9 => {
                let Some(V::Rows(rows)) = &mut f.regs[y] else {
                    panic!()
                };
                if let Some(item) = rows.pop_front() {
                    f.regs[x] = Some(V::Row(item))
                } else {
                    next = c.into()
                }
                "next"
            }
            10 => {
                let Some(V::Row(row)) = f.regs[y].take() else {
                    panic!()
                };
                if let Some(line) = row {
                    f.regs[x] = Some(V::Line(line))
                } else {
                    next = c.into()
                }
                "match"
            }
            11 => {
                let Some(V::Line(line)) = f.regs[y].take() else {
                    panic!()
                };
                let Some(V::List(cap, hits)) = &mut f.regs[x] else {
                    panic!()
                };
                if hits.len() >= *cap {
                    return Err("capacity");
                }
                hits.push(line);
                "push"
            }
            12 | 13 => {
                f.regs[x] = None;
                "drop"
            }
            _ => unreachable!(),
        };
        if f.done.is_none() {
            f.pc = next
        }
    }
    assert_eq!(
        tx.execute(
            "UPDATE vm SET revision=revision+1,frame=? WHERE revision=?",
            params![serde_json::to_string(&f).unwrap(), rev]
        )
        .unwrap(),
        1
    );
    tx.execute("INSERT INTO events VALUES(?,?)", params![rev + 1, kind])
        .unwrap();
    cut("before", kind, rev + 1);
    tx.commit().unwrap();
    cut("after", kind, rev + 1);
    Ok(format!("{kind}-{}", rev + 1))
}

fn finish(db: &mut Connection, v: &Verified) -> (V, Vec<String>) {
    let mut trace = vec![];
    loop {
        if let Some(value) = load(db).1.done {
            return (value, trace);
        }
        trace.push(tick(db, v));
    }
}

#[test]
fn same_vm_for_both_frontends() {
    for (src, line) in [
        (SOURCE, 28),
        (&SOURCE.replace("fn rejects_extra_arguments", "absent"), 1),
    ] {
        let v = verify(assemble(branch(src).unwrap())).unwrap();
        let mut db = open(Path::new(":memory:"), &v);
        assert_eq!(
            finish(&mut db, &v).0,
            V::Text(FILE.lines().nth(line - 1).unwrap().into())
        );
    }
    let v = verify(assemble(collection::plan(LOOP).unwrap())).unwrap();
    let mut db = open(Path::new(":memory:"), &v);
    let expected = [
        "fn shows_usage_by_default() {",
        "fn reports_runtime_version() {",
        "fn rejects_extra_arguments() {",
    ]
    .into_iter()
    .map(|signature| FILE.lines().position(|line| line == signature).unwrap() + 1)
    .collect();
    assert_eq!(finish(&mut db, &v).0, V::List(4, expected));
}

#[test]
fn fixed_point_rejects_moves_and_temporary_leaks() {
    assert!(
        verify(assemble(
            branch(&SOURCE.replace("Ok(page)", "Ok(fallback)")).unwrap()
        ))
        .is_err()
    );
    let mut p = collection::plan(LOOP).unwrap();
    p.code[5] = Op::Drop(0); // removes the collector before returning to the header
    assert!(verify(assemble(p)).is_err());
    let mut p = collection::plan(LOOP).unwrap();
    p.code[7] = Op::Jump(1); // leaves the previous lanes live at redefinition
    assert!(verify(assemble(p)).is_err());
    let mut p = collection::plan(LOOP).unwrap();
    p.code[4] = Op::Match(4, 3, 5); // miss path has no hit to push
    assert!(verify(assemble(p)).is_err());
}

#[test]
fn stale_revision_cannot_append() {
    let v = verify(assemble(branch(SOURCE).unwrap())).unwrap();
    let mut db = open(Path::new(":memory:"), &v);
    let (old, _) = load(&db);
    tick(&mut db, &v);
    assert_eq!(
        db.execute("UPDATE vm SET frame='stale' WHERE revision=?", [old])
            .unwrap(),
        0
    );
    assert_eq!(load(&db).0, 1);
}

#[test]
fn crash_matrix() {
    let v = frontend::compile(LOOP).unwrap();
    if let Some(path) = std::env::var_os("KAJI_FIXTURE_DB") {
        let mut db = open(Path::new(&path), &v);
        finish(&mut db, &v);
        panic!("missed requested cut")
    }
    let mut baseline = open(Path::new(":memory:"), &v);
    let (expected, steps) = finish(&mut baseline, &v);
    let dir = std::env::temp_dir().join(format!(
        "kaji-vm-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    for (index, step) in steps.iter().enumerate() {
        for side in ["before", "after"] {
            let path = dir.join(format!("{side}-{index}.sqlite"));
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "unified::crash_matrix"])
                .env_clear()
                .env("KAJI_FIXTURE_DB", &path)
                .env("KAJI_TEST_CUT", format!("{side}-{step}"))
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(71), "{side}-{step}");
            let mut db = open(&path, &v);
            let committed = index + usize::from(side == "after");
            assert_eq!(load(&db).0, committed);
            let (value, suffix) = finish(&mut db, &v);
            assert_eq!(value, expected);
            assert_eq!(suffix, steps[committed..]);
            assert_eq!(
                db.query_row(
                    "SELECT count(*) FROM ops WHERE receipt IS NOT NULL",
                    [],
                    |r| r.get::<_, usize>(0)
                )
                .unwrap(),
                4
            );
            assert_eq!(
                db.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, usize>(0))
                    .unwrap(),
                steps.len()
            );
            assert_eq!(
                db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "ok"
            );
        }
    }
    println!(
        "{} transitions, {} abrupt exits",
        steps.len(),
        steps.len() * 2
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn branch_after_join_uses_same_register_file_and_call_ordinals() {
    for (query, expected) in [(0, 3), (2, 0)] {
        let mut p = collection::plan(LOOP).unwrap();
        p.types.push(Bool);
        p.code.pop();
        p.code.extend([
            Op::Call(5, query),
            Op::Choose(5, 12),
            Op::Return(0),
            Op::Drop(0),
            Op::New(0, 4),
            Op::Return(0),
        ]);
        let v = verify(assemble(p)).unwrap();
        let mut db = open(Path::new(":memory:"), &v);
        let V::List(_, hits) = finish(&mut db, &v).0 else {
            panic!()
        };
        assert_eq!(hits.len(), expected);
        assert_eq!(load(&db).1.ordinal, 3);
        assert_eq!(
            db.query_row("SELECT count(*) FROM ops", [], |r| r.get::<_, usize>(0))
                .unwrap(),
            5
        );
    }
}

#[test]
fn reject_uneven_pairs_and_non_cursor_back_edges() {
    let mut p = collection::plan(LOOP).unwrap();
    p.pool.pop();
    assert!(verify(assemble(p)).is_err());
    let mut p = collection::plan(LOOP).unwrap();
    p.code[6] = Op::Jump(6);
    assert!(verify(assemble(p)).is_err());
}
