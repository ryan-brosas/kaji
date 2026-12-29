//! Synchronous, single-project storage. The session owns the payload codec.
//! A row is one atomic batch, irrespective of how many events it contains.
#[cfg(target_os = "linux")]
mod diagnostic;
mod directory;
#[cfg(test)]
mod tests;

use crate::session::{Error, SessionId, Target};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use std::{fs::File, path::Path, time::Duration};

const DATABASE: &str = "state.sqlite3";
const V1: &str = "
    CREATE TABLE project (
        id INTEGER PRIMARY KEY CHECK(id=1),
        incarnation BLOB NOT NULL CHECK(length(incarnation)=16),
        binding TEXT NOT NULL,
        epoch INTEGER NOT NULL CHECK(epoch>=0)
    ) STRICT;
    CREATE TABLE commits (
        seq INTEGER PRIMARY KEY CHECK(seq>0),
        epoch INTEGER NOT NULL CHECK(epoch>0),
        payload BLOB NOT NULL,
        digest BLOB NOT NULL CHECK(length(digest)=32)
    ) STRICT;
    PRAGMA user_version=1;";

const V2: &str = "
    ALTER TABLE project ADD COLUMN head INTEGER NOT NULL DEFAULT 0 CHECK(head>=0);
    UPDATE project SET head=(SELECT count(*) FROM commits);
    PRAGMA user_version=2;";

#[derive(Clone, Copy)]
struct Epoch(i64);

pub(crate) struct Store {
    db: Connection,
    incarnation: u128,
    epoch: Epoch,
    // Field order closes SQLite before releasing the directory lock.
    _lock: directory::Guard,
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unconfirmed
    }
}

fn connect(path: &Path, write: bool) -> Result<Connection, Error> {
    let flags = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    configure(db)
}

// Read-only SQLite can still create -wal and -shm. Use immutable mode only
// while a directory lease excludes writers and there is no WAL to recover.
fn reader(dir: &Path, lock: &directory::Guard) -> Result<Connection, Error> {
    let path = dir.join(DATABASE);
    if !lock.idle(dir) {
        return connect(&path, false);
    }
    immutable(&path)
}

fn immutable(path: &Path) -> Result<Connection, Error> {
    let path = path.canonicalize().map_err(|_| Error::Denied)?;
    let path = path
        .to_str()
        .ok_or(Error::Denied)?
        .replace('%', "%25")
        .replace('?', "%3F")
        .replace('#', "%23");
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    configure(Connection::open_with_flags(
        format!("file:{path}?immutable=1"),
        flags,
    )?)
}

fn configure(db: Connection) -> Result<Connection, Error> {
    db.busy_timeout(Duration::from_millis(250))?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;",
    )?;
    if db.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, i64>(0))? != 1
        || db.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0))? != 2
    {
        return Err(Error::Denied);
    }
    Ok(db)
}

fn version(db: &Connection) -> Result<i64, Error> {
    Ok(db.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

fn identity(db: &Connection, binding: &str) -> Result<u128, Error> {
    let id: [u8; 16] = db
        .query_row(
            "SELECT incarnation FROM project WHERE id=1 AND binding=?",
            [binding],
            |r| r.get(0),
        )
        .map_err(|_| Error::Denied)?;
    Ok(u128::from_be_bytes(id))
}

fn digest(seq: i64, epoch: Epoch, bytes: &[u8]) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(b"kaji/commit/v1");
    hash.update(&seq.to_be_bytes());
    hash.update(&epoch.0.to_be_bytes());
    hash.update(bytes);
    *hash.finalize().as_bytes()
}

fn read_rows(db: &Connection, schema: i64) -> Result<Vec<Vec<u8>>, Error> {
    let mut stmt = db.prepare("SELECT seq,epoch,payload,digest FROM commits ORDER BY seq")?;
    let mut rows = stmt.query([])?;
    let mut output = Vec::new();
    let mut prior = 0;
    while let Some(row) = rows.next()? {
        let seq: i64 = row.get(0)?;
        let epoch = Epoch(row.get(1)?);
        let bytes: Vec<u8> = row.get(2)?;
        let stored: [u8; 32] = row.get(3)?;
        if seq != output.len() as i64 + 1 || epoch.0 < prior || digest(seq, epoch, &bytes) != stored
        {
            return Err(Error::Denied);
        }
        prior = epoch.0;
        output.push(bytes);
    }
    let (epoch, head): (i64, i64) = db.query_row(
        if schema == 1 {
            "SELECT epoch,(SELECT count(*) FROM commits) FROM project WHERE id=1"
        } else {
            "SELECT epoch,head FROM project WHERE id=1"
        },
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if prior > epoch || head != output.len() as i64 {
        return Err(Error::Denied);
    }
    Ok(output)
}

fn upgrade(db: &mut Connection, dir: &Path, binding: &str) -> Result<(), Error> {
    let id = identity(db, binding)?;
    let rows = read_rows(db, 1)?;
    let backup = dir.join("state.v1.sqlite3");
    // A previous interrupted migration may have left a complete backup.
    // Never overwrite it. Verify that it still matches this exact prefix.
    if !backup.try_exists().map_err(|_| Error::Denied)? {
        let suffix: String = db.query_row("SELECT hex(randomblob(16))", [], |r| r.get(0))?;
        let staged = dir.join(format!("backup-{suffix}.tmp"));
        File::create_new(&staged).map_err(|_| Error::Denied)?;
        db.backup(rusqlite::MAIN_DB, &staged, None)?;
        std::fs::rename(staged, &backup).map_err(|_| Error::Unconfirmed)?;
        File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(|_| Error::Unconfirmed)?;
    }
    let copy = connect(&backup, false)?;
    if version(&copy)? != 1 || identity(&copy, binding)? != id || read_rows(&copy, 1)? != rows {
        return Err(Error::Denied);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(V2)?;
    if read_rows(&tx, 2)? != rows {
        return Err(Error::Denied);
    }
    tx.commit()?;
    Ok(())
}

impl Store {
    #[cfg(test)]
    pub(crate) fn open(dir: &Path, binding: &str) -> Result<Self, Error> {
        Self::acquire(dir, binding, None)
    }

    pub(crate) fn acquire(
        dir: &Path,
        binding: &str,
        target: Option<Target>,
    ) -> Result<Self, Error> {
        if matches!(target, Some(Target::Existing(_))) && !dir.is_dir() {
            return Err(Error::Denied);
        }
        let lock = directory::open(dir, true)?;
        let binding = &*lock.binding(binding)?;
        let path = dir.join(DATABASE);
        let new = !path.try_exists().map_err(|_| Error::Denied)?;
        if target.is_some_and(|t| matches!(t, Target::New) != new) {
            return Err(Error::Conflict);
        }
        if new {
            if dir.read_dir().map_err(|_| Error::Denied)?.next().is_some() {
                return Err(Error::Denied);
            }
            File::create_new(&path).map_err(|_| Error::Denied)?;
        }
        if !new {
            let preflight = reader(dir, &lock)?;
            if !matches!(version(&preflight)?, 1 | 2) {
                return Err(Error::Denied);
            }
            let id = identity(&preflight, binding)?;
            if matches!(target,Some(Target::Existing(expected)) if expected.0!=id) {
                return Err(Error::Denied);
            }
        }
        let mut db = connect(&path, true)?;
        if new {
            db.execute_batch("PRAGMA journal_mode=WAL;")?;
        } else {
            match version(&db)? {
                1 => upgrade(&mut db, dir, binding)?,
                2 => {}
                _ => return Err(Error::Denied),
            }
        }
        if db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))? != "wal"
            || db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? != "ok"
        {
            return Err(Error::Denied);
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if new {
            tx.execute_batch(V1)?;
            tx.execute(
                "INSERT INTO project VALUES(1,randomblob(16),?,0)",
                [binding],
            )?;
            tx.execute_batch(V2)?;
        }
        let incarnation = identity(&tx, binding)?;
        if !new {
            read_rows(&tx, 2)?;
        }
        let epoch = Epoch(tx.query_row(
            "UPDATE project SET epoch=epoch+1 WHERE id=1 RETURNING epoch",
            [],
            |r| r.get(0),
        )?);
        tx.commit()?;
        Ok(Self {
            db,
            incarnation,
            epoch,
            _lock: lock,
        })
    }

    pub(crate) fn incarnation(&self) -> u128 {
        self.incarnation
    }

    /// Borrow the pinned project directory while its writer is held.
    #[cfg(all(feature = "fix", target_os = "linux"))]
    pub(crate) fn directory(&self) -> &File {
        &self._lock.dir
    }

    pub(crate) fn load(&self) -> Result<Vec<Vec<u8>>, Error> {
        let tx = self.db.unchecked_transaction()?;
        read_rows(&tx, 2)
    }

    pub(crate) fn inspect(dir: &Path, binding: &str) -> Result<(u128, Vec<Vec<u8>>), Error> {
        Self::view(dir, Some(binding), None)
    }

    pub(crate) fn view(
        dir: &Path,
        profile: Option<&str>,
        expected: Option<SessionId>,
    ) -> Result<(u128, Vec<Vec<u8>>), Error> {
        Self::snapshot(dir, profile, expected, |tx, id, _| {
            Ok((id, read_rows(tx, 2)?))
        })
    }

    /// Keep the directory that matched the database binding. Read files only
    /// after releasing the transaction, without resolving the path again.
    #[cfg(all(feature = "fix", target_os = "linux"))]
    pub(crate) fn inspect_pinned(
        dir: &Path,
        binding: &str,
    ) -> Result<(u128, Vec<Vec<u8>>, File), Error> {
        Self::snapshot(dir, Some(binding), None, |tx, id, root| {
            let pin = root.try_clone().map_err(|_| Error::Denied)?;
            Ok((id, read_rows(tx, 2)?, pin))
        })
    }

    fn snapshot<T>(
        dir: &Path,
        profile: Option<&str>,
        expected: Option<SessionId>,
        read: impl FnOnce(&Connection, u128, &File) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let guard = directory::open(dir, false)?;
        if dir.join("state.sqlite3-wal").exists() && !dir.join("state.sqlite3-shm").exists() {
            return Err(Error::Denied);
        }
        let mut db = reader(dir, &guard)?;
        let tx = db.transaction()?;
        if version(&tx)? != 2 {
            return Err(Error::Denied);
        }
        let binding: String =
            tx.query_row("SELECT binding FROM project WHERE id=1", [], |r| r.get(0))?;
        let Some(suffix) = binding.strip_prefix(&guard.binding("")?) else {
            return Err(Error::Denied);
        };
        let id = identity(&tx, &binding)?;
        if profile.is_some_and(|p| p != suffix) || expected.is_some_and(|e| e.0 != id) {
            return Err(Error::Denied);
        }
        read(&tx, id, &guard.dir)
    }

    pub(crate) fn append(&mut self, expected: u64, bytes: &[u8]) -> Result<(), Error> {
        let seq = i64::try_from(expected)
            .ok()
            .and_then(|n| n.checked_add(1))
            .ok_or(Error::Conflict)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let updated = tx
            .prepare_cached(
                "UPDATE project SET head=? WHERE id=1 AND head=? AND epoch=? AND incarnation=?",
            )?
            .execute(params![
                seq,
                seq - 1,
                self.epoch.0,
                self.incarnation.to_be_bytes()
            ])?;
        if updated != 1 {
            return Err(Error::Conflict);
        }
        tx.prepare_cached("INSERT INTO commits(seq,epoch,payload,digest) VALUES(?,?,?,?)")?
            .execute(params![
                seq,
                self.epoch.0,
                bytes,
                digest(seq, self.epoch, bytes)
            ])?;
        #[cfg(test)]
        cut("before", seq);
        tx.commit()?;
        #[cfg(test)]
        cut("after", seq);
        Ok(())
    }
}

#[cfg(test)]
fn cut(phase: &str, seq: i64) {
    if std::env::var("KAJI_TEST_CUT").ok() == Some(format!("{phase}-{seq}")) {
        std::process::exit(71);
    }
}
