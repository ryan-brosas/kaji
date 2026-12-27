//! Identity and immutable launch bytes for operator-managed stdio servers.
use rustix::{
    fs::{MemfdFlags, Mode, OFlags, SealFlags, fcntl_add_seals, memfd_create, open},
    process::geteuid,
};
use serde_json::Value;
use std::{
    fs::File,
    io::{Read, Seek, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

/// Bind the selected wire descriptor to the registration and handshake.
pub fn descriptor(registration: &str, handshake: &Value, tool: &Value) -> Option<String> {
    let mut digest = blake3::Hasher::new_derive_key("kaji MCP descriptor v1");
    serde_json::to_writer(&mut digest, &(registration, handshake, tool)).ok()?;
    Some(digest.finalize().to_hex().to_string())
}

/// Load an operator-owned profile and its fixed sibling executable. Supplying
/// a profile cannot select a program elsewhere or load checkout configuration.
pub fn snapshot(path: &Path) -> Option<(Value, File, String)> {
    let dir = path.parent()?;
    let cwd = std::env::current_dir().ok()?;
    if !path.is_absolute()
        || path.canonicalize().ok()? != path
        || (cwd.parent().is_some() && path.starts_with(&cwd))
    {
        return None;
    }
    for parent in dir.ancestors() {
        if parent.ends_with(".git") || parent.join(".git").try_exists().ok()? {
            return None;
        }
    }
    let uid = geteuid().as_raw();
    let folder = dir.metadata().ok()?;
    let config = path.symlink_metadata().ok()?;
    if folder.uid() != uid
        || folder.mode() & 0o077 != 0
        || config.uid() != uid
        || config.mode() & 0o077 != 0
    {
        return None;
    }
    let (raw, profile) = super::source(path).ok()?;
    let value = super::decode_object(raw.as_bytes())?;
    let server = File::from(
        open(
            dir.join("server"),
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

    // Never resolve the executable name again in the child. Bubblewrap
    // copies exactly these bytes into the read-only namespace.
    let mut file = File::from(
        memfd_create(
            "kaji-import",
            MemfdFlags::ALLOW_SEALING | MemfdFlags::CLOEXEC,
        )
        .ok()?,
    );
    file.write_all(&bytes).ok()?;
    file.rewind().ok()?;
    fcntl_add_seals(
        &file,
        SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK | SealFlags::SEAL,
    )
    .ok()?;
    Some((value, file, digest.finalize().to_hex().to_string()))
}
