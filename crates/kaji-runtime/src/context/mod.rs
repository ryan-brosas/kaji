mod project;

pub(crate) use project::{Exchange, for_turn};

#[cfg(all(test, any(feature = "deepseek", target_os = "linux")))]
pub(crate) use project::project;

#[cfg(feature = "deepseek")]
pub(crate) mod outline;
