//! Operator-approved local fixes. Only enabled through the fix feature.
pub mod adapter;
#[cfg(feature = "deepseek")]
pub mod author;
mod git;
pub mod lease;
mod runner;
pub mod team;
#[cfg(all(feature = "deepseek", feature = "guest"))]
pub mod work;
mod workflow;

pub use git::Snapshot;
pub use runner::Report;
pub use workflow::{
    Checkout, Decision, Integration, MAX_PATCH, Parent, Proposal, Regression, Review, Step,
    checkout, decide, fork, integrate, propose, regression, replace, verify_checkout,
};
