//! Trusted read-only fixture. One SQLite authority, one coordinator per epoch.
//! Gates force a completion order without wall-clock sleeps.
#[path = "migration.rs"]
mod migration;
use super::*;
use rusqlite::Transaction;
use std::{collections::BTreeMap, num::NonZeroUsize};
use tokio::{runtime::Builder, sync::oneshot, task::JoinSet};

fn attach(path: &Path, v: &Verified) -> Connection {
    let db = open(path, v);
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS owner(id INTEGER PRIMARY KEY CHECK(id=1),
         epoch INTEGER, phase TEXT);
         INSERT OR IGNORE INTO owner VALUES(1,1,'running');",
    )
    .unwrap();
    db
}

fn begin(db: &mut Connection, epoch: u32, evidence: bool) -> Result<Transaction<'_>> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let (current, phase): (u32, String) = tx
        .query_row("SELECT epoch,phase FROM owner", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    if current != epoch {
        return Err("fenced");
    }
    match phase.as_str() {
        "running" => Ok(tx),
        "cancelled" if evidence => Ok(tx),
        "cancelled" => Err("cancelled"),
        "frozen" => Err("frozen"),
        _ => Err("blocked"),
    }
}

fn close_gate(db: &mut Connection, epoch: u32, phase: &str) -> Result<()> {
    assert!(matches!(phase, "frozen" | "cancelled"));
    let tx = begin(db, epoch, false)?;
    if load(&tx).1.done.is_some() {
        return Err("finished");
    }
    tx.execute("UPDATE owner SET phase=?", [phase]).unwrap();
    tx.commit().unwrap();
    Ok(())
}

fn claim(db: &Connection, previous: u32) -> Result<u32> {
    let next = previous.checked_add(1).ok_or("epoch overflow")?;
    let changed = db
        .execute(
            "UPDATE owner SET epoch=?, phase='running' WHERE epoch=? AND phase='frozen'",
            params![next, previous],
        )
        .unwrap();
    (changed == 1).then_some(next).ok_or("fenced")
}

#[derive(Debug, PartialEq)]
enum Slice {
    Yield,
    Park,
    Done(V),
}

fn quantum(
    db: &mut Connection,
    v: &Verified,
    limits: &resources::Limits,
    epoch: u32,
    budget: NonZeroUsize,
) -> Result<Slice> {
    for _ in 0..budget.get() {
        let tx = begin(db, epoch, false)?;
        let (rev, frame) = load(&tx);
        if let Some(out) = frame.done {
            return Ok(Slice::Done(out));
        }
        frame.validate(v);
        if let Some(p) = &frame.pending {
            let ready: usize = tx
                .query_row("SELECT count(receipt) FROM ops WHERE g=?", [p.group], |r| {
                    r.get(0)
                })
                .unwrap();
            if ready != p.width {
                return Ok(Slice::Park);
            }
        }
        commit_step(tx, v, Some(limits), rev, frame, None)?;
    }
    let frame = load(db).1;
    Ok(if let Some(out) = frame.done {
        Slice::Done(out)
    } else if frame.pending.is_some() {
        Slice::Park
    } else {
        Slice::Yield
    })
}

#[derive(Clone)]
struct Reply {
    epoch: u32,
    group: usize,
    lane: usize,
    value: V,
}

fn settle(db: &mut Connection, v: &Verified, reply: Reply) -> Result<bool> {
    let tx = begin(db, reply.epoch, true)?;
    let (rev, frame) = load(&tx);
    let Reply {
        group, lane, value, ..
    } = reply;
    let prior: Option<String> = tx
        .query_row(
            "SELECT receipt FROM ops WHERE g=? AND l=?",
            params![group, lane],
            |r| r.get(0),
        )
        .map_err(|_| "unknown lane")?;
    if let Some(raw) = prior {
        return if serde_json::from_str::<V>(&raw).unwrap() == value {
            Ok(false)
        } else {
            tx.execute("UPDATE owner SET phase='blocked' WHERE phase='running'", [])
                .unwrap();
            tx.commit().unwrap();
            Err("conflicting receipt")
        };
    }
    let pending = frame.pending.as_ref().ok_or("no pending group")?;
    if pending.group != group || lane >= pending.width || value.kind() != Item {
        return Err("invalid receipt");
    }
    frame.validate(v);
    commit_step(tx, v, None, rev, frame, Some((group, lane, value)))?;
    Ok(true)
}

// Only the coordinator can open a group. It owns every child until joined.
struct Group {
    tasks: JoinSet<Reply>,
    gates: BTreeMap<usize, oneshot::Sender<()>>,
}

impl Group {
    fn start(db: &mut Connection, limits: &resources::Limits, epoch: u32) -> Result<Self> {
        let tx = begin(db, epoch, false)?;
        let pending = load(&tx).1.pending.ok_or("no pending group")?;
        let group = pending.group;
        let mut work = vec![];
        for lane in 0..pending.width {
            let (raw, receipt): (String, Option<String>) = tx
                .query_row(
                    "SELECT request,receipt FROM ops WHERE g=? AND l=?",
                    params![group, lane],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            if receipt.is_none() {
                let request = serde_json::from_str(&raw).unwrap();
                limits.authorize(&request)?;
                assert!(matches!(request, Request::Lookup(_)));
                work.push((lane, request));
            }
        }
        tx.commit().unwrap();
        let mut tasks = JoinSet::new();
        let mut gates = BTreeMap::new();
        for (lane, request) in work {
            let (send, receive) = oneshot::channel();
            gates.insert(lane, send);
            tasks.spawn(async move {
                receive.await.unwrap();
                Reply {
                    epoch,
                    group,
                    lane,
                    value: host(request),
                }
            });
        }
        Ok(Self { tasks, gates })
    }

    async fn release(&mut self, lane: usize) -> Reply {
        self.gates.remove(&lane).unwrap().send(()).unwrap();
        let reply = self.tasks.join_next().await.unwrap().unwrap();
        assert_eq!(reply.lane, lane);
        reply
    }

    async fn abort_and_drain(mut self) -> usize {
        self.tasks.abort_all();
        let mut n = 0;
        while let Some(exit) = self.tasks.join_next().await {
            assert!(exit.is_err_and(|err| err.is_cancelled()));
            n += 1;
        }
        n
    }
}

fn runtime() -> tokio::runtime::Runtime {
    Builder::new_current_thread().build().unwrap()
}

fn with_db(run: impl FnOnce(&Path)) {
    let dir = std::env::temp_dir().join(format!(
        "kaji-async-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    run(&dir.join("vm.db"));
    std::fs::remove_dir_all(dir).unwrap();
}

const TWO: NonZeroUsize = NonZeroUsize::new(2).unwrap();
const LONG: NonZeroUsize = NonZeroUsize::new(64).unwrap();

async fn complete(db: &mut Connection, v: &Verified, limits: &resources::Limits, epoch: u32) {
    let mut launched = vec![];
    loop {
        match quantum(db, v, limits, epoch, TWO).unwrap() {
            Slice::Yield => tokio::task::yield_now().await,
            Slice::Park => {
                let mut group = Group::start(db, limits, epoch).unwrap();
                while let Some(&lane) = group.gates.keys().next_back() {
                    let reply = group.release(lane).await;
                    launched.push((reply.group, reply.lane));
                    assert!(settle(db, v, reply).unwrap());
                }
                assert!(group.tasks.is_empty());
            }
            Slice::Done(out) => {
                let mut oracle = open(Path::new(":memory:"), v);
                assert_eq!(out, finish(&mut oracle, v).0);
                let (rev, frame) = load(db);
                assert_eq!((rev, frame.ordinal, 128 - frame.fuel), (44, 2, 38));
                assert_eq!(launched, [(1, 1), (1, 0)]);
                assert_eq!(close_gate(db, epoch, "cancelled"), Err("finished"));
                return;
            }
        }
    }
}

#[test]
fn bounded_turns_park_without_spending_fuel_or_blocking_peers() {
    runtime().block_on(async {
        let v = frontend::compile(LOOP).unwrap();
        let limits = resources::admitted_fixture(&v);
        let mut workers = [
            attach(Path::new(":memory:"), &v),
            attach(Path::new(":memory:"), &v),
        ];
        let mut ready = VecDeque::from([0, 1]);
        let mut visits = vec![];
        while let Some(i) = ready.pop_front() {
            visits.push(i);
            let db = &mut workers[i];
            match quantum(db, &v, &limits, 1, NonZeroUsize::MIN).unwrap() {
                Slice::Yield => ready.push_back(i),
                Slice::Park => (),
                Slice::Done(_) => panic!("ran through a pending join"),
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(visits, [0, 1, 0, 1, 0, 1]);
        let mut waiting = Group::start(&mut workers[0], &limits, 1).unwrap();
        let db = &mut workers[1];
        let mut group = Group::start(db, &limits, 1).unwrap();
        for lane in 0..2 {
            assert!(settle(db, &v, group.release(lane).await).unwrap());
        }
        complete(db, &v, &limits, 1).await;
        let db = &mut workers[0];
        assert_eq!(quantum(db, &v, &limits, 1, LONG), Ok(Slice::Park));
        assert_eq!((load(db).0, load(db).1.fuel), (3, 125));
        assert!(settle(db, &v, waiting.release(1).await).unwrap());
        assert_eq!(waiting.abort_and_drain().await, 1);
    });
}

#[test]
fn cancelled_scope_drains_and_cannot_restart_even_with_late_evidence() {
    with_db(|path| {
        runtime().block_on(async {
            let v = frontend::compile(LOOP).unwrap();
            let limits = resources::admitted_fixture(&v);
            let mut db = attach(path, &v);
            assert_eq!(quantum(&mut db, &v, &limits, 1, LONG), Ok(Slice::Park));
            let mut group = Group::start(&mut db, &limits, 1).unwrap();
            let late = group.release(1).await;
            close_gate(&mut db, 1, "cancelled").unwrap();
            assert_eq!(group.abort_and_drain().await, 1);
            assert!(settle(&mut db, &v, late.clone()).unwrap());
            assert!(!settle(&mut db, &v, late).unwrap());
            drop(db);
            let mut reopened = attach(path, &v);
            assert_eq!(
                quantum(&mut reopened, &v, &limits, 1, LONG),
                Err("cancelled")
            );
            assert!(matches!(
                Group::start(&mut reopened, &limits, 1),
                Err("cancelled")
            ));
            assert_eq!(claim(&reopened, 1), Err("fenced"));
            let (rev, frame) = load(&reopened);
            assert_eq!((rev, frame.ordinal, frame.fuel), (4, 1, 125));
        })
    });
}

#[test]
fn migration_fences_the_source_and_resumes_only_the_missing_lane() {
    with_db(|path| {
        runtime().block_on(async {
            let v = frontend::compile(LOOP).unwrap();
            let limits = resources::admitted_fixture(&v);
            let mut old = attach(path, &v);
            assert_eq!(quantum(&mut old, &v, &limits, 1, LONG), Ok(Slice::Park));
            let mut group = Group::start(&mut old, &limits, 1).unwrap();
            let first = group.release(1).await;
            assert!(settle(&mut old, &v, first.clone()).unwrap());
            assert_eq!(claim(&old, 1), Err("fenced"));
            close_gate(&mut old, 1, "frozen").unwrap();
            assert_eq!(group.abort_and_drain().await, 1);
            assert_eq!(quantum(&mut old, &v, &limits, 1, TWO), Err("frozen"));
            let mut new = attach(path, &v);
            let epoch = claim(&new, 1).unwrap();
            assert_eq!(epoch, 2);
            assert_eq!(claim(&old, 1), Err("fenced"));
            assert_eq!(quantum(&mut old, &v, &limits, 1, TWO), Err("fenced"));
            assert_eq!(settle(&mut old, &v, first), Err("fenced"));
            assert!(matches!(Group::start(&mut old, &limits, 1), Err("fenced")));
            drop(old);
            let mut restored = Group::start(&mut new, &limits, epoch).unwrap();
            assert_eq!(restored.gates.keys().copied().collect::<Vec<_>>(), [0]);
            let reply = restored.release(0).await;
            assert!(settle(&mut new, &v, reply.clone()).unwrap());
            assert!(!settle(&mut new, &v, reply).unwrap());
            assert_eq!(load(&new).0, 5);
            drop(new); // Lose the ready notification after the last receipt.
            let mut new = attach(path, &v);
            complete(&mut new, &v, &limits, epoch).await;
        })
    });
}

#[test]
fn conflicting_receipt_blocks_a_ready_join() {
    runtime().block_on(async {
        let v = frontend::compile(LOOP).unwrap();
        let limits = resources::admitted_fixture(&v);
        let mut db = attach(Path::new(":memory:"), &v);
        assert_eq!(quantum(&mut db, &v, &limits, 1, LONG), Ok(Slice::Park));
        let mut group = Group::start(&mut db, &limits, 1).unwrap();
        assert!(settle(&mut db, &v, group.release(1).await).unwrap());
        let reply = group.release(0).await;
        assert!(settle(&mut db, &v, reply.clone()).unwrap());
        let conflict = Reply {
            value: V::Row(None),
            ..reply
        };
        assert_eq!(settle(&mut db, &v, conflict), Err("conflicting receipt"));
        assert_eq!(quantum(&mut db, &v, &limits, 1, LONG), Err("blocked"));
        assert_eq!(load(&db).0, 5);
    });
}
