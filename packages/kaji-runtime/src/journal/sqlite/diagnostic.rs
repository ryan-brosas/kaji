//! Diagnostic snapshots never enter normal owner recovery. Copy a pinned
//! read transaction, disable activation, then verify the exact file published.
use super::*;
use crate::session::{Backup, Verification};
use rusqlite::backup::StepResult;
use rustix::fs::{CWD, OFlags, RenameFlags, renameat_with};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    time::{SystemTime, UNIX_EPOCH},
};

const FINAL: &str = "diagnostic.sqlite3";
const STAGED: &str = "diagnostic.pending";
const PREFIX: &str = "kaji/diagnostic/1:";

impl Store {
    pub(crate) fn diagnostic(
        source: &Path,
        id: SessionId,
        destination: Option<&Path>,
        verify: impl FnOnce(&[Vec<u8>]) -> Result<Verification, Error>,
    ) -> Result<Backup, Error> {
        let Some(dir) = destination else {
            let _guard = directory::open(source, false)?;
            return check(&source.join(FINAL), id, verify);
        };
        let parent = dir.parent().ok_or(Error::Denied)?;
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let root = source.canonicalize().map_err(|_| Error::Denied)?;
        if parent
            .canonicalize()
            .map_err(|_| Error::Denied)?
            .starts_with(root)
        {
            return Err(Error::Denied);
        }
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Denied)?
            .as_secs();
        let stage = dir.join(STAGED);
        // Keep the source transaction open only through the copy. Later
        // commits may proceed while the snapshot is being verified.
        let (_guard, copy) = Self::snapshot(source, None, Some(id), |tx, _, _| {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(dir)
                .map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => Error::Conflict,
                    _ => Error::Denied,
                })?;
            let guard = directory::open(dir, true)?;
            File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&stage)
                .map_err(|_| Error::Denied)?;
            let mut copy = connect(&stage, true)?;
            let step = rusqlite::backup::Backup::new(tx, &mut copy)?.step(-1)?;
            if step != StepResult::Done {
                return Err(Error::Busy);
            }
            Ok((guard, copy))
        })?;
        #[cfg(test)]
        cut("backup-copied", 0);
        // Produce one immutable file with no WAL dependency. A diagnostic
        // binding can never match the device:inode prefix of any writer.
        let mode: String = copy.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
        if mode != "delete"
            || copy.execute(
                "UPDATE project SET binding=? WHERE id=1",
                [format!("{PREFIX}{started}")],
            )? != 1
        {
            return Err(Error::Denied);
        }
        copy.close().map_err(|_| Error::Unconfirmed)?;
        File::open(&stage)
            .and_then(|file| file.sync_all())
            .map_err(|_| Error::Unconfirmed)?;
        let report = check(&stage, id, verify)?;
        #[cfg(test)]
        cut("backup-verified", 0);
        renameat_with(CWD, &stage, CWD, dir.join(FINAL), RenameFlags::NOREPLACE)
            .map_err(|_| Error::Unconfirmed)?;
        #[cfg(test)]
        cut("backup-renamed", 0);
        for path in [dir, parent] {
            File::open(path)
                .and_then(|file| file.sync_all())
                .map_err(|_| Error::Unconfirmed)?;
        }
        #[cfg(test)]
        cut("backup-published", 0);
        Ok(report)
    }
}

fn check(
    path: &Path,
    id: SessionId,
    verify: impl FnOnce(&[Vec<u8>]) -> Result<Verification, Error>,
) -> Result<Backup, Error> {
    let meta = path.symlink_metadata().map_err(|_| Error::Denied)?;
    if !meta.is_file()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
    {
        return Err(Error::Denied);
    }
    // Keep the same file open across SQLite replay and hashing. A rotation
    // during the callback must not attach a new digest to the old report.
    let stamp = crate::confined::identity(&meta);
    let file = File::options()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)
        .map_err(|_| Error::Denied)?;
    let check_pin = || {
        let pinned = file.metadata().map_err(|_| Error::Denied)?;
        let named = path.symlink_metadata().map_err(|_| Error::Denied)?;
        if [pinned, named]
            .iter()
            .any(|m| crate::confined::identity(m) != stamp)
        {
            return Err(Error::Conflict);
        }
        Ok(())
    };
    check_pin()?;
    let db = immutable(path)?;
    let pages: u64 = db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    let size: u64 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    let binding: String =
        db.query_row("SELECT binding FROM project WHERE id=1", [], |r| r.get(0))?;
    let started_unix_sec = binding
        .strip_prefix(PREFIX)
        .and_then(|time| time.parse().ok())
        .ok_or(Error::Denied)?;
    if pages.checked_mul(size) != Some(meta.len())
        || version(&db)? != 2
        || identity(&db, &binding)? != id.0
        || db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
    {
        return Err(Error::Denied);
    }
    let verified = verify(&read_rows(&db, 2)?)?;
    let mut hasher = blake3::Hasher::new();
    let mut reader = io::Read::take(&file, meta.len());
    if io::copy(&mut reader, &mut hasher).map_err(|_| Error::Denied)? != meta.len() {
        return Err(Error::Conflict);
    }
    check_pin()?;
    Ok(Backup {
        verified,
        started_unix_sec,
        digest: hasher.finalize().to_hex().to_string(),
    })
}
