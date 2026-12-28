//! Read a bounded tree below each pinned root. Record every file and directory
//! so replacements can invalidate the scan before any package becomes visible.
use super::{Package, header};
use crate::confined::{identity, proc_fds, reopen, resolve, staged_path};
use rustix::fs::{CWD, Dir, Mode, OFlags, ResolveFlags, openat2};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
};

const DIRECTORY: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY);
const MAX_SKILLS: usize = 128;

fn open(path: &Path) -> Option<File> {
    openat2(
        CWD,
        path,
        DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )
    .ok()
    .map(File::from)
}

fn names(directory: &File, limit: usize) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for item in Dir::read_from(directory).ok()? {
        let item = item.ok()?;
        let name = item.file_name().to_str().ok()?;
        if matches!(name, "." | "..") {
            continue;
        }
        if names.len() == limit
            || name.len() > 128
            || name.starts_with('.')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return None;
        }
        names.push(name.to_owned());
    }
    Some(names)
}

struct Scan<'a> {
    path: &'a Path,
    root: File,
    fds: File,
    root_id: [u64; 7],
    seen: Vec<(String, [u64; 7])>,
}

impl<'a> Scan<'a> {
    fn start(path: &'a Path) -> Option<Self> {
        if !path.is_absolute() || path.to_str()?.chars().any(char::is_control) {
            return None;
        }
        let root = open(path)?;
        if path.canonicalize().ok()?.as_os_str() != path.as_os_str() {
            return None;
        }
        let fds = proc_fds(&root)?;
        let root_id = identity(&root.metadata().ok()?);
        Some(Self {
            path,
            root,
            fds,
            root_id,
            seen: Vec::new(),
        })
    }

    fn read(&mut self, name: &str) -> Option<BTreeMap<String, String>> {
        let mut files = BTreeMap::new();
        let mut remaining = 64 * 1024_u64;
        let mut entries = 32;
        let mut directories = vec![String::new()];
        while let Some(prefix) = directories.pop() {
            let path = format!("{name}{prefix}");
            let dir = resolve(&self.root, &path, DIRECTORY).ok()?;
            self.seen.push((path, identity(&dir.metadata().ok()?)));
            for child in names(&dir, entries)? {
                entries -= 1;
                let relative = format!("{prefix}/{child}");
                let path = format!("{name}{relative}");
                let pin = resolve(&self.root, &path, OFlags::PATH).ok()?;
                let meta = pin.metadata().ok()?;
                if meta.is_dir() {
                    if relative.matches('/').count() > 4 {
                        return None;
                    }
                    directories.push(relative);
                    continue;
                }
                if !meta.is_file() || meta.nlink() != 1 {
                    return None;
                }
                remaining = remaining.checked_sub(meta.len())?;
                self.seen.push((path, identity(&meta)));
                let mut text = String::new();
                let file = reopen(&self.fds, &pin).ok()?;
                file.take(meta.len() + 1).read_to_string(&mut text).ok()?;
                if text.len() as u64 != meta.len() || text.contains('\0') {
                    return None;
                }
                files.insert(relative[1..].to_owned(), text);
            }
        }
        Some(files)
    }

    fn verify(self) -> Option<()> {
        for (path, before) in self.seen {
            let current = resolve(&self.root, &path, OFlags::PATH).ok()?;
            if identity(&current.metadata().ok()?) != before {
                return None;
            }
        }
        (identity(&open(self.path)?.metadata().ok()?) == self.root_id).then_some(())
    }
}

// Catalog digests intentionally bind the physical root and label. Compare
// staged copies by relative file name and bytes without exposing either.
#[derive(PartialEq)]
pub(crate) struct Tree(BTreeMap<String, String>);

pub(crate) fn staged<const N: usize>(
    name: &str,
    paths: [Option<&str>; N],
) -> Option<[Option<Tree>; N]> {
    if !header::slug(name) {
        return None;
    }
    let root = std::env::current_dir().ok()?;
    let mut scan = Scan::start(&root)?;
    let mut trees = [const { None }; N];
    for (tree, path) in trees.iter_mut().zip(paths) {
        let Some(path) = path else { continue };
        if !staged_path(path) || path.rsplit('/').next()? != name {
            return None;
        }
        let files = scan.read(path)?;
        let header = header::parse(files.get("SKILL.md")?)?;
        if header.name != name || !header.supported() {
            return None;
        }
        *tree = Some(Tree(files));
    }
    scan.verify()?;
    Some(trees)
}

pub(super) fn discover(roots: &[(&str, &Path)]) -> Option<BTreeMap<String, Package>> {
    if !(1..=8).contains(&roots.len()) {
        return None;
    }
    let mut labels = BTreeSet::new();
    let mut identities = BTreeSet::new();
    let mut scans = Vec::new();
    let mut packages = BTreeMap::new();
    for &(label, path) in roots {
        if !header::slug(label) || !labels.insert(label) {
            return None;
        }
        let mut scan = Scan::start(path)?;
        if !identities.insert((scan.root_id[0], scan.root_id[1])) {
            return None;
        }
        for name in names(&scan.root, MAX_SKILLS - packages.len())? {
            if !header::slug(&name) {
                return None;
            }
            let mut resources = scan.read(&name)?;
            let id = format!("{label}/{name}");
            let directory = path.join(&name);
            let mut hash = blake3::Hasher::new_derive_key("kaji/skills/content/1");
            serde_json::to_writer(&mut hash, &(&id, &directory, &resources)).ok()?;
            let header = header::parse(&resources.remove("SKILL.md")?)?;
            if header.name != name {
                return None;
            }
            packages.insert(
                id,
                Package {
                    directory,
                    digest: hash.finalize().to_hex().to_string(),
                    header,
                    resources,
                },
            );
        }
        scans.push(scan);
    }
    for scan in scans {
        scan.verify()?;
    }
    Some(packages)
}

#[test]
fn a_replaced_resource_invalidates_the_pending_scan() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("guide");
    fs::create_dir(&package).unwrap();
    fs::write(package.join("notes"), "first").unwrap();
    let mut scan = Scan::start(dir.path()).unwrap();
    assert_eq!(scan.read("guide").unwrap()["notes"], "first");
    fs::write(package.join("other"), "first").unwrap();
    fs::rename(package.join("other"), package.join("notes")).unwrap();
    assert!(scan.verify().is_none());
}
