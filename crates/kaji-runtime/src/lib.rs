//! Shared runtime for Kaji clients.

/// Runtime crate version reported by clients for diagnostics.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod agent;
pub mod fabric;
