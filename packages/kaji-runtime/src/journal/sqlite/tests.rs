#![cfg(target_os = "linux")]

use super::*;
use std::fs;

impl Store {
    // Keep the SQLite row internally consistent to exercise replay checks.
    pub(in crate::journal) fn replace_backup_row(dir: &Path, seq: i64, bytes: &[u8]) {
        let db = Connection::open(dir.join("diagnostic.sqlite3")).unwrap();
        let epoch = db
            .query_row("SELECT epoch FROM commits WHERE seq=?", [seq], |r| r.get(0))
            .unwrap();
        let checksum = digest(seq, Epoch(epoch), bytes);
        assert_eq!(
            db.execute(
                "UPDATE commits SET payload=?, digest=? WHERE seq=?",
                params![bytes, checksum, seq],
            )
            .unwrap(),
            1
        );
    }
}

#[test]
fn lock_binding_head_and_epoch_are_independent_guards() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    let mut writer = Store::open(&dir, "a").unwrap();
    let id = writer.incarnation();
    assert_eq!(Store::open(&dir, "a").err(), Some(Error::Busy));
    writer.append(0, b"one").unwrap();
    assert_eq!(writer.append(0, b"two"), Err(Error::Conflict));
    assert_eq!(
        Store::inspect(&dir, "a").unwrap(),
        (id, vec![b"one".to_vec()])
    );
    assert_eq!(Store::inspect(&dir, "b"), Err(Error::Denied));
    let stale = writer.epoch;
    drop(writer);
    assert_eq!(Store::open(&dir, "b").err(), Some(Error::Denied));
    let mut next = Store::open(&dir, "a").unwrap();
    assert_eq!(next.incarnation(), id);
    let current = next.epoch;
    next.epoch = stale;
    assert_eq!(next.append(1, b"two"), Err(Error::Conflict));
    next.epoch = current;
    next.append(1, b"two").unwrap();
    assert_eq!(next.load().unwrap(), [b"one", b"two"]);
}

#[test]
fn full_disk_rolls_back_the_entire_append() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    let mut writer = Store::open(&dir, "a").unwrap();
    writer.append(0, b"one").unwrap();
    writer.db.execute_batch("PRAGMA max_page_count=3;").unwrap();
    assert_eq!(writer.append(1, &[0; 65536]), Err(Error::Unconfirmed));
    drop(writer);
    let mut next = Store::open(&dir, "a").unwrap();
    assert_eq!(next.load().unwrap(), [b"one"]);
    next.append(1, b"two").unwrap();
}

#[test]
fn corrupt_payload_gap_and_lost_tail_are_rejected() {
    for sql in [
        "UPDATE commits SET payload=x'00' WHERE seq=1",
        "DELETE FROM commits WHERE seq=1",
        "DELETE FROM commits WHERE seq=2",
    ] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("state");
        let mut writer = Store::open(&dir, "a").unwrap();
        writer.append(0, b"one").unwrap();
        writer.append(1, b"two").unwrap();
        writer.db.execute_batch(sql).unwrap();
        assert_eq!(writer.load(), Err(Error::Denied));
        assert_eq!(Store::inspect(&dir, "a"), Err(Error::Denied));
    }
}

#[test]
fn inspection_never_initializes_and_newer_schemas_survive_rejection() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    assert!(Store::inspect(&dir, "a").is_err());
    assert!(!dir.exists());
    let writer = Store::open(&dir, "a").unwrap();
    writer.db.execute_batch("PRAGMA user_version=99;").unwrap();
    drop(writer);
    let path = dir.join(DATABASE);
    let before = fs::read(&path).unwrap();
    assert_eq!(Store::inspect(&dir, "a"), Err(Error::Denied));
    assert_eq!(Store::open(&dir, "a").err(), Some(Error::Denied));
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn failed_migration_rolls_back_and_keeps_a_restorable_backup() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    let mut writer = Store::open(&dir, "a").unwrap();
    writer.append(0, b"one").unwrap();
    let id = writer.incarnation();
    writer
        .db
        .execute_batch("ALTER TABLE project DROP COLUMN head; PRAGMA user_version=1;")
        .unwrap();
    // Force an error inside the migration transaction after ALTER TABLE.
    writer.db.execute_batch("CREATE TRIGGER fail BEFORE UPDATE ON project BEGIN SELECT RAISE(ABORT, 'interrupted'); END;").unwrap();
    drop(writer);
    assert_eq!(Store::inspect(&dir, "a"), Err(Error::Denied));
    assert!(!dir.join("state.v1.sqlite3").exists());
    assert!(Store::open(&dir, "a").is_err());
    let db = connect(&dir.join(DATABASE), true).unwrap();
    assert_eq!(version(&db).unwrap(), 1);
    assert!(db.prepare("SELECT head FROM project").is_err());
    let backup = connect(&dir.join("state.v1.sqlite3"), false).unwrap();
    // Diagnose the copy in a fresh, private directory. Restored data
    // cannot confer the original writer's authority to dispatch work.
    let diagnosis = root.path().join("diagnosis");
    drop(directory::open(&diagnosis, true).unwrap());
    let restored = diagnosis.join(DATABASE);
    backup.backup(rusqlite::MAIN_DB, &restored, None).unwrap();
    let restored = connect(&restored, false).unwrap();
    assert_eq!(
        identity(
            &restored,
            &directory::open(&dir, false).unwrap().binding("a").unwrap()
        )
        .unwrap(),
        id
    );
    assert_eq!(read_rows(&restored, 1).unwrap(), [b"one"]);
    drop(restored);
    assert_eq!(Store::open(&diagnosis, "a").err(), Some(Error::Denied));
    db.execute_batch("DROP TRIGGER fail;").unwrap();
    drop(db);
    let next = Store::open(&dir, "a").unwrap();
    assert_eq!(version(&next.db).unwrap(), 2);
    assert_eq!(next.load().unwrap(), [b"one"]);
}

#[test]
fn inspecting_a_closed_project_does_not_create_sidecars() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("state");
    let writer = Store::open(&dir, "a").unwrap();
    let id = writer.incarnation();
    drop(writer);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(Store::inspect(&dir, "a").unwrap(), (id, Vec::new()));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn copied_state_cannot_schedule_and_epoch_regression_blocks_open() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("original");
    let copy = root.path().join("copy");
    let mut store = Store::open(&dir, "a").unwrap();
    store.append(0, b"event").unwrap();
    drop(store);
    drop(directory::open(&copy, true).unwrap());
    fs::copy(dir.join(DATABASE), copy.join(DATABASE)).unwrap();
    assert!(matches!(Store::open(&copy, "a"), Err(Error::Denied)));
    connect(&dir.join(DATABASE), true)
        .unwrap()
        .execute("UPDATE project SET epoch=0", [])
        .unwrap();
    assert!(matches!(Store::open(&dir, "a"), Err(Error::Denied)));
}
