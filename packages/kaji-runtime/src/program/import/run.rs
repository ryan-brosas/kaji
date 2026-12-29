//! One private file per invocation. Only the exclusive creator may dispatch.
//! A partial file never becomes permission to retry an external request.
use super::{QueryProgram, private_parent, query_receipt};
use crate::{
    confined,
    guest::vm::{import_list, validate_import_query},
    program::{Error, Report, open_files},
};
use rustix::{
    fs::{Mode, OFlags, openat},
    process::geteuid,
};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

/// An absolute path in an operator-owned private directory outside the workspace.
#[derive(Clone, Copy)]
pub enum RunFile<'a> {
    /// Reserve a new file before executing the program.
    Record(&'a Path),
    /// Use an existing saved decision. Never connect to the server.
    Resume(&'a Path),
}

const INVALID: &str = "invalid_import_run";
const UNCERTAIN: &str = "import_uncertain";

impl QueryProgram {
    /// Bind one conditional lookup to the operator's [super::binding_receipt].
    /// Re-evaluate local reads on resume. Never restore a guest-supplied frame.
    /// The optional return value is the original query receipt, absent on skip.
    pub fn run_saved(
        self,
        root: &Path,
        expected: &[(String, String)],
        binding: &str,
        run: RunFile<'_>,
        lookup: impl FnOnce() -> Result<String, &'static str>,
    ) -> Result<(Report, Option<String>), Error> {
        if binding.len() != 64
            || !binding
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(Error::Runtime(INVALID));
        }
        let files = expected.iter().map(|(path, _)| path.clone()).collect();
        let (_, scope) = open_files(root, files)?;
        let mut record = run
            .open(root, &scope, &self.0.image.id(), expected, binding)
            .map_err(Error::Runtime)?;
        let mut receipt = None;
        let list = self.0.image.profile() == crate::program::ImageProfile::ImportListV1;
        let report = match run {
            RunFile::Record(_) => {
                let report = self.run_pinned(root, expected, || {
                    let query = lookup()?;
                    // Never mark malformed responses as completed lookups.
                    if list {
                        import_list(&query)?;
                    } else {
                        validate_import_query(&query)?;
                    }
                    record.finish(&query)?;
                    receipt = Some(query_receipt(binding, &query));
                    Ok(query)
                })?;
                if receipt.is_none() {
                    // An empty query is never valid, so it encodes a skipped call.
                    record.finish("").map_err(Error::Runtime)?;
                }
                report
            }
            RunFile::Resume(_) => {
                let query = record
                    .read(if list { 8192 } else { 512 })
                    .map_err(Error::Runtime)?;
                let skipped = query.is_empty();
                let report = self.run_pinned(root, expected, || {
                    // The VM validates the saved response at the same typed
                    // instruction as a fresh result.
                    receipt = Some(query_receipt(binding, &query));
                    Ok(query)
                })?;
                if skipped != receipt.is_none() {
                    return Err(Error::Runtime(INVALID));
                }
                report
            }
        };
        Ok((report, receipt))
    }
}

struct Record<'a> {
    file: File,
    path: &'a Path,
    id: String,
}

impl Drop for Record<'_> {
    fn drop(&mut self) {
        // A concurrent fork can keep the file open until exec. Release the
        // lock when this invocation ends so an immediate replay can read it.
        let _ = self.file.unlock();
    }
}

impl<'a> RunFile<'a> {
    fn open(
        self,
        root: &Path,
        scope: &str,
        image: &str,
        revisions: &[(String, String)],
        binding: &str,
    ) -> Result<Record<'a>, &'static str> {
        let (path, create) = match self {
            Self::Record(path) => (path, true),
            Self::Resume(path) => (path, false),
        };
        let root = root.canonicalize().map_err(|_| INVALID)?;
        let dir = private_parent(path, &root).ok_or(INVALID)?;
        let name = path.file_name().and_then(|n| n.to_str()).ok_or(INVALID)?;
        if name == ".git"
            || path.starts_with(&root)
            || path.with_file_name(name).as_os_str() != path.as_os_str()
        {
            return Err(INVALID);
        }
        let proc = confined::proc_fds(&dir).ok_or(INVALID)?;
        let mut file = if create {
            let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC;
            File::from(openat(&dir, name, flags, Mode::RUSR | Mode::WUSR).map_err(|_| INVALID)?)
        } else {
            let pin = confined::resolve(&dir, name, OFlags::PATH).map_err(|_| INVALID)?;
            if !pin.metadata().map_err(|_| INVALID)?.is_file() {
                return Err(INVALID);
            }
            confined::reopen(&proc, &pin).map_err(|_| INVALID)?
        };
        let meta = file.metadata().map_err(|_| INVALID)?;
        if meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
            return Err(INVALID);
        }
        let mut digest = blake3::Hasher::new_derive_key("kaji MCP import run v1");
        serde_json::to_writer(
            &mut digest,
            &(
                path,
                meta.dev(),
                meta.ino(),
                scope,
                image,
                revisions,
                binding,
            ),
        )
        .map_err(|_| INVALID)?;
        let id = format!("kaji-import-v1 {}", digest.finalize().to_hex());
        if create {
            file.try_lock().map_err(|_| INVALID)?;
            writeln!(file, "{id}")
                .and_then(|_| file.sync_all())
                .and_then(|_| dir.sync_all())
                .map_err(|_| INVALID)?;
        } else {
            file.try_lock_shared().map_err(|_| UNCERTAIN)?;
        }
        Ok(Record { file, path, id })
    }
}

impl Record<'_> {
    fn finish(&mut self, query: &str) -> Result<(), &'static str> {
        // The server may have taken time to reply. Do not write its result
        // to an unlinked, replaced or newly shared file.
        let held = self.file.metadata().map_err(|_| UNCERTAIN)?;
        let current = self.path.symlink_metadata().map_err(|_| UNCERTAIN)?;
        if held.dev() != current.dev()
            || held.ino() != current.ino()
            || current.nlink() != 1
            || current.mode() & 0o077 != 0
            || current.uid() != geteuid().as_raw()
        {
            return Err(UNCERTAIN);
        }
        let digest = query_receipt(&self.id, query);
        write!(self.file, "{digest}\n{query}")
            .and_then(|_| self.file.sync_all())
            .map_err(|_| UNCERTAIN)
    }

    fn read(self, limit: usize) -> Result<String, &'static str> {
        let mut bytes = String::new();
        (&self.file)
            .take(limit as u64 + 1)
            .read_to_string(&mut bytes)
            .map_err(|_| INVALID)?;
        let (id, rest) = bytes.split_once('\n').ok_or(UNCERTAIN)?;
        if id != self.id || bytes.len() > limit {
            return Err(INVALID);
        }
        let (digest, query) = rest.split_once('\n').ok_or(UNCERTAIN)?;
        if query_receipt(id, query) != digest {
            return Err(INVALID);
        }
        // A terminated writer could have left complete bytes in the page cache.
        self.file.sync_all().map_err(|_| UNCERTAIN)?;
        Ok(query.to_owned())
    }
}

#[test]
fn completed_record_releases_the_lock_even_if_a_child_inherited_the_file() {
    use std::os::unix::fs::PermissionsExt;

    let private = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    std::fs::set_permissions(private.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = private.path().join("run");
    let open = || RunFile::Resume(&path).open(root.path(), "scope", "image", &[], "binding");
    let mut writer = RunFile::Record(&path)
        .open(root.path(), "scope", "image", &[], "binding")
        .unwrap();
    // A fork retains the same open file description until exec.
    let inherited = writer.file.try_clone().unwrap();
    writer.finish("needle").unwrap();
    assert!(matches!(open(), Err(UNCERTAIN)));
    drop(writer);
    let reader = open().unwrap();
    assert_eq!(reader.read(512).unwrap(), "needle");
    drop(inherited);
}
