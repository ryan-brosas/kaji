//! Identity and immutable launch bytes for operator-managed stdio servers.
mod run;
#[cfg(test)]
mod tests;

pub use crate::guest::ir::IMPORT_LIST_LIMIT;
pub use run::RunFile;
use rustix::{
    fs::{CWD, Mode, OFlags, ResolveFlags, openat, openat2},
    process::geteuid,
};
use serde_json::Value;
use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Path};

/// Labels are shared by registrations, wire names and guest aliases.
pub fn valid_label(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

/// The guest-visible part of one authorized descriptor. No server-supplied
/// prose, executable paths or credentials enter the discovery program.
#[derive(serde::Serialize)]
pub struct ToolSummary {
    pub alias: String,
    pub digest: String,
    pub input: Option<String>,
    pub output: Option<String>,
}

/// A snapshot for discovery only. It has no dispatch callback.
#[derive(Clone)]
pub struct Catalog {
    pub(crate) tools: std::sync::Arc<[ToolSummary]>,
    digest: String,
}

impl crate::session::OpenOptions {
    /// Let the guest model discover the approved aliases, field names and
    /// descriptor digests. This can send that information to the provider.
    /// The catalog is immutable and gives no permission to invoke a server.
    /// Supply it again on resume and when projecting the saved context.
    pub fn with_catalog(
        self,
        catalog: &Catalog,
        expected: &str,
    ) -> Result<crate::session::SessionOptions, crate::session::Error> {
        crate::session::SessionOptions::from(self).with_catalog(catalog, expected)
    }
}

impl crate::session::SessionOptions {
    /// Add [catalog disclosure](crate::session::OpenOptions::with_catalog)
    /// to an existing Inspector grant. A second pin is rejected.
    pub fn with_catalog(
        mut self,
        catalog: &Catalog,
        expected: &str,
    ) -> Result<Self, crate::session::Error> {
        if catalog.digest() != expected || self.grants.catalog.is_some() {
            return Err(crate::session::Error::Denied);
        }
        self.grants.catalog = Some(catalog.clone());
        Ok(self)
    }
}

impl Catalog {
    /// Use the filtered results of a single approved server handshake.
    /// A different page order alone does not change the snapshot.
    pub fn new(
        registration: &str,
        server: &str,
        handshake: &Value,
        mut tools: Vec<ToolSummary>,
    ) -> Option<Self> {
        let fingerprint = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        };
        if !valid_label(server) || !fingerprint(registration) || tools.len() > 16 {
            return None;
        }
        tools.sort_unstable_by(|a, b| a.alias.cmp(&b.alias));
        for (i, tool) in tools.iter().enumerate() {
            if !tool
                .alias
                .split_once('.')
                .is_some_and(|(id, name)| id == server && valid_label(name))
                || i > 0 && tools[i - 1].alias == tool.alias
                || !fingerprint(&tool.digest)
                || tool
                    .input
                    .iter()
                    .chain(&tool.output)
                    .any(|s| !valid_label(s))
            {
                return None;
            }
        }
        let mut hash = blake3::Hasher::new_derive_key("kaji MCP discovery catalog v1");
        serde_json::to_writer(&mut hash, &(registration, server, handshake, &tools)).ok()?;
        Some(Self {
            tools: tools.into(),
            digest: hash.finalize().to_hex().to_string(),
        })
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Bind literal catalog queries to the reviewed snapshot. The image ID
    /// identifies compiled instructions. Keep the full catalog digest with it.
    pub fn compile(&self, source: &str, expected: &str) -> Result<super::Invocation, super::Error> {
        if self.digest != expected {
            return Err(super::Error::Runtime("stale_catalog"));
        }
        let image =
            super::check::compile_catalog(source, &self.tools).map_err(super::compile_error)?;
        super::Invocation::from_image(image)
    }
}

/// A saved program that can request one preselected query. The operator's
/// argument and the host callback are never visible in guest code.
pub struct QueryProgram(super::Invocation);

/// Exact result channel the host must match against the pinned descriptor
/// before calling a tool. The two named variants require a closed object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Projection {
    Text,
    Field(String),
    List(String),
}

impl QueryProgram {
    /// Check every path and require exactly one static import of this alias.
    pub fn compile(source: &str, alias: &str) -> Result<Self, super::Error> {
        let (program, field) = Self::compile_lookup(source, alias)?;
        if field.is_some() {
            return Err(super::Error::Runtime("expected_text_lookup"));
        }
        Ok(program)
    }

    /// The optional field names the one required string in the approved
    /// output schema. Validate it before dispatch and supply just its value
    /// to the program after validating the response and its text mirror.
    pub fn compile_lookup(
        source: &str,
        alias: &str,
    ) -> Result<(Self, Option<String>), super::Error> {
        let (program, projection) = Self::compile_projection(source, alias)?;
        match projection {
            Projection::Text => Ok((program, None)),
            Projection::Field(key) => Ok((program, Some(key))),
            Projection::List(_) => Err(super::Error::Runtime("expected_text_lookup")),
        }
    }

    /// For a list, supply a compact JSON array of at most eight validated
    /// search strings. An empty list is a complete answer, distinct from a skip.
    pub fn compile_projection(
        source: &str,
        alias: &str,
    ) -> Result<(Self, Projection), super::Error> {
        if !alias
            .split_once('.')
            .is_some_and(|(id, name)| valid_label(id) && valid_label(name))
        {
            return Err(super::Error::Runtime("invalid_alias"));
        }
        let (image, field) = super::check::compile_bound(source, Default::default(), Some(alias))
            .map_err(super::compile_error)?;
        if field.as_deref().is_some_and(|name| !valid_label(name)) {
            return Err(super::Error::Runtime("invalid_field"));
        }
        let projection = match field {
            None => Projection::Text,
            Some(key) if image.profile() == super::ImageProfile::ImportListV1 => {
                Projection::List(key)
            }
            Some(key) => Projection::Field(key),
        };
        Ok((Self(super::Invocation::from_image(image)?), projection))
    }

    pub fn requirements(&self) -> super::Requirements {
        self.0.requirements()
    }

    /// Consume this instance even if the branch skips its lookup or fails.
    pub fn run_pinned(
        self,
        root: &Path,
        expected: &[(String, String)],
        lookup: impl FnOnce() -> Result<String, &'static str>,
    ) -> Result<super::Report, super::Error> {
        self.0
            .run_pinned_with(root, expected, Some(Box::new(lookup)))
    }
}

/// Bind a program receipt to its untrusted lookup response. Unlike a payload,
/// the value arrives at runtime and is therefore absent from the image ID.
pub fn query_receipt(binding: &str, query: &str) -> String {
    let mut digest = blake3::Hasher::new_derive_key("kaji MCP guest query v1");
    digest.update(&(binding.len() as u64).to_le_bytes());
    digest.update(binding.as_bytes());
    digest.update(query.as_bytes());
    digest.finalize().to_hex().to_string()
}

/// Bind the selected wire descriptor to the registration and handshake.
pub fn descriptor(registration: &str, handshake: &Value, tool: &Value) -> Option<String> {
    let mut digest = blake3::Hasher::new_derive_key("kaji MCP descriptor v1");
    serde_json::to_writer(&mut digest, &(registration, handshake, tool)).ok()?;
    Some(digest.finalize().to_hex().to_string())
}

/// Identify the exact approved lookup and local inputs. The image covers
/// the source, binding key and unmodified result text. File revisions must
/// be the sorted inputs to the pinned run. No live handles enter the digest.
pub fn binding_receipt(
    registration: &str,
    alias: &str,
    descriptor: &str,
    argument: Option<&str>,
    source: &str,
    image: &str,
    revisions: &[(String, String)],
) -> Option<String> {
    let mut digest = blake3::Hasher::new_derive_key("kaji MCP program binding v1");
    serde_json::to_writer(
        &mut digest,
        &(
            registration,
            alias,
            descriptor,
            argument,
            source,
            image,
            revisions,
        ),
    )
    .ok()?;
    Some(digest.finalize().to_hex().to_string())
}

fn private_parent(path: &Path, root: &Path) -> Option<File> {
    let dir = path.parent()?;
    if !path.is_absolute()
        || dir.canonicalize().ok()? != dir
        || (root.parent().is_some() && path.starts_with(root))
    {
        return None;
    }
    for parent in dir.ancestors() {
        if parent.ends_with(".git") || parent.join(".git").try_exists().ok()? {
            return None;
        }
    }
    let dir = File::from(
        openat2(
            CWD,
            dir,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
            ResolveFlags::NO_SYMLINKS,
        )
        .ok()?,
    );
    let folder = dir.metadata().ok()?;
    (folder.uid() == geteuid().as_raw() && folder.mode() & 0o077 == 0).then_some(dir)
}

/// Read a private, saved `import list` response without contacting a server.
/// Its contents are untrusted. Reconstruct the catalog and verify the
/// operator's digest before sharing any fields with a guest.
pub fn read_listing(path: &Path) -> Option<Value> {
    let dir = private_parent(path, &std::env::current_dir().ok()?)?;
    let file = File::from(
        openat(
            &dir,
            path.file_name()?,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .ok()?,
    );
    // Four 32 KiB list frames plus room for generated aliases and examples.
    const LIMIT: u64 = 256 * 1024;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != geteuid().as_raw()
        || meta.mode() & 0o077 != 0
        || meta.len() > LIMIT
    {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != meta.len() {
        return None;
    }
    super::decode_object(&bytes)
}

/// Load an operator-owned profile and its fixed sibling executable. Supplying
/// a profile cannot select a program elsewhere or load checkout configuration.
pub fn snapshot(path: &Path) -> Option<(Value, Vec<u8>, String)> {
    let dir = private_parent(path, &std::env::current_dir().ok()?)?;
    let uid = geteuid().as_raw();
    let config = path.symlink_metadata().ok()?;
    if config.uid() != uid || config.mode() & 0o077 != 0 || !config.is_file() {
        return None;
    }
    let (raw, profile) = super::source(path).ok()?;
    let value = super::decode_object(raw.as_bytes())?;
    let server = File::from(
        openat(
            &dir,
            "server",
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .ok()?,
    );
    let m = server.metadata().ok()?;
    const MAX: u64 = 32 * 1024 * 1024;
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != uid
        || m.mode() & 0o7777 != 0o700
        || m.len() > MAX
    {
        return None;
    }
    let mut bytes = Vec::new();
    server.take(MAX + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != m.len()
        || !(bytes.starts_with(b"\x7fELF") || bytes.starts_with(b"#!/usr/bin/python3 -IBS\n"))
    {
        return None;
    }
    let mut digest = blake3::Hasher::new_derive_key("kaji local MCP stdio read only v1");
    serde_json::to_writer(
        &mut digest,
        &(
            crate::VERSION,
            path,
            profile,
            m.dev(),
            m.ino(),
            m.ctime(),
            m.ctime_nsec(),
        ),
    )
    .ok()?;
    digest.update(&bytes);

    Some((value, bytes, digest.finalize().to_hex().to_string()))
}
