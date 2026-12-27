//! One trusted scripted turn per database. Exercise the same driver as the memory example.
use super::*;
use rusqlite::{Connection, TransactionBehavior, params};
use std::{env, fs, path::Path, process, time::SystemTime};

fn open(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY, body BLOB NOT NULL);",
    )
    .unwrap();
    db
}

fn load(db: &Connection) -> Result<Vec<Event>, &'static str> {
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

fn append(db: &mut Connection, expected: usize, event: Event) -> Result<(), &'static str> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let mut log = load(&tx)?;
    if log.len() != expected {
        return Err("stale revision");
    }
    let body = serde_json::to_vec(&event).unwrap();
    log.push(event);
    View::replay(&log)?;
    tx.execute("INSERT INTO events VALUES (?, ?)", params![log.len(), body])
        .unwrap();
    interrupt("before", log.len());
    tx.commit().unwrap();
    interrupt("after", log.len());
    Ok(())
}

// Reserve a file at invocation, even if the driver later discards the response.
fn recorded_provider(dir: &Path, id: usize, prompt: &str) -> Event {
    let file = fs::File::create_new(dir.join(format!("reply-{id}")))
        .expect("each attempt must reach the mock provider at most once");
    let reply = provider(id, prompt);
    serde_json::to_writer(file, &reply).unwrap();
    reply
}

fn drive(db: &mut Connection, dir: &Path) -> Result<(), &'static str> {
    loop {
        let log = load(db)?;
        let mut revision = log.len();
        let view = View::replay(&log)?;
        let progressed = advance(
            &view,
            true,
            512,
            |id, prompt| recorded_provider(dir, id, prompt),
            |event| {
                append(db, revision, event)?;
                revision += 1;
                Ok(())
            },
        )?;
        if !progressed {
            return Ok(());
        }
    }
}

#[test]
fn restart_at_each_commit() {
    if let Some(dir) = env::var_os("KAJI_TURN_FIXTURE") {
        let dir = Path::new(&dir);
        let mut db = open(&dir.join("turn.db"));
        append(&mut db, 0, Event::User(QUESTION.into())).unwrap();
        drive(&mut db, dir).unwrap();
        panic!("child missed its interruption");
    }

    let mut bytes = start();
    while step(&mut bytes, true, 512).unwrap() {}
    let baseline: Vec<Event> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(baseline.len(), 7);
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = env::temp_dir().join(format!("kaji-turn-{}-{nonce}", process::id()));
    fs::create_dir(&root).unwrap();
    for seq in 1..=baseline.len() {
        for side in ["before", "after"] {
            let cut = format!("{side}-{seq}");
            let dir = root.join(&cut);
            fs::create_dir(&dir).unwrap();
            let status = process::Command::new(env::current_exe().unwrap())
                .args(["--exact", "recovery::restart_at_each_commit"])
                .env_clear()
                .env("KAJI_TURN_FIXTURE", &dir)
                .env("KAJI_TURN_CUT", &cut)
                .stdout(process::Stdio::null())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(71), "{cut}");
            let committed = if side == "before" { seq - 1 } else { seq };
            let mut db = open(&dir.join("turn.db"));
            assert_eq!(load(&db).unwrap(), baseline[..committed], "{cut}");

            // Only the client may resubmit a question that never committed.
            if committed == 0 {
                assert_eq!(drive(&mut db, &dir), Err("empty session"));
                append(&mut db, 0, Event::User(QUESTION.into())).unwrap();
            }
            let log = load(&db).unwrap();
            if let Next::Wait(id) = View::replay(&log).unwrap().next() {
                assert_eq!(drive(&mut db, &dir), Err("reconcile inference"));
                assert_eq!(load(&db).unwrap(), log);
                let reply = dir.join(format!("reply-{id}"));
                if side == "after" {
                    // The child stopped at reservation. No remote proof exists.
                    assert!(!reply.exists());
                    append(&mut db, log.len(), Event::Stopped).unwrap();
                    drive(&mut db, &dir).unwrap();
                    assert_eq!(load(&db).unwrap().last(), Some(&Event::Stopped));
                    continue;
                }
                // The child lost a terminal commit. Recover the original reply once.
                let event = serde_json::from_slice(&fs::read(reply).unwrap()).unwrap();
                append(&mut db, log.len(), event).unwrap();
            }
            drive(&mut db, &dir).unwrap();
            assert_eq!(load(&db).unwrap(), baseline, "{cut}");
            assert!(dir.join("reply-1").is_file() && dir.join("reply-2").is_file());
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_writer_cannot_turn_a_completed_slot_into_a_stop() {
    let mut db = open(Path::new(":memory:"));
    let mut bytes = start();
    for _ in 0..2 {
        step(&mut bytes, true, 512).unwrap();
    }
    let log: Vec<Event> = serde_json::from_slice(&bytes).unwrap();
    for (revision, event) in log.iter().enumerate() {
        append(&mut db, revision, event.clone()).unwrap();
    }
    assert_eq!(append(&mut db, 3, Event::Stopped), Err("stale revision"));
    assert_eq!(
        append(&mut db, 4, log[3].clone()),
        Err("unexpected transition")
    );
    assert_eq!(load(&db).unwrap(), log);
    db.execute("DELETE FROM events WHERE seq = 2", []).unwrap();
    assert_eq!(load(&db), Err("journal gap"));
}
