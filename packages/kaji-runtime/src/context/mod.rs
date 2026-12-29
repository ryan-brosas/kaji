mod project;
pub(crate) mod recall;

#[cfg(feature = "deepseek")]
pub(crate) use project::session_catalog;

pub(crate) use project::{DIRECT_REJECTION, Exchange, for_turn, initial_catalog, preview};

#[cfg(all(test, any(feature = "deepseek", target_os = "linux")))]
pub(crate) use project::project;

#[cfg(feature = "deepseek")]
pub(crate) mod outline;

#[cfg(all(test, feature = "guest", feature = "deepseek"))]
pub(crate) use project::guest_request;
