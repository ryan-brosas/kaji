//! An owned client is bound to one authorized session and its active turn.
//!
//! A revision cannot identify a position within a multi-event commit.
//! ```compile_fail,E0308
//! use kaji_runtime::session::{Revision, SessionHandle};
//! fn reconnect(client: impl SessionHandle, head: Revision) {
//!     client.subscribe(Some(head));
//! }
//! ```
mod cache;
mod command;
mod event;
pub use cache::*;
pub use command::*;
pub use event::*;
use std::future::Future;

/// An unconfirmed submission requires receipt lookup before retrying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    Busy,
    Conflict,
    Denied,
    ExpiredCursor,
    Closed,
    Unconfirmed,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => "session busy",
            Self::Conflict => "command or revision conflict",
            Self::Denied => "access denied",
            Self::ExpiredCursor => "snapshot required",
            Self::Closed => "session closed",
            Self::Unconfirmed => "admission unconfirmed",
        })
    }
}
impl std::error::Error for Error {}

pub trait Feed<T>: Send + 'static {
    fn next(&mut self) -> impl Future<Output = Result<Option<T>, Error>> + Send;
}
pub trait SessionHandle: Clone + Send + Sync + 'static {
    type Events: Feed<Committed>;
    type Previews: Feed<Preview>;
    fn submit(
        &self,
        id: CommandId,
        cmd: Command,
    ) -> impl Future<Output = Result<Receipt, Error>> + Send;
    fn receipt(&self, id: CommandId)
    -> impl Future<Output = Result<Option<Receipt>, Error>> + Send;
    fn snapshot(&self) -> impl Future<Output = Result<Snapshot, Error>> + Send;
    fn subscribe(&self, after: Option<Cursor>) -> Self::Events;
    fn previews(&self) -> Self::Previews;
}
pub use crate::context::recall::{Recall, RecallHit, RecallPage, RecallQuery};
pub use crate::driver::Session;
pub use crate::inspector::{
    Duplicates as InspectorReport, InspectorContribution, InspectorEvent, InspectorGrant,
    InspectorPackage, SessionOptions,
};
#[cfg(feature = "deepseek")]
pub use crate::model::deepseek::DeepSeekOptions;
pub use crate::model::messages::MessagesStream;
pub use crate::model::recorded::Response;
pub use crate::model::responses::ResponsesStream;

/// An offline rendering of the authorized input, without model or routing settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestFormat {
    Responses,
    Messages,
}

impl RequestFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::Messages => "messages",
        }
    }
}

/// Select a fresh directory or require an exact, existing incarnation.
#[derive(Clone, Copy)]
pub enum Target {
    New,
    Existing(SessionId),
}

pub enum ModelProfile {
    Recorded(Vec<Response>),
    /// Permit the recorded final answer only if the last exchange returned
    /// these exact excerpts (path, first line, contents), in order.
    Fixture {
        responses: Vec<Response>,
        excerpts: Vec<(String, usize, String)>,
    },
    #[cfg(feature = "deepseek")]
    DeepSeek(DeepSeekOptions),
    /// DeepSeek V4.1 Flash 1214 on Zro-hosted infrastructure only.
    #[cfg(feature = "deepseek")]
    Zro(DeepSeekOptions),
}

/// Host-owned grants and configuration. Never load these from the checkout.
pub struct OpenOptions {
    pub root: std::path::PathBuf,
    pub allowed: Vec<String>,
    /// If false, reject any grant that resolves to a directory.
    pub allow_directories: bool,
    pub state_dir: std::path::PathBuf,
    pub target: Target,
    pub profile: ModelProfile,
    /// Leave the next operation unscheduled until Stop. For supervised
    /// interruption drills on a fresh scripted or Zro session only.
    pub pause_after_tool: bool,
}

/// A private link to the oldest complete exchanges of one turn. This
/// identifies evidence, never authorizes access to it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextFold {
    pub session: SessionId,
    pub turn: TurnId,
    pub exchanges: usize,
    pub calls: usize,
    pub evidence: Vec<EvidenceId>,
    pub digest: String,
}

/// The bounded JSON projection before provider-specific framing. It
/// contains untrusted tool output. Keep the projection private.
#[derive(PartialEq, Eq)]
pub struct ContextProjection {
    pub input: Vec<u8>,
    pub fold: Option<ContextFold>,
}
