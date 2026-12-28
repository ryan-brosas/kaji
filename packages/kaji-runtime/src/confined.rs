//! Linux file resolution shared by workspace reads and staged profile scans.
//! Callers authorize names, check file type and enforce their own read budgets.
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, fstatfs, openat, openat2};
use std::{
    fs::{File, Metadata},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
};

const CONFINED: ResolveFlags = ResolveFlags::BENEATH
    .union(ResolveFlags::NO_SYMLINKS)
    .union(ResolveFlags::NO_XDEV);

#[cfg(feature = "profiles")]
pub(crate) fn staged_path(path: &str) -> bool {
    !path.chars().any(char::is_control)
        && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
}

pub(crate) fn identity(meta: &Metadata) -> [u64; 7] {
    [
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.ctime() as u64,
        meta.ctime_nsec() as u64,
        meta.mtime() as u64,
        meta.mtime_nsec() as u64,
    ]
}

pub(crate) fn proc_fds(root: &File) -> Option<File> {
    // ext, XFS, Btrfs and overlay. Unqualified filesystems fail closed.
    if !matches!(
        fstatfs(root).ok()?.f_type as u32,
        0xef53 | 0x58465342 | 0x9123683e | 0x794c7630
    ) {
        return None;
    }
    let proc_fds = File::from(
        openat(
            CWD,
            "/proc/self/fd",
            OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::PATH,
            Mode::empty(),
        )
        .ok()?,
    );
    if fstatfs(&proc_fds).ok()?.f_type != 0x9fa0 {
        return None;
    }
    Some(proc_fds)
}

pub(crate) fn resolve(root: &File, path: &str, flags: OFlags) -> rustix::io::Result<File> {
    openat2(root, path, flags | OFlags::CLOEXEC, Mode::empty(), CONFINED).map(File::from)
}

/// Reopen an O_PATH descriptor only after classifying it as a regular file.
pub(crate) fn reopen(proc_fds: &File, pin: &File) -> rustix::io::Result<File> {
    openat(
        proc_fds,
        pin.as_raw_fd().to_string(),
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map(File::from)
}
