//! The source is read through a private index and a detached, shallow HEAD.
//! Only reference resolution runs in the original Git administration directory.
use rustix::{
    fs::{AtFlags, CWD, Mode, OFlags, ResolveFlags, fcntl_setfl, openat2, statat},
    io::Errno,
    process::{Pid, Signal, kill_process_group},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Error, ErrorKind, Read, Result, Seek, Write},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

// Private checkout verification compares the exact Git blobs. Never
// convert line endings, expand identifiers or run checkout filters.
const RAW_ATTRS: &[u8] = b"* -text -crlf -ident -filter -working-tree-encoding -eol\n";

const MAX_FILE: u64 = 16 << 20;
const MAX_TREE: u64 = 128 << 20;
const MAX_OUTPUT: usize = 8 << 20;
const MAX_FILES: usize = 20_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Snapshot {
    pub head: String,
    pub dirty: Vec<String>,
    pub fingerprint: String,
}

fn invalid() -> Error {
    Error::new(
        ErrorKind::InvalidData,
        "unsupported or changed Git workspace",
    )
}

fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(invalid()) }
}

fn utf8(bytes: &[u8]) -> Result<&str> {
    str::from_utf8(bytes).map_err(|_| invalid())
}

fn config(id: &str) -> Result<&'static str> {
    require(id.bytes().all(|b| b.is_ascii_hexdigit()))?;
    match id.len() {
        40 => Ok(""),
        64 => Ok("[core]\nrepositoryFormatVersion = 1\n[extensions]\nobjectFormat = sha256\n"),
        _ => Err(invalid()),
    }
}

#[derive(Clone)]
struct Repo {
    root: PathBuf,
    admin: PathBuf,
    objects: Option<PathBuf>,
    index: Option<PathBuf>,
}

impl Repo {
    fn at(root: &Path) -> Result<Self> {
        require(root.symlink_metadata()?.is_dir())?;
        let root = root.canonicalize()?;
        Ok(Self {
            admin: root.join(".git"),
            root,
            objects: None,
            index: None,
        })
    }

    fn init(&self, head: &str) -> Result<()> {
        let config = config(head)?;
        fs::create_dir(&self.admin)?;
        fs::create_dir(self.admin.join("refs"))?;
        fs::create_dir_all(self.admin.join("objects/pack"))?;
        fs::write(self.admin.join("config"), config)?;
        for name in ["HEAD", "shallow"] {
            fs::write(self.admin.join(name), format!("{head}\n"))?;
        }
        Ok(())
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        // Spool bounded input so a child that stops consuming stdin cannot
        // prevent the parent from draining stdout or observing the deadline.
        let stdin = if input.is_empty() {
            Stdio::null()
        } else {
            let mut file = tempfile::tempfile_in("/tmp")?;
            file.write_all(input)?;
            file.rewind()?;
            Stdio::from(file)
        };
        let mut cmd = Command::new("git");
        cmd.current_dir(&self.root)
            .env_clear()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .env("GIT_DIR", &self.admin)
            .env("GIT_WORK_TREE", &self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "submodule.recurse=false",
                "-c",
                "core.quotePath=false",
            ])
            .args(args)
            .process_group(0)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(path) = &self.objects {
            cmd.env("GIT_OBJECT_DIRECTORY", path);
        }
        if let Some(path) = &self.index {
            cmd.env("GIT_INDEX_FILE", path);
        }
        let mut child = cmd.spawn()?;
        let result = (|| {
            let mut pipe = child.stdout.take().ok_or_else(invalid)?;
            fcntl_setfl(&pipe, OFlags::NONBLOCK)?;
            let start = Instant::now();
            let mut bytes = Vec::new();
            let mut buf = [0; 16384];
            while start.elapsed() < Duration::from_secs(30) {
                match pipe.read(&mut buf) {
                    Ok(0) => {
                        if let Some(status) = child.try_wait()? {
                            return Ok((status, bytes));
                        }
                    }
                    Ok(n) => {
                        require(bytes.len() + n <= MAX_OUTPUT)?;
                        bytes.extend_from_slice(&buf[..n]);
                        continue;
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => (),
                    Err(e) => return Err(e),
                }
                thread::sleep(Duration::from_millis(1));
            }
            Err(ErrorKind::TimedOut.into())
        })();
        match result {
            Ok((status, bytes)) if status.success() => Ok(bytes),
            Ok((status, bytes)) if status.code() == Some(1) && args[0] == "merge-tree" => {
                // Git can emit a tree ID even on conflict. Only expose the
                // bounded, escaped stage records for the operator.
                let output = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
                let stages = output.lines().skip(1).take(24).collect::<Vec<_>>();
                Err(Error::other(format!(
                    "patches conflict, supply a complete resolution for {stages:?}"
                )))
            }
            // A successful --no-index comparison exits 1 for different files.
            Ok((status, bytes))
                if status.code() == Some(1) && args.starts_with(&["diff", "--no-index"]) =>
            {
                Ok(bytes)
            }
            Ok(_) => Err(Error::other(format!(
                "git {} refused the operation",
                args[0]
            ))),
            Err(e) => {
                if let Some(pid) = Pid::from_raw(child.id() as i32) {
                    let _ = kill_process_group(pid, Signal::KILL);
                }
                child.wait()?;
                Err(e)
            }
        }
    }

    fn oid(&self, args: &[&str]) -> Result<String> {
        let bytes = self.run(args, &[])?;
        let id = utf8(&bytes)?.trim_end();
        config(id)?;
        Ok(id.to_owned())
    }

    fn source_head(&self) -> Result<String> {
        require(
            self.admin.symlink_metadata()?.is_dir()
                && self.admin.join("objects").symlink_metadata()?.is_dir(),
        )?;
        for name in [
            "commondir",
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-apply",
            "rebase-merge",
            "objects/info/alternates",
        ] {
            require(!self.admin.join(name).try_exists()?)?;
        }
        self.oid(&["rev-parse", "--verify", "HEAD"])
    }
}

fn read_regular(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = File::from(openat2(
        CWD,
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?);
    let m = file.metadata()?;
    require(m.is_file() && m.nlink() == 1 && m.len() <= limit)?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    require(bytes.len() as u64 == m.len())?;
    Ok(bytes)
}

// A split index names its shared base in the same administrative
// directory. Let Git resolve the extension and verify its checksum in
// private storage, without refreshing a shared index in the source.
fn copy_index(source: &Path, destination: &Path, hash_len: usize) -> Result<()> {
    let index = read_regular(&source.join("index"), MAX_FILE)?;
    let mut private = File::create_new(destination.join("index"))?;
    private.write_all(&index)?;
    // Copying an index gives it a later timestamp and can make Git trust
    // stale stat entries. Force Git's racy-clean content check in the copy.
    // Git treats a zero timestamp as an index that has never been written.
    private.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1))?;
    if !index.windows(4).any(|bytes| bytes == b"link") {
        return Ok(());
    }
    let mut left = MAX_TREE;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        if name
            .to_str()
            .and_then(|s| s.strip_prefix("sharedindex."))
            .is_some_and(|id| id.len() == hash_len && id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            let bytes = read_regular(&entry.path(), left.min(MAX_FILE))?;
            require(!bytes.is_empty())?;
            left -= bytes.len() as u64;
            fs::write(destination.join(name), bytes)?;
        }
    }
    Ok(())
}

pub(super) fn snapshot(source: &Path) -> Result<Snapshot> {
    let (_scratch, repo, head) = source_index(source)?;
    status(&repo, head, None)
}

fn source_index(source: &Path) -> Result<(tempfile::TempDir, Repo, String)> {
    let mut repo = Repo::at(source)?;
    let head = repo.source_head()?;
    let scratch = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let source_admin = repo.admin.clone();
    repo.objects = Some(repo.admin.join("objects"));
    repo.admin = scratch.path().join(".git");
    repo.init(&head)?;
    copy_index(&source_admin, &repo.admin, head.len())?;
    Ok((scratch, repo, head))
}

fn status(repo: &Repo, head: String, clean_target: Option<&str>) -> Result<Snapshot> {
    // Exclude sparse, assume-unchanged, unmerged and submodule entries.
    // They cannot be faithfully inventoried by this regular-file adapter.
    let flags = repo.run(&["ls-files", "-sv", "-z"], &[])?;
    require(
        utf8(&flags)?
            .split_terminator('\0')
            .all(|f| f.starts_with("H 100644 ") || f.starts_with("H 100755 ")),
    )?;
    let status = repo.run(
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--no-renames",
            "--ignore-submodules=all",
            "--untracked-files=all",
        ],
        &[],
    )?;
    let mut dirty = Vec::new();
    let mut hash = blake3::Hasher::new_derive_key("kaji/fix/1 source");
    hash.update(head.as_bytes()).update(&status);
    let mut remaining = MAX_TREE;
    for row in utf8(&status)?.split_terminator('\0') {
        require(dirty.len() < MAX_FILES)?;
        if let Some(name) = row.strip_prefix("? ") {
            dirty.push(format!("untracked {name:?}"));
            continue;
        }
        let mut fields = row.strip_prefix("1 ").ok_or_else(invalid)?.splitn(8, ' ');
        let [x, y] = fields.next().ok_or_else(invalid)?.as_bytes() else {
            return Err(invalid());
        };
        let name = fields.nth(6).ok_or_else(invalid)?;
        if Some(name) == clean_target {
            return Err(Error::other("replacement target has local changes"));
        }
        if *x != b'.' {
            dirty.push(format!("staged {} {name:?}", *x as char));
        }
        if *y != b'.' {
            dirty.push(format!("unstaged {} {name:?}", *y as char));
            if *y != b'D' {
                require(safe_name(name))?;
                let data = read_regular(&repo.root.join(name), remaining.min(MAX_FILE))?;
                remaining -= data.len() as u64;
                hash.update(blake3::hash(&data).as_bytes());
            }
        }
    }
    Ok(Snapshot {
        head,
        dirty,
        fingerprint: hash.finalize().to_hex().to_string(),
    })
}

/// Compare private copies of the committed bytes and the exact replacement.
/// The returned snapshot pins the commit for the rest of the proposal.
pub(super) fn replacement(
    source: &Path,
    name: &str,
    before: &Path,
    after: &Path,
) -> Result<(Snapshot, String)> {
    let before = read_regular(before, super::MAX_PATCH as u64)?;
    let after = read_regular(after, super::MAX_PATCH as u64)?;
    let edit = Replacement {
        before: utf8(&before)?.to_owned(),
        after: utf8(&after)?.to_owned(),
    };
    target(source, name)?.replace(name, &[edit])
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Replacement {
    pub before: String,
    pub after: String,
}

/// Resolve every snippet against the same preimage, including overlapping
/// occurrences. A replacement can neither enable nor invalidate another.
pub(super) fn edited_text(text: &str, edits: &[Replacement]) -> Result<String> {
    if !(1..=16).contains(&edits.len()) {
        return Err(Error::other("expected one to sixteen replacements"));
    }
    let mut changes = Vec::with_capacity(edits.len());
    for Replacement { before, after } in edits {
        if before.is_empty() || before == after || before.contains('\0') || after.contains('\0') {
            return Err(Error::other(
                "expected distinct text snippets and nonempty old text",
            ));
        }
        let Some(start) = text.find(before).filter(|&i| text.rfind(before) == Some(i)) else {
            return Err(Error::other("old text must occur exactly once"));
        };
        changes.push((start..start + before.len(), after));
    }
    changes.sort_unstable_by_key(|(range, _)| range.start);
    if changes
        .windows(2)
        .any(|pair| pair[0].0.end > pair[1].0.start)
    {
        return Err(Error::other("overlapping replacements"));
    }
    let mut updated = text.to_owned();
    for (range, after) in changes.into_iter().rev() {
        updated.replace_range(range, after);
    }
    if updated == text {
        return Err(Error::other("no change"));
    }
    Ok(updated)
}

pub(super) struct EditTarget {
    scratch: tempfile::TempDir,
    repo: Repo,
    pub base: Snapshot,
    create_for: Option<String>,
    executable: bool,
    pub text: String,
}

fn edit_name(name: &str) -> bool {
    safe_name(name) && !name.contains('"') && !name.contains(" b/")
}

pub(super) fn target(source: &Path, name: &str) -> Result<EditTarget> {
    require(edit_name(name))?;
    let (scratch, repo, head) = source_index(source)?;
    let base = status(&repo, head, Some(name))?;
    let files = repo.manifest("HEAD")?.0;
    let &(executable, size) = files
        .entries
        .get(name)
        .ok_or_else(|| Error::other("expected a committed file"))?;
    require(size <= 1 << 20)?;
    let original = repo.run(&["cat-file", "blob", &format!("HEAD:{name}")], &[])?;
    require(!original.contains(&0) && original == read_regular(&repo.root.join(name), size)?)?;
    let text = utf8(&original)?.to_owned();
    Ok(EditTarget {
        scratch,
        repo,
        base,
        create_for: None,
        executable,
        text,
    })
}

#[cfg(any(feature = "deepseek", test))]
pub(super) fn create_target(source: &Path, name: &str) -> Result<EditTarget> {
    require(edit_name(name))?;
    let (scratch, repo, head) = source_index(source)?;
    let parent = name.rsplit_once('/').map_or(".", |(parent, _)| parent);
    let files = repo.manifest("HEAD")?.0;
    if parent != "." {
        let prefix = format!("{parent}/");
        require(files.entries.keys().any(|path| path.starts_with(&prefix)))?;
    }
    // A recursive blob manifest omits empty trees. Check the literal entry too.
    require(
        repo.run(
            &["--literal-pathspecs", "ls-tree", "-z", "HEAD", "--", name],
            &[],
        )?
        .is_empty(),
    )?;
    let index = repo.run(&["ls-files", "-z"], &[])?;
    for path in utf8(&index)?.split_terminator('\0') {
        require(!Path::new(path).starts_with(name) && !Path::new(name).starts_with(path))?;
    }
    let base = status(&repo, head, None)?;
    require_absent(&repo.root, name)?;
    Ok(EditTarget {
        scratch,
        repo,
        base,
        create_for: Some(name.into()),
        executable: false,
        text: String::new(),
    })
}

// Git status can omit ignored files. Only ENOENT on the final component
// of an independently opened directory proves the target is absent.
pub(super) fn require_absent(source: &Path, name: &str) -> Result<()> {
    require(edit_name(name))?;
    let (parent, leaf) = name.rsplit_once('/').unwrap_or((".", name));
    let directory = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let root = openat2(
        CWD,
        source,
        directory,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )?;
    let dir = openat2(
        &root,
        parent,
        directory,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )?;
    require(matches!(
        statat(&dir, leaf, AtFlags::SYMLINK_NOFOLLOW),
        Err(Errno::NOENT)
    ))
}

impl EditTarget {
    #[cfg(any(feature = "deepseek", test))]
    pub(super) fn create(self, name: &str, content: &str) -> Result<(Snapshot, String)> {
        require(self.create_for.as_deref() == Some(name))?;
        require(
            !content.is_empty() && content.len() <= super::MAX_PATCH && !content.contains('\0'),
        )?;
        let lines = content.split_inclusive('\n').count();
        let mut patch = format!(
            "diff --git a/{name} b/{name}\nnew file mode 100644\n--- /dev/null\n+++ b/{name}\n@@ -0,0 +1,{lines} @@\n"
        );
        let suffix = if content.ends_with('\n') {
            ""
        } else {
            "\n\\ No newline at end of file\n"
        };
        require(patch.len() + lines + content.len() + suffix.len() <= super::MAX_PATCH)?;
        for line in content.split_inclusive('\n') {
            patch.push('+');
            patch.push_str(line);
        }
        patch.push_str(suffix);
        Ok((self.base, patch))
    }

    pub(super) fn replace(self, name: &str, edits: &[Replacement]) -> Result<(Snapshot, String)> {
        let Self {
            scratch,
            mut repo,
            base,
            create_for,
            executable,
            text,
        } = self;
        require(create_for.is_none())?;
        let text = text.as_str();
        let updated = edited_text(text, edits)?;
        repo.root = scratch.path().to_owned();
        repo.objects = None;
        let (left, right) = (format!("a/{name}"), format!("b/{name}"));
        for (file, bytes) in [(&left, text), (&right, updated.as_str())] {
            let path = repo.root.join(file);
            fs::create_dir_all(path.parent().ok_or_else(invalid)?)?;
            fs::write(&path, bytes)?;
            if executable {
                fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            }
        }
        let diff = repo.run(
            &[
                "diff",
                "--no-index",
                "--no-prefix",
                "--no-ext-diff",
                "--no-textconv",
                "--text",
                "--",
                &left,
                &right,
            ],
            &[],
        )?;
        let patch = utf8(&diff)?;
        require(
            patch.len() <= super::MAX_PATCH
                && patch.starts_with(&format!("diff --git {left} {right}\n")),
        )?;
        Ok((base, patch.to_owned()))
    }
}

fn safe_name(path: &str) -> bool {
    path.len() < 4096
        && !path.contains('\\')
        && !path.chars().any(char::is_control)
        && path.split('/').count() <= 64
        && path
            .split('/')
            .all(|s| !matches!(s, "" | "." | "..") && !s.eq_ignore_ascii_case(".git"))
}

#[derive(Default)]
struct Files {
    entries: BTreeMap<String, (bool, u64)>,
    bytes: u64,
}

impl Files {
    fn add(&mut self, name: &str, executable: bool, size: u64) -> Result<()> {
        require(self.entries.len() < MAX_FILES && size <= MAX_FILE && safe_name(name))?;
        self.bytes += size;
        require(
            self.bytes <= MAX_TREE
                && self
                    .entries
                    .insert(name.to_owned(), (executable, size))
                    .is_none(),
        )
    }

    fn scan(root: &Path, skip_admin: bool) -> Result<Self> {
        require(root.symlink_metadata()?.is_dir())?;
        let mut files = Self::default();
        let mut pending = vec![root.to_owned()];
        let mut count = 0;
        while let Some(dir) = pending.pop() {
            let mut entries = fs::read_dir(&dir)?.peekable();
            require(dir == root || entries.peek().is_some())?;
            for item in entries {
                count += 1;
                require(count <= 2 * MAX_FILES)?;
                let path = item?.path();
                let name = path
                    .strip_prefix(root)
                    .ok()
                    .and_then(Path::to_str)
                    .ok_or_else(invalid)?;
                if skip_admin && name == ".git" {
                    continue;
                }
                let meta = path.symlink_metadata()?;
                if meta.is_dir() {
                    require(safe_name(name))?;
                    pending.push(path);
                } else {
                    require(meta.is_file() && meta.nlink() == 1)?;
                    files.add(name, meta.mode() & 0o100 != 0, meta.len())?;
                }
            }
        }
        Ok(files)
    }
}

impl Repo {
    // Check modes and sizes *before* Git writes any working file.
    fn manifest(&self, tree: &str) -> Result<(Files, Vec<u8>)> {
        let listing = self.run(&["ls-tree", "-rlz", tree], &[])?;
        let mut files = Files::default();
        let mut hashes = Vec::new();
        for entry in utf8(&listing)?.split_terminator('\0') {
            let (attrs, name) = entry.split_once('\t').ok_or_else(invalid)?;
            let mut fields = attrs.split_ascii_whitespace();
            let executable = match fields.next() {
                Some("100644") => false,
                Some("100755") => true,
                _ => return Err(invalid()),
            };
            require(fields.next() == Some("blob"))?;
            let id = fields.next().ok_or_else(invalid)?;
            let size = fields
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(invalid)?;
            files.add(name, executable, size)?;
            hashes.extend_from_slice(id.as_bytes());
            hashes.push(b'\n');
        }
        Ok((files, hashes))
    }

    fn verify_files(&self, tree: &str, private: bool) -> Result<()> {
        let (expected, hashes) = self.manifest(tree)?;
        let actual = Files::scan(&self.root, private)?;
        require(actual.entries == expected.entries)?;
        // Compare raw blobs in path order, bypassing attribute conversion,
        // stat caches, ignore rules and assume-unchanged flags.
        let mut paths = Vec::new();
        for name in actual.entries.keys() {
            paths.extend_from_slice(b"./");
            paths.extend_from_slice(name.as_bytes());
            paths.push(b'\n');
        }
        require(self.run(&["hash-object", "--no-filters", "--stdin-paths"], &paths)? == hashes)
    }

    fn check_admin(&self, base: &str) -> Result<()> {
        self.check_layout(base, None)
    }

    fn check_layout(&self, base: &str, branch: Option<&str>) -> Result<()> {
        require(self.admin.symlink_metadata()?.is_dir())?;
        for entry in fs::read_dir(&self.admin)? {
            let entry = entry?;
            let meta = entry.path().symlink_metadata()?;
            match entry.file_name().to_str() {
                Some("objects" | "refs" | "info") if meta.is_dir() => {}
                Some("HEAD" | "shallow" | "config" | "index")
                    if meta.is_file() && meta.nlink() == 1 => {}
                _ => return Err(invalid()),
            }
        }
        let head = self.admin.join("HEAD");
        let refs = self.admin.join("refs");
        let detached = format!("{base}\n");
        require(read_regular(&self.admin.join("shallow"), 65)? == detached.as_bytes())?;
        if let Some(branch) = branch {
            let heads = refs.join("heads");
            require(
                fs::read_dir(&refs)?.count() == 1
                    && heads.symlink_metadata()?.is_dir()
                    && fs::read_dir(&heads)?.count() == 1
                    && read_regular(&heads.join(branch), 65)? == detached.as_bytes()
                    && read_regular(&head, 128)?
                        == format!("ref: refs/heads/{branch}\n").as_bytes(),
            )?;
        } else {
            require(fs::read_dir(refs)?.next().is_none())?;
            require(read_regular(&head, 65)? == detached.as_bytes())?;
        }
        require(read_regular(&self.admin.join("config"), 128)? == config(base)?.as_bytes())?;
        let info = self.admin.join("info");
        require(
            info.symlink_metadata()?.is_dir()
                && fs::read_dir(&info)?.count() == 1
                && read_regular(&info.join("attributes"), 128)? == RAW_ATTRS,
        )?;
        require(self.admin.join("index").symlink_metadata()?.is_file())?;
        for dir in fs::read_dir(self.admin.join("objects"))? {
            let dir = dir?;
            let name = dir.file_name();
            require(
                dir.file_type()?.is_dir()
                    && (name == "pack"
                        || name.to_str().is_some_and(|s| {
                            s.len() == 2 && s.bytes().all(|b| b.is_ascii_hexdigit())
                        })),
            )?;
            for item in fs::read_dir(dir.path())? {
                let m = item?.path().symlink_metadata()?;
                require(m.is_file() && m.nlink() == 1)?;
            }
        }
        Ok(())
    }

    // Pack only the selected revisions. Never copy repository configuration,
    // extra objects or links from the source into the receiving workspace.
    fn pack_from(&mut self, source: &Repo, revisions: &str) -> Result<()> {
        fs::create_dir(self.admin.join("info"))?;
        fs::write(self.admin.join("info/attributes"), RAW_ATTRS)?;
        self.objects = Some(source.admin.join("objects"));
        for revision in revisions.lines() {
            self.manifest(revision)?;
        }
        self.run(
            &[
                "pack-objects",
                "--revs",
                "--no-reuse-object",
                "--threads=1",
                "--window=0",
                ".git/objects/pack/pack",
            ],
            revisions.as_bytes(),
        )?;
        self.objects = None;
        Ok(())
    }

    fn checked_index(&self, base: &str) -> Result<String> {
        self.check_admin(base)?;
        let tree = self.oid(&["write-tree"])?;
        self.verify_files(&tree, true)?;
        Ok(tree)
    }

    fn base_tree(&self) -> Result<String> {
        self.oid(&["rev-parse", "--verify", "HEAD^{tree}"])
    }
}

pub(super) fn create(source: &Path, base: &str, dir: &Path) -> Result<()> {
    let src = Repo::at(source)?;
    require(src.source_head()? == base)?;
    let root = dir.join("tree");
    fs::create_dir(&root)?;
    let mut repo = Repo::at(&root)?;
    repo.init(base)?;
    repo.pack_from(&src, &format!("{base}\n"))?;
    repo.run(&["fsck", "--strict", "--full"], &[])?;
    repo.run(&["read-tree", "--reset", "-u", "HEAD"], &[])?;
    verify_base(dir, base)
}

pub(super) fn verify_base(dir: &Path, base: &str) -> Result<()> {
    let repo = Repo::at(&dir.join("tree"))?;
    require(repo.checked_index(base)? == repo.base_tree()?)
}

pub(super) fn verify_candidate(dir: &Path, base: &str, expected: &str) -> Result<()> {
    let repo = Repo::at(&dir.join("tree"))?;
    require(repo.checked_index(base)? == expected && repo.base_tree()? != expected)
}

/// The caller supplies a new, private staging root. Keep the accepted delta
/// staged on its base so review does not invent a commit or an author.
pub(super) fn stage_checkout(
    source: &Path,
    dir: &Path,
    patch: &[u8],
    receipt: &super::Checkout,
) -> Result<()> {
    create(source, &receipt.base, dir)?;
    apply(dir, &receipt.base, patch, &receipt.tree)?;
    let root = dir.join("tree");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
    let repo = Repo::at(&root)?;
    let name = format!("refs/heads/{}", receipt.branch);
    repo.run(
        &[
            "-c",
            "core.logAllRefUpdates=false",
            "update-ref",
            &name,
            &receipt.base,
            "",
        ],
        &[],
    )?;
    repo.run(
        &[
            "-c",
            "core.logAllRefUpdates=false",
            "symbolic-ref",
            "HEAD",
            &name,
        ],
        &[],
    )?;
    verify_checkout(&root, receipt)
}

pub(super) fn verify_checkout(root: &Path, receipt: &super::Checkout) -> Result<()> {
    let repo = Repo::at(root)?;
    repo.check_layout(&receipt.base, Some(&receipt.branch))?;
    // A complete replacement can leave the entire candidate readable
    // even when the commit at HEAD and its base objects have gone away.
    require(repo.base_tree()? != receipt.tree)?;
    repo.run(&["fsck", "--strict", "--full"], &[])?;
    // Compare the index directly. Writing a tree here could repair an
    // incomplete checkout while we were trying to diagnose it.
    repo.run(
        &["diff-index", "--quiet", "--cached", &receipt.tree, "--"],
        &[],
    )?;
    repo.verify_files(&receipt.tree, true)?;
    repo.check_layout(&receipt.base, Some(&receipt.branch))
}

pub(super) fn copy_inputs(source: &Path, destination: &Path) -> Result<()> {
    require(
        destination.symlink_metadata()?.is_dir() && fs::read_dir(destination)?.next().is_none(),
    )?;
    for (name, (executable, size)) in Files::scan(source, true)?.entries {
        let bytes = read_regular(&source.join(&name), size)?;
        require(bytes.len() as u64 == size)?;
        let path = destination.join(name);
        fs::create_dir_all(path.parent().ok_or_else(invalid)?)?;
        let mut file = File::create_new(path)?;
        file.write_all(&bytes)?;
        if executable {
            file.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

pub(super) fn verify_copy(root: &Path, copied: &Path, expected: &str) -> Result<()> {
    let mut repo = Repo::at(root)?;
    let head = read_regular(&repo.admin.join("HEAD"), 65)?;
    let head = utf8(&head)?.trim_end();
    repo.check_admin(head)?;
    let target = if expected == head {
        repo.base_tree()?
    } else {
        expected.to_owned()
    };
    require(repo.oid(&["write-tree"])? == target)?;
    require(copied.symlink_metadata()?.is_dir())?;
    repo.root = copied.canonicalize()?;
    repo.verify_files(&target, false)
}

pub(super) struct StagedDelta {
    pub baseline: String,
    pub paths: BTreeSet<String>,
}

/// Supply the exact staged delta to Contour. A synthetic commit points to
/// the original base tree without exposing history, commit text or identities.
pub(super) fn stage_delta(
    root: &Path,
    copy: &Path,
    base: &str,
    expected: &str,
) -> Result<StagedDelta> {
    let src = Repo::at(root)?;
    src.check_admin(base)?;
    // The source commit itself will be omitted from the sandbox. Check its
    // object identity here before trusting the referenced tree.
    src.run(&["fsck", "--strict", "--full"], &[])?;
    let tree = src.base_tree()?;
    config(expected)?;
    let mut staged = Repo::at(copy)?;
    staged.init(base)?;
    staged.pack_from(&src, &format!("{tree}\n{expected}\n"))?;
    let who = "Kaji <local@kaji.invalid> 0 +0000";
    let head = staged.run(
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        format!("tree {tree}\nauthor {who}\ncommitter {who}\n\nBase\n").as_bytes(),
    )?;
    let head = utf8(&head)?.trim_end();
    config(head)?;
    for name in ["HEAD", "shallow"] {
        fs::write(staged.admin.join(name), format!("{head}\n"))?;
    }
    staged.run(&["read-tree", expected], &[])?;
    staged.run(&["fsck", "--strict", "--full"], &[])?;
    require(staged.base_tree()? == tree && staged.checked_index(head)? == expected)?;
    let names = staged.run(
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            "HEAD",
        ],
        &[],
    )?;
    Ok(StagedDelta {
        baseline: head.to_owned(),
        paths: utf8(&names)?
            .split_terminator('\0')
            .map(str::to_owned)
            .collect(),
    })
}

// Only headers contain paths. Count each side of a hunk so a deletion
// starting with "-- " cannot be mistaken for a file header.
fn supported_patch(text: &str) -> bool {
    let mut left = 0usize;
    let mut right = 0usize;
    let mut hunk = false;
    for line in text.lines() {
        if line == "\\ No newline at end of file" {
            continue;
        }
        if left != 0 || right != 0 {
            match line.as_bytes().first() {
                Some(b' ') if left > 0 && right > 0 => {
                    left -= 1;
                    right -= 1;
                }
                Some(b'-') if left > 0 => left -= 1,
                Some(b'+') if right > 0 => right -= 1,
                _ => return false,
            }
        } else if let Some(header) = line.strip_prefix("@@ ") {
            let mut parts = header.split_whitespace();
            let count = |field: &str| {
                field
                    .split_once(',')
                    .map_or(Some(1), |(_, n)| n.parse::<usize>().ok())
            };
            let (Some(old), Some(new)) =
                (parts.next().and_then(count), parts.next().and_then(count))
            else {
                return false;
            };
            if parts.next() != Some("@@") {
                return false;
            }
            left = old;
            right = new;
            hunk = true;
        } else if !supported_header(line) {
            return false;
        }
    }
    hunk && left == 0 && right == 0
}

fn supported_header(line: &str) -> bool {
    // Git strips one leading path component. Reject ambiguous input, even
    // if stripping it would yield a valid relative name.
    if let Some(paths) = line.strip_prefix("diff --git a/") {
        return paths
            .split_once(" b/")
            .is_some_and(|(a, b)| a == b && safe_name(a));
    }
    for (sign, prefix) in [("--- ", "a/"), ("+++ ", "b/")] {
        if let Some(path) = line.strip_prefix(sign) {
            let path = path.trim_end_matches('\t');
            return path == "/dev/null" || path.strip_prefix(prefix).is_some_and(safe_name);
        }
    }
    line.starts_with("index ")
        || matches!(
            line,
            "new file mode 100644" | "deleted file mode 100644" | "deleted file mode 100755"
        )
}

fn projected(repo: &Repo, patch: &[u8]) -> Result<String> {
    require(patch.len() <= super::MAX_PATCH)?;
    let text = utf8(patch)?;
    require(!text.contains('\0') && supported_patch(text))?;
    let scratch = tempfile::tempdir_in(&repo.admin)?;
    let mut preview = repo.clone();
    preview.index = Some(scratch.path().join("index"));
    preview.run(&["read-tree", "HEAD"], &[])?;
    preview.run(&["apply", "--cached", "--whitespace=nowarn", "-"], patch)?;
    let id = preview.oid(&["write-tree"])?;
    require(id != repo.base_tree()?)?;
    preview.manifest(&id)?;
    Ok(id)
}

// Reconstruct both parents in disposable metadata. Never install objects,
// refs or checkout files in either accepted proposal or the source.
pub(super) fn integrate(
    source: &Path,
    base: &str,
    parents: [(&str, &str); 2],
    scratch: &Path,
    resolution: Option<String>,
    disjoint: bool,
) -> Result<String> {
    let tmp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(scratch)?;
    create(source, base, tmp.path())?;
    let repo = Repo::at(&tmp.path().join("tree"))?;
    if let Some(patch) = resolution {
        projected(&repo, patch.as_bytes())?;
        return Ok(patch);
    }
    // A project may specify a union merge driver that hides text conflicts.
    fs::write(
        repo.admin.join("info/attributes"),
        [RAW_ATTRS, b"* !merge !diff\n"].concat(),
    )?;
    let commit = |(patch, expected): (&str, &str)| {
        let tree = projected(&repo, patch.as_bytes())?;
        require(tree == expected)?;
        repo.oid(&[
            "-c",
            "user.name=Kaji",
            "-c",
            "user.email=kaji@example.invalid",
            "commit-tree",
            &tree,
            "-p",
            base,
            "-m",
            "Reviewed proposal",
        ])
    };
    let left = commit(parents[0])?;
    let right = commit(parents[1])?;
    if disjoint {
        let paths = |id: &str| {
            repo.run(
                &["diff", "--name-only", "--no-renames", "-z", "HEAD", id],
                &[],
            )
        };
        let a = paths(&left)?;
        let a: std::collections::HashSet<_> = utf8(&a)?.split_terminator('\0').collect();
        let b = paths(&right)?;
        if utf8(&b)?.split_terminator('\0').any(|p| a.contains(p)) {
            return Err(Error::other("fix and regression paths overlap"));
        }
    }
    let tree = repo.oid(&["merge-tree", "--write-tree", "--no-messages", &left, &right])?;
    let diff = repo.run(
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "HEAD",
            &tree,
            "--",
        ],
        &[],
    )?;
    require(projected(&repo, &diff)? == tree)?;
    Ok(utf8(&diff)?.to_owned())
}

// This copy was verified against HEAD by the caller. Apply only the
// independent test input here. The proposal's private index stays at HEAD.
pub(super) fn stage_regression(
    root: &Path,
    copy: &Path,
    patch: &[u8],
    expected: &str,
) -> Result<()> {
    let mut repo = Repo::at(root)?;
    require(projected(&repo, patch)? == expected)?;
    repo.root = copy.canonicalize()?;
    repo.run(&["apply", "--whitespace=nowarn", "-"], patch)?;
    repo.verify_files(expected, false)
}

pub(super) fn preview(dir: &Path, base: &str, patch: &[u8]) -> Result<String> {
    verify_base(dir, base)?;
    projected(&Repo::at(&dir.join("tree"))?, patch)
}

pub(super) fn apply(dir: &Path, base: &str, patch: &[u8], expected: &str) -> Result<()> {
    let repo = Repo::at(&dir.join("tree"))?;
    let actual = repo.checked_index(base)?;
    require(projected(&repo, patch)? == expected)?;
    if actual == expected {
        return Ok(());
    }
    require(actual == repo.base_tree()?)?;
    repo.run(
        &["apply", "--index", "--check", "--whitespace=nowarn", "-"],
        patch,
    )?;
    repo.run(&["apply", "--index", "--whitespace=nowarn", "-"], patch)?;
    verify_candidate(dir, base, expected)
}
