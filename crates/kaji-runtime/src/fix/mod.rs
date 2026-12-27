//! Operator-approved local fixes. Only enabled through the fix feature.
mod git;
mod runner;
mod workflow;

pub use git::Snapshot;
pub use runner::Report;
pub use workflow::{Decision, MAX_PATCH, Proposal, Review, Step, decide, propose, replace};
