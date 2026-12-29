use super::{LAYERS, MAX_INPUT, dialect, envelope, layer_inputs, resolve_layers, snapshots};
use crate::confined::{identity, proc_fds, reopen, resolve, staged_path};
use rustix::fs::{CWD, Mode, OFlags, openat};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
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
/// directory. Only accept requests from an operator who may read all files.
pub fn scan(bytes: &[u8]) -> Option<Value> {
    let request = envelope(bytes)?;
    let client = dialect(&request)?;
    let mut paths = Vec::new();
    let layered = request.get("layer_paths").is_some();
    if layered {
        let groups = layer_inputs(&request, "layer_paths")?;
        for group in LAYERS {
            for path in groups[group].as_array()? {
                paths.push((group, path.as_str()?));
            }
        }
    } else {
        for (key, value) in request.as_object()? {
            let scope = match key.as_str() {
                "dialect" => continue,
                "user_path" => "user",
                "project_path" => "project",
                _ => return None,
            };
            paths.push((scope, value.as_str()?));
        }
    }
    if paths.is_empty() || paths.iter().any(|(_, path)| !staged_path(path)) {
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
    let mut seen = BTreeSet::new();
    for (scope, path) in paths {
        let source = Source::pin(&root, &fds, path, &mut remaining)?;
        if !seen.insert((source.meta.dev(), source.meta.ino())) {
            return None;
        }
        sources.push((scope, source));
    }
    let report = if layered {
        let mut layers = json!({});
        for group in LAYERS {
            layers[group] = json!([]);
        }
        for (group, source) in &sources {
            layers[*group]
                .as_array_mut()?
                .push(Value::String(source.read()?));
        }
        resolve_layers(&layers)?
    } else {
        let mut input = json!({"dialect":client});
        for (scope, source) in &sources {
            input[*scope] = Value::String(source.read()?);
        }
        let parsed = snapshots(&input)?;
        let (source, declaration) = parsed.source();
        let mut report = parsed.inventory();
        report["source"] = json!(source);
        report["declaration"] = json!(declaration);
        report
    };
    for (_, source) in sources {
        source.recheck(&root)?;
    }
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
