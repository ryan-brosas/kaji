use super::{CancellationToken, Fault, Path, Source};
use rustix::{
    fs::{CWD, Dir, Mode, OFlags, ResolveFlags, fstatfs, openat, openat2},
    io::Errno,
};
use std::{
    fs::{File, Metadata},
    io::Read,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::fs::MetadataExt,
    },
    time::{Duration, Instant},
};

const MAX_FILE: usize = 1024 * 1024;
const MAX_DEPTH: usize = 16;
const MAX_ENTRIES: usize = 10_000;
const DIRECTORY: OFlags = OFlags::DIRECTORY.union(OFlags::CLOEXEC);
const CONFINED: ResolveFlags = ResolveFlags::BENEATH
    .union(ResolveFlags::NO_SYMLINKS)
    .union(ResolveFlags::NO_XDEV);

pub(crate) struct Local {
    root: File,
    proc_fds: File,
    allowed: Vec<Grant>,
}

struct Grant {
    path: String,
    directory: bool,
}

fn resolve_error(error: Errno) -> Fault {
    match error {
        Errno::NOSYS | Errno::INVAL => Fault::Unsupported,
        _ => Fault::Denied,
    }
}

fn safe_name(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('.')
        || name.contains('\\')
        || name.chars().any(char::is_control)
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "target" | "build" | "dist" | "node_modules" | "id_rsa" | "id_ed25519"
    ) && !lower.split(['.', '-', '_']).any(|part| {
        matches!(
            part,
            "secret"
                | "secrets"
                | "private"
                | "credentials"
                | "key"
                | "pem"
                | "p12"
                | "pfx"
                | "sqlite"
                | "sqlite3"
                | "db"
        )
    })
}

fn safe_path(path: &str) -> bool {
    path.len() < 4096 && path.split('/').count() <= MAX_DEPTH && path.split('/').all(safe_name)
}

fn check(cancel: &CancellationToken, start: Instant) -> Result<(), Fault> {
    if cancel.is_cancelled() {
        Err(Fault::Cancelled)
    } else if start.elapsed() >= Duration::from_secs(10) {
        Err(Fault::Limit)
    } else {
        Ok(())
    }
}

fn identity(meta: &Metadata) -> [u64; 7] {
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

impl Local {
    pub(crate) fn open(root: &Path, allowed: Vec<String>) -> Result<Self, Fault> {
        if allowed.is_empty() || allowed.iter().any(|path| !safe_path(path)) {
            return Err(Fault::Denied);
        }
        let root = File::from(
            openat2(
                CWD,
                root,
                DIRECTORY | OFlags::PATH,
                Mode::empty(),
                ResolveFlags::NO_SYMLINKS,
            )
            .map_err(resolve_error)?,
        );
        // ext, XFS, Btrfs and overlay. Unqualified filesystems fail closed.
        if !matches!(
            fstatfs(&root).map_err(|_| Fault::Unsupported)?.f_type as u32,
            0xef53 | 0x58465342 | 0x9123683e | 0x794c7630
        ) {
            return Err(Fault::Unsupported);
        }
        let proc_fds = File::from(
            openat(
                CWD,
                "/proc/self/fd",
                DIRECTORY | OFlags::PATH,
                Mode::empty(),
            )
            .map_err(|_| Fault::Unsupported)?,
        );
        if fstatfs(&proc_fds).map_err(|_| Fault::Unsupported)?.f_type != 0x9fa0 {
            return Err(Fault::Unsupported);
        }
        let mut local = Self {
            root,
            proc_fds,
            allowed: Vec::with_capacity(allowed.len()),
        };
        local.resolve(".", DIRECTORY)?;
        for path in allowed {
            // Only a directory observed at grant time authorizes descendants.
            // A missing path may later become a file, never a subtree.
            let directory = match local.resolve_fd(&path, OFlags::PATH) {
                Ok(pin) => pin.metadata().map_err(|_| Fault::Denied)?.is_dir(),
                Err(Errno::NOENT) => false,
                Err(error) => return Err(resolve_error(error)),
            };
            local.allowed.push(Grant { path, directory });
        }
        Ok(local)
    }

    /// Bind the same descriptor and grant kinds used for actual reads.
    /// A path replacement between open and canonicalization must fail closed.
    pub(crate) fn bind(
        &self,
        root: &Path,
        state: Option<&Path>,
        allow_directories: bool,
        digest: &mut blake3::Hasher,
    ) -> Result<(), Fault> {
        let opened = self.root.metadata().map_err(|_| Fault::Denied)?;
        let same_root = |meta: &Metadata| (meta.dev(), meta.ino()) == (opened.dev(), opened.ino());
        let canonical = root.canonicalize().map_err(|_| Fault::Denied)?;
        if !same_root(&canonical.symlink_metadata().map_err(|_| Fault::Denied)?) {
            return Err(Fault::Stale);
        }
        if let Some(dir) = state {
            // The state directory may not exist yet. Check both the parent
            // and any existing directory, including aliases of the root.
            let parent = dir.parent().ok_or(Fault::Denied)?;
            for path in [
                Some(parent),
                dir.try_exists().map_err(|_| Fault::Denied)?.then_some(dir),
            ]
            .into_iter()
            .flatten()
            {
                let path = path.canonicalize().map_err(|_| Fault::Denied)?;
                if path.starts_with(&canonical)
                    || same_root(&path.metadata().map_err(|_| Fault::Denied)?)
                {
                    return Err(Fault::Denied);
                }
            }
        }
        digest.update(canonical.as_os_str().as_encoded_bytes());
        digest.update(&opened.dev().to_le_bytes());
        digest.update(&opened.ino().to_le_bytes());
        let paths: Vec<_> = self.allowed.iter().map(|g| &g.path).collect();
        digest.update(&serde_json::to_vec(&paths).map_err(|_| Fault::Denied)?);
        // Keep the original file-only binding. A directory permission must
        // never be inferred from an older, untyped path on recovery.
        if self.allowed.iter().any(|g| g.directory) {
            if !allow_directories {
                return Err(Fault::Denied);
            }
            digest.update(b"\0grant-kinds-v1\0");
            for grant in &self.allowed {
                digest.update(&[u8::from(grant.directory)]);
            }
        }
        Ok(())
    }

    fn resolve_fd(&self, path: &str, flags: OFlags) -> rustix::io::Result<File> {
        openat2(
            &self.root,
            path,
            flags | OFlags::CLOEXEC,
            Mode::empty(),
            CONFINED,
        )
        .map(File::from)
    }

    fn resolve(&self, path: &str, flags: OFlags) -> Result<File, Fault> {
        self.resolve_fd(path, flags).map_err(resolve_error)
    }

    fn permits(&self, path: &str, directory: bool) -> bool {
        self.allowed.iter().any(|grant| {
            if path == grant.path {
                directory == grant.directory
            } else {
                (grant.directory && Path::new(path).starts_with(&grant.path))
                    || (directory && Path::new(&grant.path).starts_with(path))
            }
        })
    }
    pub(crate) fn files(&self, cancel: &CancellationToken) -> Result<(Vec<String>, bool), Fault> {
        if self.allowed.iter().any(|g| g.directory) {
            return self.scan(cancel, MAX_ENTRIES);
        }
        // A closed list of files needs no traversal. Re-open every name on
        // each scan so additions, substitutions and removed grants are seen.
        let start = Instant::now();
        let mut names = Vec::new();
        let mut complete = self.allowed.len() <= MAX_ENTRIES;
        for grant in self.allowed.iter().take(MAX_ENTRIES) {
            check(cancel, start)?;
            let pin = match self.resolve_fd(&grant.path, OFlags::PATH) {
                Ok(pin) => pin,
                Err(Errno::NOENT | Errno::LOOP | Errno::XDEV | Errno::NOTDIR) => continue,
                Err(Errno::AGAIN) => {
                    complete = false;
                    continue;
                }
                Err(error) => return Err(resolve_error(error)),
            };
            let meta = pin.metadata().map_err(|_| Fault::Denied)?;
            if meta.is_file() && meta.nlink() == 1 {
                names.push(grant.path.clone());
            }
        }
        names.sort_unstable();
        names.dedup();
        check(cancel, start)?;
        Ok((names, complete))
    }

    fn scan(
        &self,
        cancel: &CancellationToken,
        mut remaining: usize,
    ) -> Result<(Vec<String>, bool), Fault> {
        let start = Instant::now();
        let mut pending = vec![(String::new(), 0)];
        let mut names = Vec::new();
        let mut complete = true;
        'scan: while let Some((prefix, depth)) = pending.pop() {
            check(cancel, start)?;
            let dir = self.resolve(if prefix.is_empty() { "." } else { &prefix }, DIRECTORY)?;
            let entries = Dir::new(OwnedFd::from(dir)).map_err(|_| Fault::Denied)?;
            for entry in entries {
                check(cancel, start)?;
                let entry = entry.map_err(|_| Fault::Denied)?;
                let raw = entry.file_name();
                if matches!(raw.to_bytes(), b"." | b"..") {
                    continue;
                }
                if remaining == 0 {
                    complete = false;
                    break 'scan;
                }
                remaining -= 1;
                let Ok(name) = raw.to_str() else { continue };
                if !safe_name(name) {
                    continue;
                }
                let path = if prefix.is_empty() {
                    name.to_owned()
                } else {
                    format!("{prefix}/{name}")
                };
                let file_allowed = self.permits(&path, false);
                let directory_allowed = self.permits(&path, true);
                if !file_allowed && !directory_allowed {
                    continue;
                }
                let pin = match self.resolve_fd(&path, OFlags::PATH) {
                    Ok(pin) => pin,
                    Err(Errno::LOOP | Errno::XDEV) => continue,
                    Err(Errno::NOENT | Errno::AGAIN) => {
                        complete = false;
                        continue;
                    }
                    Err(error) => return Err(resolve_error(error)),
                };
                let meta = pin.metadata().map_err(|_| Fault::Denied)?;
                if directory_allowed && meta.is_dir() {
                    if depth + 1 < MAX_DEPTH {
                        pending.push((path, depth + 1));
                    } else {
                        complete = false;
                    }
                } else if file_allowed && meta.is_file() && meta.nlink() == 1 {
                    names.push(path);
                }
            }
        }
        names.sort_unstable();
        names.dedup();
        check(cancel, start)?;
        Ok((names, complete))
    }

    pub(crate) fn source(
        &self,
        path: &str,
        remaining: &mut usize,
        cancel: &CancellationToken,
    ) -> Result<Source, Fault> {
        let start = Instant::now();
        check(cancel, start)?;
        if !safe_path(path) || !self.permits(path, false) {
            return Err(Fault::Denied);
        }
        // O_PATH classifies without opening a device, socket or FIFO for I/O.
        // Reopen the pinned regular inode via procfs, never the mutable name.
        let pin = self.resolve(path, OFlags::PATH)?;
        let meta = pin.metadata().map_err(|_| Fault::Denied)?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(Fault::Denied);
        }
        let size = usize::try_from(meta.len()).map_err(|_| Fault::Limit)?;
        if size > MAX_FILE || size > *remaining {
            return Err(Fault::Limit);
        }
        let mut file = File::from(
            openat(
                &self.proc_fds,
                pin.as_raw_fd().to_string(),
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map_err(|_| Fault::Denied)?,
        );
        let original = identity(&meta);
        self.recheck(path, &file, original)?;
        let mut data = vec![0; size];
        let mut offset = 0;
        while offset < size {
            check(cancel, start)?;
            let end = (offset + 64 * 1024).min(size);
            let n = file
                .read(&mut data[offset..end])
                .map_err(|_| Fault::Stale)?;
            if n == 0 {
                return Err(Fault::Stale);
            }
            *remaining -= n;
            offset += n;
        }
        if data.contains(&0) {
            return Err(Fault::Unsupported);
        }
        let mut hash = blake3::Hasher::new();
        for field in original {
            hash.update(&field.to_le_bytes());
        }
        hash.update(&data);
        let revision = hash.finalize().to_hex().to_string();
        let text = String::from_utf8(data).map_err(|_| Fault::Unsupported)?;
        self.recheck(path, &file, original)?;
        check(cancel, start)?;
        Ok(Source { text, revision })
    }

    fn recheck(&self, path: &str, file: &File, original: [u64; 7]) -> Result<(), Fault> {
        let current = self.resolve(path, OFlags::PATH).map_err(|_| Fault::Stale)?;
        for fd in [file, &current] {
            let now = fd.metadata().map_err(|_| Fault::Stale)?;
            if now.nlink() != 1 || identity(&now) != original {
                return Err(Fault::Stale);
            }
        }
        Ok(())
    }
}

#[test]
fn binding_uses_the_opened_root_even_if_the_name_is_replaced() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    let local = Local::open(&root, vec!["main.rs".into()]).unwrap();
    let mut digest = blake3::Hasher::new();
    local.bind(&root, None, true, &mut digest).unwrap();
    let meta = root.metadata().unwrap();
    let mut legacy = blake3::Hasher::new();
    legacy.update(root.canonicalize().unwrap().as_os_str().as_encoded_bytes());
    legacy.update(&meta.dev().to_le_bytes());
    legacy.update(&meta.ino().to_le_bytes());
    legacy.update(br#"["main.rs"]"#);
    assert_eq!(digest.finalize(), legacy.finalize());

    std::fs::rename(&root, temp.path().join("old")).unwrap();
    std::fs::create_dir(&root).unwrap();
    assert_eq!(
        local.bind(&root, None, true, &mut digest),
        Err(Fault::Stale)
    );
}

#[cfg(test)]
mod tests;
