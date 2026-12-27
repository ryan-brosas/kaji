#![forbid(unsafe_code)]
//! Linux-only research fixture for owned temporary files, not a workspace API.
//!
//! `NO_XDEV` is requested but no mount crossing is created. The hard-link check
//! is an application policy after opening, not an `openat2` guarantee. Its
//! link count is a point-in-time observation. A held descriptor does not make
//! file content immutable. The fixture does not test concurrent external
//! writers, special-file open side effects, network filesystems, or other hosts.

#[cfg(not(target_os = "linux"))]
compile_error!("this experiment requires Linux openat2");

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use rustix::{
        fs::{FileType, Mode, OFlags, ResolveFlags, fstat, open, openat2},
        io::Errno,
    };
    use std::{
        fs::{self, DirBuilder, File},
        io::Read,
        os::{fd::OwnedFd, unix::fs::DirBuilderExt},
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Workspace {
        parent: PathBuf,
        root: OwnedFd,
    }

    impl Workspace {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let parent = std::env::temp_dir().join(format!(
                "kaji-open-{}-{time}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            DirBuilder::new().mode(0o700).create(&parent).unwrap();
            fs::create_dir(parent.join("root")).unwrap();
            let root = open(
                parent.join("root"),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .unwrap();
            Self { parent, root }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.parent.join("root").join(name)
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.parent);
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Rejected {
        System(Errno),
        NotRegular,
        MultipleLinks,
    }

    fn raw_open(root: &OwnedFd, name: &str) -> rustix::io::Result<OwnedFd> {
        openat2(
            root,
            name,
            OFlags::RDONLY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
        )
    }

    fn checked_open(root: &OwnedFd, name: &str) -> Result<File, Rejected> {
        let fd = raw_open(root, name).map_err(Rejected::System)?;
        let stat = fstat(&fd).map_err(Rejected::System)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            return Err(Rejected::NotRegular);
        }
        if stat.st_nlink != 1 {
            return Err(Rejected::MultipleLinks);
        }
        Ok(fd.into())
    }

    fn contents(mut file: File) -> String {
        let mut data = String::new();
        file.read_to_string(&mut data).unwrap();
        data
    }

    #[test]
    fn regular_file_opens_but_symlink_and_parent_escape_are_denied() {
        let w = Workspace::new();
        fs::write(w.path("good"), "inside").unwrap();
        fs::write(w.parent.join("outside"), "outside").unwrap();
        fs::create_dir(w.path("directory")).unwrap();
        std::os::unix::fs::symlink("good", w.path("link")).unwrap();

        assert_eq!(contents(checked_open(&w.root, "good").unwrap()), "inside");
        assert_eq!(
            checked_open(&w.root, "directory").unwrap_err(),
            Rejected::NotRegular
        );
        let link = checked_open(&w.root, "link").unwrap_err();
        let escape = checked_open(&w.root, "../outside").unwrap_err();
        assert_eq!(link, Rejected::System(Errno::LOOP));
        assert_eq!(escape, Rejected::System(Errno::XDEV));
        println!("regular allowed; symlink={link:?}; parent escape={escape:?}");
    }

    #[test]
    fn multiply_linked_file_is_withheld_by_the_additional_policy() {
        let w = Workspace::new();
        fs::write(w.path("original"), "private fixture").unwrap();
        fs::hard_link(w.path("original"), w.path("alias")).unwrap();

        let raw = raw_open(&w.root, "alias").unwrap();
        assert_eq!(fstat(&raw).unwrap().st_nlink, 2);
        for name in ["original", "alias"] {
            assert_eq!(
                checked_open(&w.root, name).unwrap_err(),
                Rejected::MultipleLinks
            );
        }
        println!("openat2 allowed the hard link; nlink=2 and the policy withheld both names");
    }

    #[test]
    fn held_descriptor_and_reopened_name_differ_after_rename() {
        let w = Workspace::new();
        fs::write(w.path("target"), "before").unwrap();
        let held = checked_open(&w.root, "target").unwrap();
        fs::write(w.path("replacement"), "after").unwrap();
        fs::rename(w.path("replacement"), w.path("target")).unwrap();
        let reopened = checked_open(&w.root, "target").unwrap();

        assert_ne!(
            fstat(&held).unwrap().st_ino,
            fstat(&reopened).unwrap().st_ino
        );
        assert_eq!(contents(held), "before");
        assert_eq!(contents(reopened), "after");
        println!("held descriptor read before; reopened name read after");
    }
}
