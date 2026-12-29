//! Shared runtime for Kaji clients.

/// Runtime crate version reported by clients for diagnostics.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod agent;
pub mod fabric;

#[cfg(feature = "codex")]
pub mod codex;

#[cfg(all(feature = "herdr", target_os = "linux"))]
pub mod herdr;

#[cfg(all(feature = "pi", target_os = "linux"))]
pub mod pi;

#[cfg(all(target_os = "linux", any(feature = "local", feature = "profiles")))]
mod confined;

#[cfg(all(target_os = "linux", any(feature = "guest", feature = "fix")))]
mod supervisor;

#[cfg(any(
    feature = "codex",
    feature = "local",
    feature = "profiles",
    all(feature = "herdr", target_os = "linux")
))]
mod json;

#[cfg(feature = "profiles")]
pub mod profile;

#[cfg(all(feature = "profiles", target_os = "linux"))]
pub mod skills;

#[cfg(feature = "local")]
mod inspector;
#[cfg(feature = "local")]
pub mod protocol;
#[cfg(feature = "local")]
pub mod session;

#[cfg(feature = "local")]
pub mod actions;
#[cfg(feature = "local")]
mod composition;
#[cfg(feature = "local")]
mod driver;
#[cfg(feature = "local")]
mod journal;
#[cfg(feature = "local")]
mod model;
#[cfg(feature = "local")]
mod scope;

#[cfg(feature = "local")]
mod context;

#[cfg(feature = "guest")]
pub mod program;

#[cfg(all(feature = "guest", target_os = "linux"))]
pub mod review;

#[cfg(feature = "guest")]
mod guest;

#[cfg(all(feature = "fix", target_os = "linux"))]
pub mod fix;
