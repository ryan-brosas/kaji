use super::{MAX_INPUT, dialect, envelope, snapshots};
use crate::confined::{identity, proc_fds, reopen, resolve};
use rustix::fs::{CWD, Mode, OFlags, openat};
use serde_json::{Value, json};
use std::{
    fs::{File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
};

struct Source<'a> {
    path: &'a str,
    file: File,
    meta: Metadata,
}

impl<'a> Source<'a> {
    fn pin(root: &File, fds: &File, path: &'a str, remaining: &mut usize) -> Option<Self> {
        let pin = resolve(root, path, OFlags::PATH).ok()?;
        let meta = pin.metadata().ok()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return None;
        }
        *remaining = remaining.checked_sub(usize::try_from(meta.len()).ok()?)?;
        let file = reopen(fds, &pin).ok()?;
        if identity(&file.metadata().ok()?) != identity(&meta) {
            return None;
        }
        Some(Self { path, file, meta })
    }

    fn read(&self) -> Option<String> {
        let mut text = String::new();
        let len = self.meta.len();
        let count = (&self.file).take(len + 1).read_to_string(&mut text).ok()?;
        (count as u64 == len && !text.contains('\0')).then_some(text)
    }

    fn recheck(&self, root: &File) -> Option<()> {
        let current = resolve(root, self.path, OFlags::PATH).ok()?;
        for file in [&self.file, &current] {
            let meta = file.metadata().ok()?;
            if meta.nlink() != 1 || identity(&meta) != identity(&self.meta) {
                return None;
            }
        }
        Some(())
    }
}

/// Inventory and resolve explicitly named staged snapshots beneath the current
/// directory. Only accept requests from an operator who may read both files.
pub fn scan(bytes: &[u8]) -> Option<Value> {
    let request = envelope(bytes)?;
    let client = dialect(&request)?;
    let mut paths = Vec::new();
    for (key, value) in request.as_object()? {
        let scope = match key.as_str() {
            "dialect" => continue,
            "user_path" => "user",
            "project_path" => "project",
            _ => return None,
        };
        let path = value.as_str()?;
        if path.chars().any(char::is_control)
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return None;
        }
        paths.push((scope, path));
    }
    if paths.is_empty() {
        return None;
    }

    let root = File::from(
        openat(
            CWD,
            ".",
            OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .ok()?,
    );
    let fds = proc_fds(&root)?;
    let mut remaining = MAX_INPUT;
    let mut sources = Vec::new();
    for (scope, path) in paths {
        let source = Source::pin(&root, &fds, path, &mut remaining)?;
        sources.push((scope, source));
    }
    if let [(_, a), (_, b)] = &sources[..]
        && (a.meta.dev(), a.meta.ino()) == (b.meta.dev(), b.meta.ino())
    {
        return None;
    }
    let mut input = json!({"dialect":client});
    for (scope, source) in &sources {
        input[*scope] = Value::String(source.read()?);
    }
    let parsed = snapshots(&input)?;
    for (_, source) in sources {
        source.recheck(&root)?;
    }
    let (source, declaration) = parsed.source();
    let mut report = parsed.inventory();
    report["source"] = json!(source);
    report["declaration"] = json!(declaration);
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn changing_or_replacing_a_scanned_file_invalidates_the_report() {
        let dir = tempfile::tempdir().unwrap();
        let root = File::open(dir.path()).unwrap();
        let fds = proc_fds(&root).unwrap();
        let path = dir.path().join("config");
        let mut remaining = MAX_INPUT;
        fs::write(&path, "{}").unwrap();
        let source = Source::pin(&root, &fds, "config", &mut remaining).unwrap();
        assert_eq!(source.read().as_deref(), Some("{}"));
        source.recheck(&root).unwrap();
        fs::write(&path, "{}\n").unwrap();
        assert!(source.recheck(&root).is_none());

        let source = Source::pin(&root, &fds, "config", &mut remaining).unwrap();
        let replacement = dir.path().join("other");
        fs::write(&replacement, "{}\n").unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert!(source.recheck(&root).is_none());
    }
}
