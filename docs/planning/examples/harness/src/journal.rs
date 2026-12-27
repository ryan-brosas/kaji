//! Single-turn SQLite journal shared by the planning fixtures.
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use std::{env, path::Path, process};

pub(super) fn open(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY, body BLOB NOT NULL);",
    )
    .unwrap();
    db
}

pub(super) fn load<T: DeserializeOwned>(db: &Connection) -> Result<Vec<T>, &'static str> {
    let mut query = db
        .prepare("SELECT seq, body FROM events ORDER BY seq")
        .unwrap();
    let mut rows = query.query([]).unwrap();
    let mut log = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        if row.get::<_, usize>(0).unwrap() != log.len() + 1 {
            return Err("journal gap");
        }
        let body: Vec<u8> = row.get(1).unwrap();
        log.push(serde_json::from_slice(&body).map_err(|_| "invalid event")?);
    }
    Ok(log)
}

fn interrupt(side: &str, seq: usize) {
    if env::var("KAJI_TURN_CUT").ok() == Some(format!("{side}-{seq}")) {
        // Skip Rust destructors and SQLite close. The parent must recover the file.
        process::exit(71);
    }
}

pub(super) fn append<T: Serialize + DeserializeOwned>(
    db: &mut Connection,
    expected: usize,
    event: T,
    validate: impl FnOnce(&[T]) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let mut log = load(&tx)?;
    if log.len() != expected {
        return Err("stale revision");
    }
    let body = serde_json::to_vec(&event).unwrap();
    log.push(event);
    validate(&log)?;
    tx.execute("INSERT INTO events VALUES (?, ?)", params![log.len(), body])
        .unwrap();
    interrupt("before", log.len());
    tx.commit().unwrap();
    interrupt("after", log.len());
    Ok(())
}
