//! Explicit, content-only skills. A catalog captures reviewed bytes in memory.
//! No package can register an executable, grant access, or change its caller.
mod files;
mod header;
pub(crate) use files::staged;
#[cfg(test)]
mod tests;

use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub(crate) fn supported_name(markdown: &str) -> Option<String> {
    let header = header::parse(markdown)?;
    header.supported().then_some(header.name)
}

/// The host determines this from the command source. Never decode it from a request.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Invoker {
    Operator,
    Model,
    Child,
    Skill,
}

struct Package {
    directory: PathBuf,
    digest: String,
    header: header::Header,
    resources: BTreeMap<String, String>,
}

impl Package {
    fn available(&self, invoker: Invoker) -> bool {
        self.header.supported() && (!self.header.user_only || invoker == Invoker::Operator)
    }
}

/// A snapshot of only the roots enabled by the operator.
pub struct Catalog(BTreeMap<String, Package>);

/// A caller cannot change the invocation source while selecting content.
pub struct View<'a> {
    catalog: &'a Catalog,
    invoker: Invoker,
}

/// The only fields exposed during discovery outside the operator inventory.
#[derive(Serialize)]
pub struct Listing<'a> {
    pub id: &'a str,
    pub digest: &'a str,
    pub description: &'a str,
}

/// A denied selection reveals no details about the package.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Unavailable,
    OverBudget { required_bytes: usize },
}

impl Catalog {
    /// Each pair gives a unique label and an absolute directory of skill directories.
    pub fn discover(roots: &[(&str, &Path)]) -> Option<Self> {
        files::discover(roots).map(Self)
    }

    /// Private operator inventory, including unsupported packages and their metadata.
    pub fn inventory(&self) -> Value {
        let skills: Vec<_> = self
            .0
            .iter()
            .map(|(id, package)| {
                let h = &package.header;
                let resources: Vec<_> = package
                    .resources
                    .iter()
                    .map(|(name, text)| json!({"name": name, "bytes":text.len()}))
                    .collect();
                json!({
                    "id":id, "directory":package.directory, "digest":package.digest,
                    "description":h.description, "user_only":h.user_only,
                    "kernel":h.kernel, "supported":h.supported(), "metadata":h.metadata,
                    "instruction_bytes":h.instructions.len(), "resources":resources,
                })
            })
            .collect();
        json!({"skills":skills})
    }

    /// Bind the authority once, before passing a view to a model or child.
    pub fn view(&self, invoker: Invoker) -> View<'_> {
        View {
            catalog: self,
            invoker,
        }
    }
}

impl View<'_> {
    pub fn entries(&self) -> impl Iterator<Item = Listing<'_>> {
        self.catalog
            .0
            .iter()
            .filter(|(_, p)| p.available(self.invoker))
            .map(|(id, p)| Listing {
                id,
                description: &p.header.description,
                digest: &p.digest,
            })
    }

    /// Qualified names, descriptions, and digests only. Empty discovery adds no bytes.
    pub fn prompt(&self, budget: usize) -> Result<String, Refusal> {
        let entries: Vec<_> = self.entries().collect();
        if entries.is_empty() {
            return Ok(String::new());
        }
        fit(json!(entries), budget)
    }

    fn select(&self, id: &str, digest: &str) -> Result<&Package, Refusal> {
        self.catalog
            .0
            .get(id)
            .filter(|p| p.available(self.invoker) && p.digest == digest)
            .ok_or(Refusal::Unavailable)
    }

    /// A single pinned body for a prompt transport with its own frame limit.
    pub fn instructions(&self, id: &str, digest: &str) -> Result<&str, Refusal> {
        Ok(&self.select(id, digest)?.header.instructions)
    }

    /// Return one JSON frame. The argument is data, separate from the unchanged body.
    pub fn expand(
        &self,
        id: &str,
        digest: &str,
        argument: &str,
        budget: usize,
    ) -> Result<String, Refusal> {
        let package = self.select(id, digest)?;
        if argument.len() > 1024 {
            return Err(Refusal::Unavailable);
        }
        fit(
            json!({
                "id":id, "digest":digest, "invoker":self.invoker,
                "instructions":package.header.instructions,"argument":argument,
                "resources":package.resources.keys().collect::<Vec<_>>()
            }),
            budget,
        )
    }

    /// Look up an exact resource name in the same pinned snapshot. Never reopen a path.
    pub fn resource(
        &self,
        id: &str,
        digest: &str,
        name: &str,
        budget: usize,
    ) -> Result<String, Refusal> {
        let text = self
            .select(id, digest)?
            .resources
            .get(name)
            .ok_or(Refusal::Unavailable)?;
        fit(
            json!({"id":id, "digest":digest, "name":name, "text":text}),
            budget,
        )
    }
}

fn fit(value: Value, budget: usize) -> Result<String, Refusal> {
    let frame = value.to_string();
    if frame.len() > budget {
        return Err(Refusal::OverBudget {
            required_bytes: frame.len(),
        });
    }
    Ok(frame)
}
