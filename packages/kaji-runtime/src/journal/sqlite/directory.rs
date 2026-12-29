#[cfg(target_os = "linux")]
use super::DATABASE;
use super::Error;
use std::{fs::File, path::Path};

#[cfg(not(target_os = "linux"))]
pub(super) fn open(_: &Path, _: bool) -> Result<Guard, Error> {
    Err(Error::Denied)
}

#[cfg(target_os = "linux")]
pub(super) fn open(path: &Path, writer: bool) -> Result<Guard, Error> {
    use rustix::{fs::fstatfs, process::geteuid};
    use std::{
        fs,
        io::ErrorKind,
        os::unix::fs::{DirBuilderExt, MetadataExt},
    };

    if writer {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(Error::Denied),
            _ => {}
        }
    }
    let meta = path.symlink_metadata().map_err(|_| Error::Denied)?;
    let uid = geteuid().as_raw();
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(Error::Denied);
    }
    let dir = File::open(path).map_err(|_| Error::Denied)?;
    // Linux filesystem magic numbers: ext, XFS, Btrfs, overlay (Cloud).
    let fs = fstatfs(&dir).map_err(|_| Error::Denied)?;
    if !matches!(
        fs.f_type as u32,
        0xef53 | 0x58465342 | 0x9123683e | 0x794c7630
    ) {
        return Err(Error::Denied);
    }
    let locked = if writer {
        dir.try_lock().map_err(|_| Error::Busy)?;
        true
    } else {
        dir.try_lock_shared().is_ok()
    };
    let guard = Guard { dir, locked };
    for name in [
        DATABASE,
        "state.sqlite3-wal",
        "state.sqlite3-shm",
        "state.sqlite3-journal",
    ] {
        match path.join(name).symlink_metadata() {
            Ok(file)
                if file.is_file()
                    && file.uid() == uid
                    && file.nlink() == 1
                    && file.dev() == meta.dev() => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            _ => return Err(Error::Denied),
        }
    }
    Ok(guard)
}

pub(super) struct Guard {
    pub(super) dir: File,
    locked: bool,
}

impl Guard {
    pub(super) fn binding(&self, profile: &str) -> Result<String, Error> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = self.dir.metadata().map_err(|_| Error::Denied)?;
            Ok(format!("{}:{}:{profile}", metadata.dev(), metadata.ino()))
        }
        #[cfg(not(unix))]
        {
            let _ = profile;
            Err(Error::Denied)
        }
    }

    pub(super) fn idle(&self, dir: &Path) -> bool {
        self.locked && matches!(dir.join("state.sqlite3-wal").try_exists(), Ok(false))
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // A forked process can hold another descriptor for this same lock
        // until exec. Release it explicitly once the connection has closed.
        if self.locked {
            let _ = self.dir.unlock();
        }
    }
}
