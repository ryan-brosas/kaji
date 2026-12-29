//! Read-only files in operator-selected scopes. Discovery grants no authority.
use std::path::Path;
use tokio_util::sync::CancellationToken;

pub(super) const MAX_FILE: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Denied,
    Stale,
    Unsupported,
    Cancelled,
    Limit,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) text: String,
    pub(crate) revision: String,
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::Local;

#[cfg(not(target_os = "linux"))]
pub(crate) struct Local;

#[cfg(not(target_os = "linux"))]
impl Local {
    pub(crate) fn open(_: &Path, _: Vec<String>) -> Result<Self, Fault> {
        Err(Fault::Unsupported)
    }
    pub(crate) fn bind(
        &self,
        _: &Path,
        _: Option<&Path>,
        _: bool,
        _: &mut blake3::Hasher,
    ) -> Result<(), Fault> {
        Err(Fault::Unsupported)
    }
    pub(crate) fn files(&self, _: &CancellationToken) -> Result<(Vec<String>, bool), Fault> {
        Err(Fault::Unsupported)
    }
    pub(crate) fn source(
        &self,
        _: &str,
        _: &mut usize,
        _: &CancellationToken,
    ) -> Result<Source, Fault> {
        Err(Fault::Unsupported)
    }
}
