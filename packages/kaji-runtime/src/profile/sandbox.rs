//! Publish whole, isolated project generations. There is no mutable client
//! file or pointer to replace. A receipt beside each generation also makes a
//! deleted project distinguishable from a generation that never existed.
mod project;
mod storage;

use super::{
    Dialect, MAX_INPUT,
    render::{self, Project},
};
use crate::confined::resolve;
use rustix::{fs::OFlags, io::Errno};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs::File, os::unix::fs::MetadataExt, path::Path};
use storage::{create, directory, names, publish, read, write};

const LIMIT: usize = 64;
const PENDING: &str = "pending.json";

/// Operations on one explicit, private sandbox. No operation starts a client.
pub enum SandboxAction<'a> {
    Status,
    Apply { expected: u64, request: &'a [u8] },
    Rollback { expected: u64, to: u64 },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    dialect: Dialect,
    restored_from: Option<u64>,
    seal: String,
}

struct Generation {
    receipt: Receipt,
    project: Project,
}

struct History<'a> {
    path: &'a Path,
    items: Vec<Generation>,
    pending: bool,
}

impl<'a> History<'a> {
    fn report(&self) -> Option<Value> {
        let last = self.items.last()?;
        (!self.pending).then(|| {
            let mut report = json!({
                "dialect": last.receipt.dialect, "generation": self.items.len(),
                "digest": blake3::hash(&last.project.config).to_hex().as_str(),
                "restored_from": last.receipt.restored_from, "active": null
            });
            if let Some(skill) = &last.project.skill {
                report["skill_digest"] =
                    json!(blake3::hash(skill.markdown.as_bytes()).to_hex().as_str());
            }
            report
        })
    }

    fn tip(&self) -> Option<&str> {
        self.items.last().map(|g| g.receipt.seal.as_str())
    }

    fn get(&self, generation: u64) -> Option<&Generation> {
        self.items
            .get(usize::try_from(generation.checked_sub(1)?).ok()?)
    }

    fn verify(
        &self,
        root: &File,
        slot: &File,
        dialect: Dialect,
        restored_from: Option<u64>,
    ) -> Option<Generation> {
        let project::Loaded {
            project,
            config_id,
            skill_id,
        } = project::load(slot, dialect)?;
        if self
            .items
            .last()
            .is_some_and(|g| g.receipt.dialect != dialect)
        {
            return None;
        }
        if let Some(to) = restored_from
            && (to >= self.items.len() as u64 || self.get(to)?.project != project)
        {
            return None;
        }
        let meta = root.metadata().ok()?;
        // Config-only generations retain their original receipt bytes.
        let mut hash = if let Some(skill) = &project.skill {
            let mut hash = blake3::Hasher::new_derive_key("kaji managed project with skill v1");
            serde_json::to_writer(&mut hash, &(skill_id?, &skill.markdown)).ok()?;
            hash
        } else {
            blake3::Hasher::new_derive_key("kaji managed project v1")
        };
        serde_json::to_writer(
            &mut hash,
            &(
                self.path,
                meta.dev(),
                meta.ino(),
                slot.metadata().ok()?.ino(),
                config_id,
                self.items.len() + 1,
                self.tip(),
                dialect,
                restored_from,
            ),
        )
        .ok()?;
        hash.update(&project.config);
        let seal = hash.finalize().to_hex().to_string();
        let receipt = Receipt {
            dialect,
            restored_from,
            seal,
        };
        Some(Generation { receipt, project })
    }

    fn load(path: &'a Path, root: &File) -> Option<Self> {
        let mut entries = names(root, LIMIT * 2)?;
        let count = entries.len().div_ceil(2);
        let mut history = Self {
            path,
            items: Vec::new(),
            pending: false,
        };
        for n in 1..=count {
            let name = n.to_string();
            entries.take(&name)?;
            let slot = directory(root, &name)?;
            let marker = format!("{n}.json");
            let (raw, _) = if entries.remove(&marker) {
                only(&slot, "project")?;
                read(root, &marker)?
            } else {
                if n != count || names(&slot, 2)?.len() != 2 {
                    return None;
                }
                history.pending = true;
                read(&slot, PENDING)?
            };
            let receipt: Receipt = serde_json::from_slice(&raw).ok()?;
            let generation = history.verify(root, &slot, receipt.dialect, receipt.restored_from)?;
            if serde_json::to_vec(&generation.receipt).ok()? != raw {
                return None;
            }
            history.items.push(generation);
        }
        (count != 0 && entries.is_empty()).then_some(history)
    }
}

fn only(dir: &File, name: &str) -> Option<()> {
    names(dir, 1)?.contains(name).then_some(())
}

struct ParentLock<'a>(&'a File);

impl<'a> ParentLock<'a> {
    fn acquire(parent: &'a File) -> Option<Self> {
        parent.try_lock().ok()?;
        Some(Self(parent))
    }
}

impl Drop for ParentLock<'_> {
    fn drop(&mut self) {
        // A concurrent fork can retain the directory after this call returns.
        // End the lock with the operation, even on an early return.
        let _ = self.0.unlock();
    }
}

/// Verify a managed history and publish only at its expected generation.
/// After an interrupted publication only an identical retry can finish it.
pub fn sandbox(path: &Path, action: SandboxAction<'_>) -> Option<Value> {
    let parent = storage::parent(path)?;
    let name = path.file_name()?.to_str()?;
    let _lock = ParentLock::acquire(&parent)?;
    let existing = match resolve(&parent, name, OFlags::PATH) {
        Ok(_) => Some(directory(&parent, name)?),
        Err(Errno::NOENT) => None,
        _ => return None,
    };
    let history = match &existing {
        Some(root) => History::load(path, root)?,
        None => History {
            path,
            items: Vec::new(),
            pending: false,
        },
    };
    let (expected, dialect, project, restored) = match action {
        SandboxAction::Status => return history.report(),
        SandboxAction::Apply { expected, request } => {
            let (client, project) = render::render(request)?;
            (expected, client, project, None)
        }
        SandboxAction::Rollback { expected, to } if to < expected => {
            let prior = history.get(to)?;
            (
                expected,
                prior.receipt.dialect,
                prior.project.clone(),
                Some(to),
            )
        }
        SandboxAction::Rollback { .. } => return None,
    };
    let count = history.items.len() as u64;
    if let Some(last) = history.items.last() {
        if last.receipt.dialect != dialect {
            return None;
        }
        let retry =
            expected.checked_add(1) == Some(count) && last.receipt.restored_from == restored;
        if retry && history.pending && last.project == project {
            return finish(path, existing.as_ref()?, count, history.tip()?);
        }
        if !history.pending && (retry || expected == count) && last.project == project {
            // A previous rename may have succeeded just before a sync failed.
            let root = existing.as_ref()?;
            directory(root, &count.to_string())?.sync_all().ok()?;
            root.sync_all().ok()?;
            parent.sync_all().ok()?;
            return history.report();
        }
    }
    if expected != count || history.pending || history.items.len() >= LIMIT {
        return None;
    }
    let next = (count + 1).to_string();
    if existing.is_none() {
        storage::unused(&parent)?;
    }
    // Keep incomplete staging trees outside every published generation.
    let (temporary, staged) = storage::stage(&parent)?;
    let initial;
    let (root, slot) = if let Some(root) = &existing {
        (root, &staged)
    } else {
        initial = create(&staged, &next)?;
        (&staged, &initial)
    };
    project::stage(slot, dialect, &project)?;
    let proposed = history.verify(root, slot, dialect, restored)?;
    if proposed.project != project {
        return None;
    }
    write(slot, PENDING, &serde_json::to_vec(&proposed.receipt).ok()?)?;
    if existing.is_some() {
        let current = History::load(path, &directory(&parent, name)?)?;
        if current.pending || current.tip() != history.tip() {
            return None;
        }
        publish(&parent, &temporary, root, &next)?;
    } else {
        staged.sync_all().ok()?;
        publish(&parent, &temporary, &parent, name)?;
    }
    let current = directory(&parent, name)?;
    if History::load(path, &current)?.tip()? != proposed.receipt.seal {
        return None;
    }
    finish(path, &current, count + 1, &proposed.receipt.seal)
}

fn finish(path: &Path, root: &File, generation: u64, seal: &str) -> Option<Value> {
    let slot = directory(root, &generation.to_string())?;
    publish(&slot, PENDING, root, &format!("{generation}.json"))?;
    let parent = storage::parent(path)?;
    parent.sync_all().ok()?;
    let current = directory(&parent, path.file_name()?.to_str()?)?;
    let history = History::load(path, &current)?;
    (history.tip()? == seal).then_some(())?;
    history.report()
}

#[cfg(test)]
#[test]
fn a_retained_directory_descriptor_does_not_extend_the_sandbox_lock() {
    let dir = tempfile::tempdir().unwrap();
    let owner = File::open(dir.path()).unwrap();
    let observer = File::open(dir.path()).unwrap();
    let lock = ParentLock::acquire(&owner).unwrap();
    let inherited = owner.try_clone().unwrap();
    assert!(ParentLock::acquire(&observer).is_none());
    drop(lock);
    drop(owner);
    assert!(ParentLock::acquire(&observer).is_some());
    drop(inherited);
}

#[cfg(test)]
#[test]
fn skill_digest_covers_the_original_markdown_without_normalizing_line_endings() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let parent = tempfile::tempdir().unwrap();
    fs::set_permissions(parent.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let path = parent.path().join("managed");
    let text =
        "---\r\nname: review\r\ndescription: Review this.\r\n---\r\nKeep the exact bytes.\r\n";
    let request = json!({"dialect":"codex-v1", "executable":"/opt/kaji", "manifest":"/catalog",
        "files":["lib.rs"], "skill":text})
    .to_string();
    let report = sandbox(
        &path,
        SandboxAction::Apply {
            expected: 0,
            request: request.as_bytes(),
        },
    )
    .unwrap();
    assert_eq!(
        report["skill_digest"],
        blake3::hash(text.as_bytes()).to_hex().as_str()
    );
    assert_eq!(sandbox(&path, SandboxAction::Status), Some(report));
}
