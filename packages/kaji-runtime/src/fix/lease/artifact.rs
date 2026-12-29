//! One private file per lease. The receipt controls visibility. A crash before
//! it commits can leave only a complete file, which an exact retry can adopt.
use super::{Controller, Destination, Error, PROFILE, Provider, Result, Store, replay, require};
use crate::{
    confined::{identity, proc_fds, reopen, resolve},
    fix::MAX_PATCH,
};
use rustix::{
    fs::{AtFlags, Mode, OFlags, linkat, openat},
    io::Errno,
    process::geteuid,
};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
};

pub(super) fn name(key: &str) -> String {
    format!(".kaji-export-{}", blake3::hash(key.as_bytes()))
}

/// Point-in-time observation of a committed export. No remote storage is read.
#[derive(Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportStatus {
    VerifiedLocal,
    UnavailableLocal,
    External,
    /// The receipt predates storage provenance.
    Unknown,
}

/// Verify the acknowledged local exports from one read-only ledger snapshot.
/// Files are checked individually after the database transaction ends.
pub fn availability(dir: &Path) -> Result<BTreeMap<String, ExportStatus>> {
    let (id, rows, root) = Store::inspect_pinned(dir, PROFILE).map_err(Error::other)?;
    let snapshot = replay(id, &rows)?;
    let mut status = BTreeMap::new();
    for (key, lease) in snapshot.ledger.leases {
        let Some(digest) = lease.exported else {
            continue;
        };
        let state = match snapshot.destinations.get(&key) {
            Some(Destination::Local) => match verified(&root, &key, &digest) {
                Ok(_) => ExportStatus::VerifiedLocal,
                Err(_) => ExportStatus::UnavailableLocal,
            },
            Some(Destination::External) => ExportStatus::External,
            None => ExportStatus::Unknown,
        };
        status.insert(key, state);
    }
    Ok(status)
}

fn verified(dir: &File, key: &str, digest: &str) -> Result<Vec<u8>> {
    let slot = name(key);
    let pin = resolve(dir, &slot, OFlags::PATH)?;
    read(dir, &slot, digest, &pin)
}

fn descriptors(dir: &File) -> Result<File> {
    let meta = dir.metadata()?;
    require(
        meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0,
        "expected a private ledger",
    )?;
    proc_fds(dir).ok_or_else(|| Error::other("missing file descriptors"))
}

fn open(dir: &File, pin: &File) -> Result<File> {
    let meta = pin.metadata()?;
    require(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == geteuid().as_raw()
            && meta.mode() & 0o7777 == 0o600
            && (1..=MAX_PATCH as u64).contains(&meta.len()),
        "expected a private export",
    )?;
    Ok(reopen(&descriptors(dir)?, pin)?)
}

pub(super) fn read(dir: &File, slot: &str, digest: &str, pin: &File) -> Result<Vec<u8>> {
    let meta = pin.metadata()?;
    let mut bytes = Vec::new();
    open(dir, pin)?
        .take(MAX_PATCH as u64 + 1)
        .read_to_end(&mut bytes)?;
    let current = resolve(dir, slot, OFlags::PATH)?.metadata()?;
    require(
        identity(&current) == identity(&meta)
            && bytes.len() as u64 == meta.len()
            && blake3::hash(&bytes).to_hex().as_str() == digest,
        "local export changed",
    )?;
    Ok(bytes)
}

fn publish(dir: &File, slot: &str, bytes: &[u8]) -> Result<File> {
    match resolve(dir, slot, OFlags::PATH) {
        Ok(pin) => {
            open(dir, &pin)?.sync_all()?;
            dir.sync_all()?;
            return Ok(pin);
        }
        Err(Errno::NOENT) => {}
        Err(e) => return Err(e.into()),
    }
    // Unnamed staging disappears on exit. linkat publishes without replacing
    // any existing file and keeps the data on the ledger's filesystem.
    let proc = descriptors(dir)?;
    let mut stage = File::from(openat(
        dir,
        ".",
        OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    stage.write_all(bytes)?;
    stage.sync_all()?;
    linkat(
        &proc,
        stage.as_raw_fd().to_string(),
        dir,
        slot,
        AtFlags::SYMLINK_FOLLOW,
    )?;
    dir.sync_all()?;
    Ok(stage)
}

impl Controller {
    /// Store one private artifact of up to [`MAX_PATCH`] bytes at the supervisor.
    ///
    /// Authenticate the worker and supply the expected manifest digest as for
    /// [`Self::export`]. Retry with identical bytes after an interrupted publish.
    /// A conflicting file, unsupported filesystem or expired lease blocks admission.
    pub fn export_local(
        &mut self,
        provider: &mut impl Provider,
        key: &str,
        worker: &str,
        digest: &str,
        artifact: &[u8],
    ) -> Result<()> {
        require(self.revision.is_some(), "reopen the lease controller")?;
        require(artifact.len() <= MAX_PATCH, "local export too large")?;
        let Some(lease) = self.export_candidate(provider, key, worker, digest, artifact)? else {
            return self.local_artifact(key).map(|_| ());
        };
        require(
            (self.clock)()? < lease.plan.export_before,
            "export window closed",
        )?;
        let dir = self.store.directory();
        let slot = name(key);
        let pin = publish(dir, &slot, artifact)?;
        read(dir, &slot, digest, &pin)?;
        self.acknowledge(provider, lease, digest, Some(&pin))
    }

    /// Read the verified local bytes for this ledger's committed operation.
    /// An external receipt alone cannot supply a local file.
    pub fn local_artifact(&self, key: &str) -> Result<Vec<u8>> {
        require(self.revision.is_some(), "reopen the lease controller")?;
        let lease = self.get(key)?;
        let digest = lease
            .exported
            .ok_or_else(|| Error::other("missing export receipt"))?;
        verified(self.store.directory(), key, &digest)
    }
}
