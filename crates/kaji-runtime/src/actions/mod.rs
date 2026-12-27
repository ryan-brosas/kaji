/// The scripted profile has no filesystem authority.
pub(crate) trait Workspace: Send + Sync {
    fn target(&self) -> &str;
}

pub(crate) struct Memory;
impl Workspace for Memory {
    fn target(&self) -> &str {
        "memory"
    }
}
