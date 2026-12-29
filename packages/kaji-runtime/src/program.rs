//! Check and run saved kaji-rust/1 source without a model or a session.
//! The host supplies fresh file grants for each invocation.
/// Versioned reader required for a compiled saved program.
pub use crate::guest::ir::Profile as ImageProfile;
pub use crate::guest::valid_payload_key;
pub use crate::model::stream::decode_object;
use crate::{
    actions::{Fault, Inspector, Page},
    guest::{
        check::{self, compile_with_payloads},
        execute,
        ir::{Image, Op, Request},
        valid_payloads,
    },
    session::Diagnostic,
};
use serde::Serialize;
use std::{collections::BTreeMap, fmt, path::Path};

#[cfg(all(feature = "deepseek", target_os = "linux"))]
pub mod import;

#[cfg(target_os = "linux")]
mod isolated;
#[cfg(target_os = "linux")]
pub use isolated::isolated_worker;

/// Open a regular program with no symlink traversal at the final component.
/// Bind the source bytes and identity for later revocation checks.
#[cfg(target_os = "linux")]
pub fn source(path: &Path) -> std::io::Result<(String, String)> {
    use rustix::fs::{Mode, OFlags, open};
    use std::{
        fs,
        io::{Error, Read},
        os::unix::fs::MetadataExt,
    };
    let file = fs::File::from(open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    let m = file.metadata()?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(Error::other("expected a regular program file"));
    }
    let mut text = String::new();
    file.take(8193).read_to_string(&mut text)?;
    if text.len() > 8192 {
        return Err(Error::other("program exceeds 8192 bytes"));
    }
    let bytes = serde_json::to_vec(&(m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), &text))?;
    Ok((text, blake3::hash(&bytes).to_hex().to_string()))
}

/// Static upper bounds for a single run. A branch may use less.
#[derive(Debug, Serialize)]
pub struct Bounds {
    pub calls: usize,
    pub parallel: usize,
    pub pushes: usize,
    pub page_bytes: usize,
    pub fuel: usize,
}

/// Compiled requirements. Operations cover all emitted calls, including
/// conditional paths. The image ID grants no access to files.
#[derive(Debug, Serialize)]
#[non_exhaustive]
pub struct Requirements {
    pub profile: ImageProfile,
    pub operations: Vec<&'static str>,
    pub image: String,
    pub bounds: Bounds,
}

/// Completed guest result and the successful tool receipts in request order.
#[derive(Debug, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub result: Result<serde_json::Value, String>,
    pub evidence: Vec<Page>,
    pub calls: usize,
    /// Physical file bytes, including evidence checks.
    pub bytes_read: usize,
}

/// Admission or execution failures. A guest's own Err is part of its report.
#[derive(Debug)]
pub enum Error {
    Compile(Diagnostic),
    InvalidFiles,
    Workspace(Fault),
    Runtime(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compile(d) => write!(
                f,
                "{} at bytes {}..{}. Expected {}. {}",
                d.code, d.start, d.end, d.expected, d.hint
            ),
            Self::InvalidFiles => f.write_str("expected 1–32 distinct relative file paths"),
            Self::Workspace(fault) => write!(f, "cannot bind workspace file grants ({fault:?})"),
            Self::Runtime(code) => f.write_str(code),
        }
    }
}

impl std::error::Error for Error {}

/// One verified program with all its named strings. Contains no file grants.
pub struct Invocation {
    image: Image,
    raw: String,
}

impl Invocation {
    /// Bind data before compilation. No payload is parsed as source.
    pub fn bind(source: &str, payloads: BTreeMap<String, String>) -> Result<Self, Error> {
        if !valid_payloads(&payloads) {
            return Err(Error::Runtime("invalid_payloads"));
        }
        Self::from_image(compile_with_payloads(source, payloads).map_err(compile_error)?)
    }

    fn from_image(image: Image) -> Result<Self, Error> {
        if !image.verify() {
            return Err(Error::Runtime("invalid_image"));
        }
        let raw = image.arguments();
        if raw.len() > 65536 {
            return Err(Error::Runtime("invalid_payloads"));
        }
        Ok(Self { image, raw })
    }

    pub fn requirements(&self) -> Requirements {
        requirements_for(&self.image)
    }

    /// Check an optional reviewed ID before opening any files.
    pub fn run(
        &self,
        root: &Path,
        files: Vec<String>,
        expected: Option<&str>,
    ) -> Result<Report, Error> {
        if expected.is_some_and(|id| id != self.image.id()) {
            return Err(Error::Runtime("image_mismatch"));
        }
        run_image(root, files, self, None)
    }
}

fn compile_error(d: check::Diagnostic) -> Error {
    Error::Compile(Diagnostic {
        code: d.code.into(),
        start: d.range.start,
        end: d.range.end,
        expected: d.expected.into(),
        hint: d.hint.into(),
    })
}

/// Check a program against one unknown imported string without opening files.
/// The actual value must still be bound and checked after the lookup.
#[cfg(all(feature = "deepseek", target_os = "linux"))]
pub fn check_import(source: &str, key: &str) -> Result<(), Error> {
    // A one-byte placeholder satisfies every current string, query and path
    // constraint; only the returned value can establish its actual validity.
    if !valid_payload_key(key) {
        return Err(Error::Runtime("invalid_payloads"));
    }
    let (image, used) =
        check::compile_with_payload_usage(source, [(key.to_owned(), "x".into())].into())
            .map_err(compile_error)?;
    if !used {
        return Err(Error::Runtime("unused_payload"));
    }
    Invocation::from_image(image)?;
    Ok(())
}

fn plain(source: &str) -> Result<Invocation, Error> {
    Invocation::bind(source, BTreeMap::new())
}

/// Check the entire program without opening a workspace or granting access.
pub fn check(source: &str) -> Result<Bounds, Error> {
    Ok(bounds(&plain(source)?.image))
}

fn bounds(image: &Image) -> Bounds {
    let cost = image.cost;
    Bounds {
        calls: cost.children,
        parallel: cost.parallel,
        pushes: cost.pushes,
        page_bytes: cost.page_bytes,
        fuel: cost.fuel,
    }
}

/// Inspect the verified image without opening a workspace. Literal text,
/// paths and operation arguments stay out of this report.
pub fn requirements(source: &str) -> Result<Requirements, Error> {
    Ok(plain(source)?.requirements())
}

fn requirements_for(image: &Image) -> Requirements {
    let mut operations = Vec::new();
    for op in &image.code {
        if matches!(op, Op::ImportQuery(_)) {
            operations.push("import_query");
        } else if matches!(op, Op::ImportList(_)) {
            operations.push("import_list");
        }
        if let Op::Call(_, requests) = op {
            operations.extend(requests.iter().map(|request| match request {
                Request::Find(_) | Request::FindBounded(..) => "find",
                Request::Grep(_) => "grep",
                Request::GrepAll(_) => "grep_all",
                Request::GrepAllIn(..) => "grep_all_in",
                Request::Lookup(_) => "lookup",
                Request::GrepIn(..) => "grep_in",
                Request::LookupIn(..) => "lookup_in",
                Request::Read(..) => "read",
                Request::File(_) => "file",
                Request::Ls(_) => "ls",
                Request::ReadAt(..) => "read_at",
                Request::ReadNext(..) => "read_next",
                Request::Duplicates(_) => "duplicates",
            }));
        }
    }
    operations.sort_unstable();
    operations.dedup();
    Requirements {
        profile: image.profile(),
        operations,
        image: image.id(),
        bounds: bounds(image),
    }
}

/// Check the shape of an explicit file list without touching the filesystem.
/// The workspace still enforces its name policy and file kinds when opened.
pub fn validate_files(files: &[String]) -> Result<(), Error> {
    if !(1..=32).contains(&files.len())
        || files.iter().enumerate().any(|(i, file)| {
            file.len() >= 4096
                || file.starts_with('-')
                || file.contains('\\')
                || file.chars().any(char::is_control)
                || file.split('/').any(|p| matches!(p, "" | "." | ".."))
                || files[..i].contains(file)
        })
    {
        return Err(Error::InvalidFiles);
    }
    Ok(())
}

fn open_files(root: &Path, files: Vec<String>) -> Result<(Inspector, String), Error> {
    validate_files(&files)?;
    let mut digest = blake3::Hasher::new_derive_key("kaji-rust/1 local program v1");
    let inspector =
        Inspector::open_bound(root, files, None, false, &mut digest).map_err(Error::Workspace)?;
    Ok((inspector, digest.finalize().to_hex().to_string()))
}

/// Read all granted files and return sorted (path, revision) pairs.
/// A missing file or incomplete scan cannot establish a complete snapshot.
pub fn revisions(root: &Path, files: Vec<String>) -> Result<Vec<(String, String)>, Error> {
    let count = files.len();
    let (mut inspector, _) = open_files(root, files)?;
    let page = inspector
        .execute("find", r#"{"glob":"**"}"#)
        .map_err(Error::Workspace)?;
    if !page.complete
        || !page.partial.is_empty()
        || page.next.is_some()
        || page.items.len() != count
    {
        return Err(Error::Runtime("incomplete_file_set"));
    }
    let mut entries: Vec<_> = page
        .items
        .into_iter()
        .map(|s| (s.path, s.revision))
        .collect();
    entries.sort_unstable();
    Ok(entries)
}

/// Check a pinned file set before and after execution and check the
/// revisions of the guest's successful reads against those same inputs.
pub fn run_pinned(
    root: &Path,
    expected: &[(String, String)],
    source: &str,
) -> Result<Report, Error> {
    plain(source)?.run_pinned(root, expected)
}

impl Invocation {
    /// Recheck the pinned revisions at entry, on every receipt and at exit.
    pub fn run_pinned(&self, root: &Path, expected: &[(String, String)]) -> Result<Report, Error> {
        self.run_pinned_with(root, expected, None)
    }

    fn run_pinned_with(
        &self,
        root: &Path,
        expected: &[(String, String)],
        query: execute::Query<'_>,
    ) -> Result<Report, Error> {
        let files: Vec<_> = expected.iter().map(|(p, _)| p.clone()).collect();
        if revisions(root, files.clone())? != expected {
            return Err(Error::Workspace(Fault::Stale));
        }
        let report = run_image(root, files.clone(), self, query)?;
        report.check_files(root, files, expected)?;
        Ok(report)
    }
}

impl Report {
    fn check_files(
        &self,
        root: &Path,
        files: Vec<String>,
        expected: &[(String, String)],
    ) -> Result<(), Error> {
        if revisions(root, files)? != expected
            || self.evidence.iter().flat_map(|p| &p.items).any(|s| {
                !expected
                    .iter()
                    .any(|(path, rev)| path == &s.path && rev == &s.revision)
            })
        {
            return Err(Error::Workspace(Fault::Stale));
        }
        Ok(())
    }
}

/// Compile before opening the root. Run synchronously with file-only access
/// and fresh handles, budgets and evidence. Use a blocking worker in async hosts.
pub fn run(root: &Path, files: Vec<String>, source: &str) -> Result<Report, Error> {
    plain(source)?.run(root, files, None)
}

/// Recompile the supplied source and require the reviewed image ID before
/// opening any workspace. Files are always bound afresh for this run.
pub fn run_checked(
    root: &Path,
    files: Vec<String>,
    source: &str,
    expected: &str,
) -> Result<Report, Error> {
    plain(source)?.run(root, files, Some(expected))
}

fn run_image(
    root: &Path,
    files: Vec<String>,
    invocation: &Invocation,
    mut query: execute::Query<'_>,
) -> Result<Report, Error> {
    let (mut inspector, scope) = open_files(root, files)?;
    let Invocation { image, raw } = invocation;
    let mut prior = None;
    // Each request group suspends once for admission and once for settlement.
    // Both lanes settle in one advance. Only the final frame is needed locally.
    for _ in 0..=2 * image.cost.children {
        let mut changes = execute::advance_with_query(
            &mut inspector,
            raw,
            &scope,
            prior.as_ref(),
            Some(image),
            &mut query,
        )
        .map_err(Error::Runtime)?;
        let (change, _) = changes.pop().ok_or(Error::Runtime("missing_guest_step"))?;
        match change {
            execute::Advance::Suspend(progress) => prior = Some(progress),
            execute::Advance::Finish(output, evidence, _) => {
                let result = serde_json::from_str(&output)
                    .map_err(|_| Error::Runtime("invalid_guest_output"))?;
                return Ok(Report {
                    result,
                    evidence,
                    calls: inspector.calls(),
                    bytes_read: inspector.bytes_read(),
                });
            }
        }
    }
    Err(Error::Runtime("guest_step_limit"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(feature = "deepseek", target_os = "linux"))]
    #[test]
    fn import_preflight_checks_the_emitted_program_and_rechecks_real_values() {
        for source in [
            r#"{ Ok(kaji.payload("check")) }"#,
            r#"{ fn input() -> String { kaji.payload("check") } Ok(input()) }"#,
            r#"{ Ok(kaji.grep(kaji.payload("check")).await?) }"#,
            r#"{ Ok(kaji.file(kaji.payload("check")).await?) }"#,
            r#"{ Ok(kaji.ls(kaji.payload("check")).await?) }"#,
        ] {
            assert!(check_import(source, "check").is_ok(), "{source}");
        }
        for source in [
            r#"{ Ok(true) }"#,
            r#"{ Ok(kaji.payload("other")) }"#,
            r#"{ fn input() -> String { kaji.payload("check") } Ok(true) }"#,
            r#"{ let query = kaji.payload("check"); Ok(kaji.delete(query).await?) }"#,
            r#"{ let query = kaji.payload("check"); let f = kaji.file("../private").await?; Ok(query) }"#,
        ] {
            assert!(check_import(source, "check").is_err(), "{source}");
        }
        let source = r#"{ Ok(kaji.file(kaji.payload("check")).await?) }"#;
        assert!(Invocation::bind(source, [("check".into(), "../private".into())].into()).is_err());
    }

    #[test]
    fn invalid_source_fails_before_opening_any_root_or_binding_grants() {
        let source = r#"{ let a = kaji.grep("x").await?; Ok((a, a)) }"#;
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing");
        for files in [vec![], vec!["file".into()]] {
            let Error::Compile(d) = run(&missing, files, source).unwrap_err() else {
                panic!("expected an ownership diagnostic")
            };
            assert_eq!(d.code, "T004");
            assert_eq!(&source[d.start..d.end], "a");
        }
        assert!(!missing.exists());
    }

    #[test]
    fn explicit_file_lists_are_bounded_and_unambiguous() {
        let mut files: Vec<String> = (0..32).map(|i| format!("src/{i}.rs")).collect();
        validate_files(&files).unwrap();
        files.push("src/extra.rs".into());
        assert!(validate_files(&files).is_err());
        assert!(validate_files(&[]).is_err());
        assert!(validate_files(&["foo".into(), "foo".into()]).is_err());
        for path in [
            "",
            "../dir",
            "a/./b",
            "a//b",
            "/file",
            "a/",
            "bad\nname",
            "--flag",
            "a\\b",
        ] {
            assert!(validate_files(&[path.into()]).is_err(), "{path:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_revisions_require_complete_coverage_and_track_only_granted_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(root.join("a"), "first").unwrap();
        let snapshot = || revisions(root, vec!["src/b".into(), "a".into()]);
        assert!(snapshot().is_err());
        std::fs::write(root.join("src/b"), "second").unwrap();
        let initial = snapshot().unwrap();
        assert_eq!(initial[0].0, "a");
        assert_eq!(initial[1].0, "src/b");
        std::fs::write(root.join("src/other"), "other").unwrap();
        assert_eq!(initial, snapshot().unwrap());
        std::fs::write(root.join("src/b"), "changed").unwrap();
        assert_ne!(initial[1], snapshot().unwrap()[1]);
        std::fs::write(root.join("src/b"), b"binary\0").unwrap();
        assert!(snapshot().is_err());
        assert!(revisions(root, vec!["src".into()]).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn joined_reads_keep_request_order_and_include_real_usage() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a"), "first").unwrap();
        std::fs::write(root.path().join("b"), "second").unwrap();
        let source = r#"{
            let a = kaji.grep("first").await?;
            let b = kaji.grep("second").await?;
            let mut pages = kaji.collector(2)?;
            for lane in kaji.join2(kaji.read(b,1), kaji.read(a,1)).await? {
                match lane { Ok(p) => pages.push(p)?, Err(e) => return Err(e) }
            }
            Ok(pages)
        }"#;
        let bounds = check(source).unwrap();
        assert_eq!((bounds.calls, bounds.parallel, bounds.pushes), (4, 2, 2));
        let report = run(root.path(), vec!["a".into(), "b".into()], source).unwrap();
        assert_eq!(report.calls, 4);
        assert_eq!(report.evidence.len(), 4);
        assert!(report.bytes_read >= 3 * "firstsecond".len());
        assert_eq!(report.evidence[2].text.as_deref(), Some("second"));
        assert_eq!(report.evidence[3].text.as_deref(), Some("first"));
        assert_eq!(
            report.result.unwrap(),
            serde_json::json!(report.evidence[2..])
        );
    }
}

#[cfg(target_os = "linux")]
mod catalog;
#[cfg(target_os = "linux")]
pub use catalog::{Catalog, Entry};
