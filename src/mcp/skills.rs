use super::{Fault, PARAMS, RESPONSE, only};
use kaji_runtime::skills::{Catalog, Invoker};
use serde_json::{Value, json};
use std::ffi::OsString;

/// Pin one generation for this connection. Client metadata never grants
/// operator rights, even when the client knows a private skill's digest.
pub(super) struct Prompts {
    catalog: Catalog,
    listing: Value,
}

impl Prompts {
    pub(super) fn open(roots: &[OsString]) -> Option<Self> {
        let roots = roots
            .iter()
            .map(|arg| arg.to_str())
            .collect::<Option<Vec<_>>>()?;
        let catalog = crate::skills::catalog(&roots)?;
        let entries: Vec<_> = catalog
            .view(Invoker::Child)
            .entries()
            .map(|entry| {
                json!({
                    "name":format!("{}@{}",entry.id,entry.digest),
                    "description":entry.description, "arguments":[]
                })
            })
            .collect();
        let listing = json!({"prompts":entries});
        // Reserve room for the response envelope and a fully escaped 128-byte ID.
        (listing.to_string().len() <= RESPONSE - 1024).then_some(Self { catalog, listing })
    }

    pub(super) fn access(&self, method: &str, params: &Value) -> Result<Value, Fault> {
        match method {
            "prompts/list" if only(params, &["_meta"]) => Ok(self.listing.clone()),
            "prompts/get"
                if only(params, &["name", "arguments", "_meta"])
                    && params.get("arguments").is_none_or(|a| only(a, &[])) =>
            {
                let (id, digest) = params["name"]
                    .as_str()
                    .and_then(|s| s.split_once('@'))
                    .ok_or(PARAMS)?;
                let view = self.catalog.view(Invoker::Child);
                let text = view.instructions(id, digest).map_err(|_| PARAMS)?;
                Ok(json!({"messages":[{"role":"user","content":{"type":"text","text":text}}]}))
            }
            "prompts/list" | "prompts/get" => Err(PARAMS),
            _ => Err((-32601, "Method not found")),
        }
    }
}
