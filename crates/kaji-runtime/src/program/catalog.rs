//! Operator publications are complete snapshots. A workspace cannot publish
//! programs, grant files or supply instructions through this interface.
use serde::Deserialize;
use std::{
    io::{self, Error},
    os::unix::fs::MetadataExt,
    path::Path,
};

/// One checked program and its matching operator-authored prompt.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub source: String,
}

/// A bounded operator catalog. The caller supplies the grants separately.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub generation: u64,
    pub tools: Vec<Entry>,
}

impl Catalog {
    /// Load a private publication outside the working directory. Return its
    /// identity for stale-binding checks, including same-byte replacements.
    pub fn load(path: &Path) -> io::Result<(Self, String)> {
        let denied = || Error::other("invalid program catalog");
        let parent = path.parent().ok_or_else(denied)?;
        let private = |m: &std::fs::Metadata| {
            m.uid() == rustix::process::geteuid().as_raw() && m.mode() & 0o077 == 0
        };
        if !path.is_absolute()
            || path.canonicalize()? != path
            || path.starts_with(std::env::current_dir()?)
            || !private(&parent.metadata()?)
            || !private(&path.symlink_metadata()?)
        {
            return Err(denied());
        }
        let (text, id) = super::source(path)?;
        let catalog: Self = serde_json::from_str(&text)?;
        if catalog.generation == 0 || catalog.tools.len() > 8 {
            return Err(denied());
        }
        for (i, entry) in catalog.tools.iter().enumerate() {
            if !(1..=32).contains(&entry.name.len())
                || !entry
                    .name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                || catalog.tools[..i].iter().any(|t| t.name == entry.name)
                || entry.description.trim().is_empty()
                || entry.description.len() > 256
                || entry.description.chars().any(char::is_control)
                || entry.prompt.trim().is_empty()
                || entry.prompt.len() > 1024
                || entry.prompt.chars().any(|c| c.is_control() && c != '\n')
            {
                return Err(denied());
            }
            super::check(&entry.source).map_err(|_| denied())?;
        }
        Ok((catalog, id))
    }
}
