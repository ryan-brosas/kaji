//! A single connection serializes catalog changes with requests. A generation
//! can replace the programs but never the startup file grants or the budget.
use super::{Fault, PARAMS, descriptor, report_result};
use kaji_runtime::program::{self, Catalog, Entry};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) struct Profile {
    path: PathBuf,
    catalog: Catalog,
    id: String,
    revisions: Vec<(String, String)>,
}

impl Profile {
    pub(super) fn open(path: &Path, files: Vec<String>) -> Option<Self> {
        let (catalog, id) = Catalog::load(path).ok()?;
        let revisions = program::revisions(Path::new("."), files).ok()?;
        Some(Self {
            path: path.into(),
            catalog,
            id,
            revisions,
        })
    }

    // On any observed loss of authority the server drops this whole binding.
    pub(super) fn refresh(&mut self) -> Option<()> {
        let (next, id) = Catalog::load(&self.path).ok()?;
        if id != self.id {
            if next.generation <= self.catalog.generation {
                return None;
            }
            self.catalog = next;
            self.id = id;
        }
        let files = self.revisions.iter().map(|(p, _)| p.clone()).collect();
        (program::revisions(Path::new("."), files).ok()? == self.revisions).then_some(())
    }

    fn name(&self, entry: &Entry) -> String {
        format!("{}_v{}", entry.name, self.catalog.generation)
    }

    pub(super) fn list(&self, prompts: bool) -> Vec<Value> {
        self.catalog
            .tools
            .iter()
            .map(|entry| {
                let name = self.name(entry);
                if prompts {
                    json!({"name":name,"description":entry.description,"arguments":[]})
                } else {
                    descriptor(&name, &entry.description)
                }
            })
            .collect()
    }

    fn find(&self, name: &str) -> Result<&Entry, Fault> {
        self.catalog
            .tools
            .iter()
            .find(|e| self.name(e) == name)
            .ok_or(PARAMS)
    }

    pub(super) fn prompt(&self, name: &str) -> Result<Value, Fault> {
        let entry = self.find(name)?;
        Ok(
            json!({"description":entry.description, "messages":[{"role":"user","content":{"type":"text","text":entry.prompt}}]}),
        )
    }

    pub(super) fn call(&self, name: &str) -> Result<Option<Value>, Fault> {
        let entry = self.find(name)?;
        let Ok(report) = program::run_pinned(Path::new("."), &self.revisions, &entry.source) else {
            return Ok(None);
        };
        Ok(self.finish(report))
    }

    // A publication during a call cannot redirect it or release its data.
    fn finish(&self, report: program::Report) -> Option<Value> {
        let (_, id) = Catalog::load(&self.path).ok()?;
        (id == self.id).then(|| report_result(report))
    }
}

#[test]
fn a_replacement_between_execution_and_delivery_withholds_the_result() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let path = dir.path().join("catalog.json");
    let manifest = json!({"generation":1,"tools":[{"name":"example","prompt":"Read","description":"Read","source":r#"{let h=kaji.grep("fn replacement_publishes_prompts_and_tools_as_one_generation").await?; Ok(kaji.read(h,1).await?)}"#}]});
    fs::write(&path, manifest.to_string()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let profile = Profile::open(&path, vec!["tests/mcp.rs".into()]).unwrap();
    let entry = profile.find("example_v1").unwrap();
    let report = program::run_pinned(Path::new("."), &profile.revisions, &entry.source).unwrap();
    assert!(report.result.is_ok());
    fs::write(&path, r#"{"generation":2,"tools":[]}"#).unwrap();
    assert!(profile.finish(report).is_none());
}
