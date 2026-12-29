/// The scripted profile has no filesystem authority.
pub(crate) trait Workspace: Send + Sync {
    fn target(&self) -> &str;
    fn inspector(&self) -> Option<&std::sync::Mutex<Inspector>> {
        None
    }
}

pub(crate) struct Memory;
impl Workspace for Memory {
    fn target(&self) -> &str {
        "memory"
    }
}
mod workspace;

mod dispatch;
pub use dispatch::Inspector;
use serde::{Deserialize, Serialize};
pub use workspace::Fault;

pub const VERSION: u8 = 1;
pub(crate) const READ_BUDGET: usize = 16 * 1024 * 1024;
pub(crate) const MAX_READ_LINES: usize = 64;
pub const CATALOG: [&str; 3] = ["find", "grep", "read"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    glob: String,
    after: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grep {
    query: String,
    file: Option<String>,
    after: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    handle: String,
    line: Option<usize>,
    count: usize,
}

enum Action {
    Find(Find),
    Grep(Grep),
    Read(Read),
}
impl Action {
    fn parse(name: &str, raw: &str) -> Result<Self, Fault> {
        if raw.len() > 1024 {
            return Err(Fault::Limit);
        }
        let action = match name {
            "find" => serde_json::from_str(raw).map(Self::Find),
            "grep" => serde_json::from_str(raw).map(Self::Grep),
            "read" => serde_json::from_str(raw).map(Self::Read),
            _ => return Err(Fault::Denied),
        }
        .map_err(|_| Fault::Denied)?;
        match &action {
            Self::Find(a)
                if a.glob.is_empty()
                    || a.glob.len() > 128
                    || a.glob.starts_with('/')
                    || a.glob.contains("..") =>
            {
                Err(Fault::Denied)
            }
            Self::Grep(a)
                if a.query.is_empty() || a.query.len() > 128 || a.query.contains(['\r', '\n']) =>
            {
                Err(Fault::Denied)
            }
            Self::Read(a) if !(1..=MAX_READ_LINES).contains(&a.count) || a.line == Some(0) => {
                Err(Fault::Denied)
            }
            _ => Ok(action),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub handle: String,
    pub path: String,
    pub revision: String,
    pub line: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub partial: Vec<Partial>,
    pub items: Vec<Span>,
    pub text: Option<String>,
    pub complete: bool,
    pub next: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Partial {
    Discovery,
    SourceLimit,
    UnsupportedSource,
    PageLimit,
}

#[cfg(test)]
mod workspace_tests;

pub(crate) fn valid(name: &str, raw: &str) -> bool {
    #[cfg(feature = "guest")]
    if name == "fabric_exec" {
        return crate::guest::execute::valid(raw);
    }
    if name == "duplicates" {
        return crate::inspector::argument(raw).is_some();
    }
    Action::parse(name, raw).is_ok()
}

pub(crate) use dispatch::Ledger;
pub(crate) struct Repository(pub std::sync::Mutex<Inspector>);
impl Workspace for Repository {
    fn target(&self) -> &str {
        "repository"
    }
    fn inspector(&self) -> Option<&std::sync::Mutex<Inspector>> {
        Some(&self.0)
    }
}
