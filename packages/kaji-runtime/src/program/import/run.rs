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
    /// Use a saved decision or a completed report. Never connect to the server.
    Resume(&'a Path),
}

const INVALID: &str = "invalid_import_run";
const UNCERTAIN: &str = "import_uncertain";
// The VM permits 1 MiB of retained receipts and 256 KiB of output.
// Leave room for the projected query, framing and JSON escapes.
const RUN_LIMIT: usize = 2 * 1024 * 1024;
// A validated term or compact list can never contain a literal newline.
const REPORT: &str = "report-v1\n";

impl QueryProgram {
    fn open_record<'a>(
        &self,
        root: &Path,
        expected: &[(String, String)],
        binding: &str,
        run: RunFile<'a>,
    ) -> Result<Record<'a>, Error> {
        if binding.len() != 64
            || !binding
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        {
            return Err(Error::Runtime(INVALID));
        }
        let files = expected.iter().map(|(path, _)| path.clone()).collect();
        let (_, scope) = open_files(root, files)?;
        run.open(root, &scope, &self.0.image.id(), expected, binding)
            .map_err(Error::Runtime)
    }

    /// Save the entire result, including local excerpts, in an exclusive
    /// private file. A run interrupted before completion stays uncertain.
    /// Recover with [Self::run_saved] and [RunFile::Resume].
    pub fn record_report(
        self,
        root: &Path,
        expected: &[(String, String)],
        binding: &str,
        path: &Path,
        lookup: impl FnOnce() -> Result<String, &'static str>,
    ) -> Result<(Report, Option<String>), Error> {
        let mut record = self.open_record(root, expected, binding, RunFile::Record(path))?;
        let mut query = None;
        let report = self.run_pinned(root, expected, || {
            let value = lookup()?;
            query = Some(value.clone());
            Ok(value)
        })?;
        let data =
            serde_json::to_string(&(&query, &report)).map_err(|_| Error::Runtime(INVALID))?;
        record
            .finish(&format!("{REPORT}{data}"))
            .map_err(Error::Runtime)?;
        Ok((report, query.map(|q| query_receipt(binding, &q))))
    }

    /// Bind one conditional lookup to the operator's [super::binding_receipt].
    /// Decision-only records re-evaluate local reads. A completed report
    /// rechecks the grants and returns historical evidence without restoring
    /// the guest or installing any handles in a new inspector.
    /// The optional return value is the original query receipt, absent on skip.
    pub fn run_saved(
        self,
        root: &Path,
        expected: &[(String, String)],
        binding: &str,
        run: RunFile<'_>,
        lookup: impl FnOnce() -> Result<String, &'static str>,
    ) -> Result<(Report, Option<String>), Error> {
        let mut record = self.open_record(root, expected, binding, run)?;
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
                let query = record.read().map_err(Error::Runtime)?;
                if let Some(data) = query.strip_prefix(REPORT) {
                    let (value, report): (Option<String>, Report) =
                        serde_json::from_str(data).map_err(|_| Error::Runtime(INVALID))?;
                    if let Some(q) = &value {
                        if list {
                            import_list(q).map_err(Error::Runtime)?;
                        } else {
                            validate_import_query(q).map_err(Error::Runtime)?;
                        }
                        receipt = Some(query_receipt(binding, q));
                    }
                    if report.evidence.len() > report.calls
                        || report.calls.saturating_add(usize::from(value.is_some()))
                            > self.0.image.cost.children
                        || report.bytes_read > crate::actions::READ_BUDGET
                    {
                        return Err(Error::Runtime(INVALID));
                    }
                    let files = expected.iter().map(|(path, _)| path.clone()).collect();
                    report.check_files(root, files, expected)?;
                    return Ok((report, receipt));
                }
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
    fn finish(&mut self, payload: &str) -> Result<(), &'static str> {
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
        let digest = query_receipt(&self.id, payload);
        if self.id.len() + digest.len() + 2 + payload.len() > RUN_LIMIT {
            return Err(INVALID);
        }
        write!(self.file, "{digest}\n{payload}")
            .and_then(|_| self.file.sync_all())
            .map_err(|_| UNCERTAIN)
    }

    fn read(self) -> Result<String, &'static str> {
        let mut bytes = String::new();
        (&self.file)
            .take(RUN_LIMIT as u64 + 1)
            .read_to_string(&mut bytes)
            .map_err(|_| INVALID)?;
        let (id, rest) = bytes.split_once('\n').ok_or(UNCERTAIN)?;
        if id != self.id || bytes.len() > RUN_LIMIT {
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
    assert_eq!(reader.read().unwrap(), "needle");
    drop(inherited);
}
