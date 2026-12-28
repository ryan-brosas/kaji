//! All mutations are relative to pinned private directories. Never replace
//! or remove a name, including an unexpected file left by another writer.
use crate::confined::{identity, proc_fds, reopen, resolve};
use rustix::{
    fs::{
        CWD, Dir, Mode, OFlags, RenameFlags, ResolveFlags, mkdirat, openat, openat2, renameat_with,
    },
    process::geteuid,
};
use std::{
    collections::BTreeSet,
    fs::File,
    hash::{BuildHasher, RandomState},
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

use super::MAX_INPUT;

const DIRECTORY: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY);
const STAGE: &str = ".kaji-stage-";

pub(super) fn parent(path: &Path) -> Option<File> {
    let dir = path.parent()?;
    let name = path.file_name()?.to_str()?;
    if !path.is_absolute()
        || name.starts_with('.')
        || name.chars().any(char::is_control)
        || dir.canonicalize().ok()?.join(name).as_os_str() != path.as_os_str()
        || path.starts_with(std::env::current_dir().ok()?)
    {
        return None;
    }
    for ancestor in dir.ancestors() {
        if [
            ".git",
            ".agents",
            ".claude",
            ".codex",
            ".pi",
            ".opencode",
            ".config",
        ]
        .iter()
        .any(|name| ancestor.ends_with(name))
        {
            return None;
        }
        match ancestor.join(".git").symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return None,
        }
    }
    let parent = File::from(
        openat2(
            CWD,
            dir,
            DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )
        .ok()?,
    );
    private(&parent, true)?;
    proc_fds(&parent)?;
    Some(parent)
}

fn private(file: &File, directory: bool) -> Option<()> {
    let m = file.metadata().ok()?;
    (m.uid() == geteuid().as_raw()
        && if directory {
            m.is_dir() && m.mode() & 0o7777 == 0o700
        } else {
            m.is_file() && m.nlink() == 1 && m.mode() & 0o7777 == 0o600
        })
    .then_some(())
}

pub(super) fn directory(parent: &File, name: &str) -> Option<File> {
    let dir = resolve(parent, name, DIRECTORY).ok()?;
    private(&dir, true)?;
    Some(dir)
}

pub(super) fn create(parent: &File, name: &str) -> Option<File> {
    mkdirat(parent, name, Mode::RWXU).ok()?;
    directory(parent, name)
}

// A new root must never add a file to another sandbox or its projects.
// Interrupted stages are private siblings. Never open or remove them.
pub(super) fn unused(parent: &File) -> Option<()> {
    for entry in Dir::read_from(parent).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name().to_str().ok()?;
        if matches!(name, "." | "..") {
            continue;
        }
        let id = name.strip_prefix(STAGE)?;
        if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
    }
    Some(())
}

pub(super) fn stage(parent: &File) -> Option<(String, File)> {
    let id = RandomState::new().hash_one(std::process::id());
    let name = format!("{STAGE}{id:016x}");
    let dir = create(parent, &name)?;
    Some((name, dir))
}

pub(super) fn names(dir: &File, limit: usize) -> Option<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    for entry in Dir::read_from(dir).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name().to_str().ok()?;
        if name != "." && name != ".." && (!found.insert(name.to_owned()) || found.len() > limit) {
            return None;
        }
    }
    Some(found)
}

pub(super) fn read(dir: &File, name: &str) -> Option<(Vec<u8>, [u64; 7])> {
    let pin = resolve(dir, name, OFlags::PATH).ok()?;
    private(&pin, false)?;
    let before = identity(&pin.metadata().ok()?);
    let file = reopen(&proc_fds(dir)?, &pin).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let current = resolve(dir, name, OFlags::PATH).ok()?;
    (bytes.len() <= MAX_INPUT && before == identity(&current.metadata().ok()?))
        .then_some((bytes, before))
}

pub(super) fn write(dir: &File, name: &str, bytes: &[u8]) -> Option<()> {
    let mut file = File::from(
        openat(
            dir,
            name,
            OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::WRONLY,
            Mode::RUSR | Mode::WUSR,
        )
        .ok()?,
    );
    private(&file, false)?;
    file.write_all(bytes).ok()?;
    file.sync_all().ok()?;
    dir.sync_all().ok()
}

pub(super) fn publish(from: &File, old: &str, to: &File, new: &str) -> Option<()> {
    renameat_with(from, old, to, new, RenameFlags::NOREPLACE).ok()?;
    to.sync_all().ok()?;
    from.sync_all().ok()
}
