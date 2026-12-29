//! One trusted supervisor owns a bounded budget for disposable workers.
//! All provider calls are synchronous. Run the controller off the worker
//! being supervised and reconcile outstanding operations after restart.
use crate::{
    journal::sqlite::Store,
    session::{SessionId, Target},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Error, ErrorKind, Result},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

mod artifact;
pub use artifact::{ExportStatus, availability};
#[cfg(test)]
mod tests;

const PROFILE: &str = "kaji/disposable/1";
const MAX_ATTEMPTS: usize = 32;

/// An operator-approved immutable job and quote. Deadlines are Unix seconds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub task: String,
    /// Starts at one. Replacement requires confirmed removal of the previous attempt.
    pub epoch: u32,
    /// Host digest of the approved profile, inputs, recipe and grants.
    pub digest: String,
    /// Maximum total cost including teardown, in millionths of a US dollar.
    pub quote_microusd: u64,
    pub claim_before: u64,
    pub export_before: u64,
    /// Enforced independently by the provider, even if the controller dies.
    pub expires: u64,
}

/// Authenticated, provider-owned resource group including all its dependencies.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allocation {
    pub operation: String,
    pub resource: String,
    pub generation: String,
    pub plan_digest: String,
    pub expires: u64,
}

#[derive(Clone, Debug)]
pub enum Inventory {
    /// Includes an empty, eventually consistent listing.
    Unknown,
    Present(Allocation),
    /// The create is terminal and all resources for the operation are gone.
    /// An invoice may arrive later.
    Absent {
        operation: String,
        invoice_microusd: Option<u64>,
    },
}

/// A trusted adapter for a single account and profile. Never infer ownership
/// from names or labels. Bound each call and keep credentials outside Kaji.
pub trait Provider {
    fn profile(&self) -> &str;
    /// Resolve the approved plan against current prices, grants and placement.
    /// Return an error if an independent hard expiry cannot be guaranteed.
    fn quote(&mut self, plan: &Plan) -> Result<Plan>;
    /// Atomically enforce the checked plan and deadline with this creation key.
    fn create(&mut self, operation: &str, plan: &Plan) -> Result<()>;
    fn inventory(&mut self, operation: &str) -> Result<Inventory>;
    /// Idempotently release only this owned generation, checking identity
    /// again at mutation time. A successful reply does not establish absence.
    fn delete(&mut self, allocation: &Allocation) -> Result<()>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Provisioning,
    Ready,
    /// One worker has the dispatch right. The process may not have started.
    Claimed,
    /// Inventory conflicted with the approved resource. Requires operator review.
    Quarantined,
    Releasing,
    AwaitingInvoice,
    Settled,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Lease {
    pub operation: String,
    pub plan: Plan,
    pub phase: Phase,
    pub allocation: Option<Allocation>,
    pub worker: Option<String>,
    /// Acknowledged digest of the complete artifact at the supervisor.
    pub exported: Option<String>,
    pub invoice_microusd: Option<u64>,
}

/// First conflicting inventory observation for an operation. Only store
/// bounded labels from the same operation and approved plan.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum InventoryConflict {
    Reappeared,
    WrongOperation,
    WrongExpiry,
    WrongPlan,
    InvalidLabel,
    Replaced {
        resource: String,
        generation: String,
    },
}

impl Lease {
    fn conflict(&self, observed: &Allocation) -> Option<InventoryConflict> {
        use InventoryConflict::*;
        if observed.operation != self.operation {
            Some(WrongOperation)
        } else if self.phase == Phase::AwaitingInvoice {
            Some(Reappeared)
        } else if observed.expires != self.plan.expires {
            Some(WrongExpiry)
        } else if observed.plan_digest != self.plan.digest {
            Some(WrongPlan)
        } else if !label(&observed.resource) || !label(&observed.generation) {
            Some(InvalidLabel)
        } else if self.allocation.as_ref().is_some_and(|old| old != observed) {
            Some(Replaced {
                resource: observed.resource.clone(),
                generation: observed.generation.clone(),
            })
        } else {
            None
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Destination {
    Local,
    External,
}

// Keep ordinary rows byte-compatible with the original Lease encoding.
// Evidence on the transition into quarantine never grants deletion rights.
#[derive(Serialize, Deserialize)]
struct Entry<T> {
    #[serde(flatten)]
    lease: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conflict: Option<InventoryConflict>,
    // Only the receipt row records provenance. Never infer it from files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    destination: Option<Destination>,
}

#[derive(Debug, Serialize)]
pub struct Ledger {
    pub id: String,
    pub profile: String,
    pub budget_microusd: u64,
    pub leases: BTreeMap<String, Lease>,
}

/// Operation keys grouped by the evidence that is still missing.
#[derive(Debug, Default, Serialize)]
pub struct Recovery {
    pub unconfirmed_resources: Vec<String>,
    pub awaiting_invoice: Vec<String>,
    /// Claimed attempts closed for export without a verified artifact.
    /// These remain visible after cleanup and billing finish.
    pub incomplete_exports: Vec<String>,
}

impl Ledger {
    /// Read the last durable observations, without calling the provider.
    pub fn recovery(&self) -> Recovery {
        let mut report = Recovery::default();
        for (key, lease) in &self.leases {
            match lease.phase {
                Phase::Settled => (),
                Phase::AwaitingInvoice => report.awaiting_invoice.push(key.clone()),
                _ => report.unconfirmed_resources.push(key.clone()),
            }
            let missing = lease.worker.is_some() && lease.exported.is_none();
            if missing && lease.phase != Phase::Claimed {
                report.incomplete_exports.push(key.clone());
            }
        }
        report
    }

    /// Outstanding holds plus final invoices, including any provider overrun.
    pub fn committed_microusd(&self) -> u128 {
        self.leases
            .values()
            .map(|l| u128::from(l.invoice_microusd.unwrap_or(l.plan.quote_microusd)))
            .sum()
    }

    fn within_budget(&self, additional: u64) -> bool {
        self.committed_microusd() + u128::from(additional) <= u128::from(self.budget_microusd)
    }

    // A previously absent allocation can reappear after its successor
    // has been reserved or claimed. Fence every later epoch in that task.
    fn predecessors_clear(&self, plan: &Plan) -> bool {
        self.leases
            .values()
            .filter(|l| l.plan.task == plan.task && l.plan.epoch < plan.epoch)
            .all(|l| {
                l.exported.is_none() && matches!(l.phase, Phase::AwaitingInvoice | Phase::Settled)
            })
    }

    fn key(&self, plan: &Plan) -> String {
        format!("{}:{}:{}", self.id, plan.task, plan.epoch)
    }
}

fn require(ok: bool, reason: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::new(ErrorKind::PermissionDenied, reason))
    }
}

fn label(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Error::other)?
        .as_secs())
}

struct Snapshot {
    ledger: Ledger,
    conflicts: BTreeMap<String, InventoryConflict>,
    destinations: BTreeMap<String, Destination>,
}

fn replay(id: u128, rows: &[Vec<u8>]) -> Result<Snapshot> {
    let (first, rest) = rows
        .split_first()
        .ok_or_else(|| Error::other("missing lease budget"))?;
    let (profile, budget_microusd) = serde_json::from_slice(first)?;
    let mut ledger = Ledger {
        id: id.to_string(),
        profile,
        budget_microusd,
        leases: BTreeMap::new(),
    };
    let mut conflicts = BTreeMap::new();
    let mut destinations = BTreeMap::new();
    for bytes in rest {
        let Entry {
            lease,
            conflict,
            destination,
        }: Entry<Lease> = serde_json::from_slice(bytes)?;
        require(lease.operation == ledger.key(&lease.plan), "foreign lease")?;
        let previous = ledger
            .leases
            .get(&lease.operation)
            .and_then(|l| l.exported.as_ref());
        if let Some(digest) = previous {
            require(
                lease.exported.as_ref() == Some(digest),
                "export receipt changed",
            )?;
        }
        if let Some(destination) = destination {
            require(
                previous.is_none() && lease.exported.is_some() && lease.phase == Phase::Releasing,
                "unexpected export destination",
            )?;
            destinations.insert(lease.operation.clone(), destination);
        }
        if let Some(observed) = conflict {
            require(
                lease.phase == Phase::Quarantined,
                "unexpected inventory conflict",
            )?;
            conflicts.entry(lease.operation.clone()).or_insert(observed);
        }
        ledger.leases.insert(lease.operation.clone(), lease);
    }
    Ok(Snapshot {
        ledger,
        conflicts,
        destinations,
    })
}

/// Recover operation keys and outstanding costs without opening a provider.
pub fn show(dir: &Path) -> Result<Ledger> {
    Ok(inspect(dir)?.0)
}

/// Read the current ledger and the first recorded inventory conflict per
/// operation from one snapshot, including issues followed by settlement.
pub fn inspect(dir: &Path) -> Result<(Ledger, BTreeMap<String, InventoryConflict>)> {
    let (id, rows) = Store::inspect(dir, PROFILE).map_err(Error::other)?;
    let snapshot = replay(id, &rows)?;
    Ok((snapshot.ledger, snapshot.conflicts))
}

/// The directory lock serializes admissions across all tasks in this budget.
pub struct Controller {
    store: Store,
    ledger: Ledger,
    revision: Option<u64>,
    clock: fn() -> Result<u64>,
}

impl Controller {
    /// Create a new budget. Use a private directory outside every workspace.
    pub fn create(dir: &Path, profile: &str, budget_microusd: u64) -> Result<Self> {
        require(
            label(profile) && budget_microusd > 0,
            "invalid lease budget",
        )?;
        let mut store = Store::acquire(dir, PROFILE, Some(Target::New)).map_err(Error::other)?;
        let first = serde_json::to_vec(&(profile, budget_microusd))?;
        store.append(0, &first).map_err(Error::other)?;
        let ledger = replay(store.incarnation(), &[first])?.ledger;
        Ok(Self {
            store,
            ledger,
            revision: Some(1),
            clock: now,
        })
    }

    /// Require the original incarnation. A missing directory never resets a budget.
    pub fn open(dir: &Path, id: &str) -> Result<Self> {
        let target = Target::Existing(id.parse::<SessionId>().map_err(Error::other)?);
        let store = Store::acquire(dir, PROFILE, Some(target)).map_err(Error::other)?;
        let rows = store.load().map_err(Error::other)?;
        let ledger = replay(store.incarnation(), &rows)?.ledger;
        Ok(Self {
            store,
            ledger,
            revision: Some(rows.len() as u64),
            clock: now,
        })
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    fn get(&self, key: &str) -> Result<Lease> {
        self.ledger
            .leases
            .get(key)
            .cloned()
            .ok_or_else(|| Error::other("unknown lease"))
    }

    fn commit(&mut self, lease: Lease) -> Result<()> {
        self.record(lease, None, None)
    }

    fn record(
        &mut self,
        lease: Lease,
        conflict: Option<InventoryConflict>,
        destination: Option<Destination>,
    ) -> Result<()> {
        let revision = self
            .revision
            .ok_or_else(|| Error::other("reopen the lease controller"))?;
        if self.ledger.leases.get(&lease.operation) != Some(&lease) {
            let bytes = serde_json::to_vec(&Entry {
                lease: &lease,
                conflict,
                destination,
            })?;
            // An uncertain commit must fence even an otherwise identical
            // deletion intent until the durable state has been reopened.
            self.revision = None;
            self.store.append(revision, &bytes).map_err(Error::other)?;
            self.revision = Some(revision + 1);
            self.ledger.leases.insert(lease.operation.clone(), lease);
        }
        Ok(())
    }

    fn check_quote(&self, provider: &mut impl Provider, plan: &Plan) -> Result<()> {
        require((self.clock)()? < plan.claim_before, "claim window closed")?;
        require(provider.quote(plan)? == *plan, "quote or placement changed")?;
        require((self.clock)()? < plan.claim_before, "claim window closed")
    }

    /// Reserve once before attempting creation. After an error, look up the
    /// original task and epoch. Repeating this call never repeats creation.
    pub fn reserve(&mut self, provider: &mut impl Provider, plan: Plan) -> Result<String> {
        require(
            self.ledger.profile == provider.profile(),
            "different provider",
        )?;
        let operation = self.ledger.key(&plan);
        if let Some(old) = self.ledger.leases.get(&operation) {
            require(old.plan == plan, "changed lease plan")?;
            return Ok(operation);
        }
        require(
            label(&plan.task)
                && plan.digest.len() == 64
                && plan
                    .digest
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                && plan.quote_microusd > 0
                && plan.claim_before < plan.export_before
                && plan.export_before < plan.expires,
            "invalid lease plan",
        )?;
        let prior = self
            .ledger
            .leases
            .values()
            .filter(|l| l.plan.task == plan.task)
            .max_by_key(|l| l.plan.epoch);
        require(
            prior.map_or(Some(1), |l| l.plan.epoch.checked_add(1)) == Some(plan.epoch)
                && self.ledger.predecessors_clear(&plan),
            "stale or competing lease",
        )?;
        require(
            self.ledger.leases.len() < MAX_ATTEMPTS
                && self.ledger.within_budget(plan.quote_microusd),
            "lease budget exhausted",
        )?;
        self.check_quote(provider, &plan)?;
        self.commit(Lease {
            operation: operation.clone(),
            plan: plan.clone(),
            phase: Phase::Provisioning,
            allocation: None,
            worker: None,
            exported: None,
            invoice_microusd: None,
        })?;
        provider.create(&operation, &plan)?;
        Ok(operation)
    }

    /// Visit each unsettled operation once, checking resources before invoices.
    /// A provider error belongs to that key. An uncertain journal write fences
    /// the entire controller and requires reopening before any further calls.
    pub fn reconcile_all(
        &mut self,
        provider: &mut impl Provider,
    ) -> Result<BTreeMap<String, Result<Phase>>> {
        require(self.revision.is_some(), "reopen the lease controller")?;
        require(
            self.ledger.profile == provider.profile(),
            "different provider",
        )?;
        let pending = self.ledger.recovery();
        let mut results = BTreeMap::new();
        for key in pending
            .unconfirmed_resources
            .into_iter()
            .chain(pending.awaiting_invoice)
        {
            let result = self.reconcile(provider, &key);
            require(self.revision.is_some(), "reopen the lease controller")?;
            results.insert(key, result);
        }
        Ok(results)
    }

    /// Poll one operation. The host must drive this after restart, at
    /// deadlines, and until both deletion and final billing are confirmed.
    pub fn reconcile(&mut self, provider: &mut impl Provider, key: &str) -> Result<Phase> {
        require(
            self.ledger.profile == provider.profile(),
            "different provider",
        )?;
        let mut lease = self.get(key)?;
        if lease.phase == Phase::Settled {
            return Ok(Phase::Settled);
        }
        let observed = provider.inventory(key);
        let now = (self.clock)()?;
        let deadline = if lease.worker.is_some() {
            lease.plan.export_before
        } else {
            lease.plan.claim_before
        };
        if now >= deadline && !matches!(lease.phase, Phase::AwaitingInvoice | Phase::Quarantined) {
            lease.phase = Phase::Releasing;
            self.commit(lease.clone())?;
        }
        match observed? {
            Inventory::Unknown => return Err(Error::other("inventory unconfirmed")),
            Inventory::Absent {
                operation,
                invoice_microusd,
            } => {
                require(operation == key, "foreign inventory receipt")?;
                lease.invoice_microusd = invoice_microusd;
                lease.phase = if invoice_microusd.is_some() {
                    Phase::Settled
                } else {
                    Phase::AwaitingInvoice
                };
            }
            Inventory::Present(allocation) => {
                // A resource reappearing after confirmed removal must also
                // fence a replacement claim across supervisor restarts.
                if let Some(conflict) = lease.conflict(&allocation) {
                    lease.phase = Phase::Quarantined;
                    self.record(lease, Some(conflict), None)?;
                    return Err(Error::other("allocation identity mismatch"));
                }
                lease.allocation = Some(allocation.clone());
                if lease.phase == Phase::Releasing {
                    self.commit(lease)?;
                    provider.delete(&allocation)?;
                    return Ok(Phase::Releasing);
                }
                if lease.phase == Phase::Provisioning {
                    lease.phase = Phase::Ready;
                }
            }
        }
        let phase = lease.phase;
        self.commit(lease)?;
        Ok(phase)
    }

    /// Only the caller that receives true may dispatch. The supervisor must
    /// authenticate this worker and verify staging against the approved plan.
    pub fn claim(
        &mut self,
        provider: &mut impl Provider,
        expected: &Allocation,
        worker: &str,
    ) -> Result<bool> {
        let key = &expected.operation;
        let mut lease = self.get(key)?;
        require(
            label(worker)
                && lease.allocation.as_ref() == Some(expected)
                && self.ledger.profile == provider.profile(),
            "wrong allocation",
        )?;
        if lease.phase == Phase::Claimed && lease.worker.as_deref() == Some(worker) {
            return Ok(false);
        }
        require(
            lease.phase == Phase::Ready
                && self.ledger.predecessors_clear(&lease.plan)
                && self.reconcile(provider, key)? == Phase::Ready,
            "lease unavailable",
        )?;
        // Another invoice may have settled since reservation. The ready
        // allocation's own hold is already included in the ledger.
        require(self.ledger.within_budget(0), "lease budget exhausted")?;
        self.check_quote(provider, &lease.plan)?;
        lease.phase = Phase::Claimed;
        lease.worker = Some(worker.into());
        self.commit(lease)?;
        Ok(true)
    }

    /// Acknowledge a complete, already durably stored artifact. The trusted
    /// supervisor supplies the expected digest from the checked manifest.
    pub fn export(
        &mut self,
        provider: &mut impl Provider,
        key: &str,
        worker: &str,
        digest: &str,
        artifact: &[u8],
    ) -> Result<()> {
        let Some(lease) = self.export_candidate(provider, key, worker, digest, artifact)? else {
            return Ok(());
        };
        self.acknowledge(provider, lease, digest, None)
    }

    fn export_candidate(
        &self,
        provider: &impl Provider,
        key: &str,
        worker: &str,
        digest: &str,
        artifact: &[u8],
    ) -> Result<Option<Lease>> {
        let lease = self.get(key)?;
        require(
            self.ledger.profile == provider.profile()
                && lease.worker.as_deref() == Some(worker)
                && !artifact.is_empty()
                && blake3::hash(artifact).to_hex().as_str() == digest,
            "wrong worker or incomplete artifact",
        )?;
        if lease.exported.as_deref() == Some(digest) {
            return Ok(None);
        }
        require(
            lease.phase == Phase::Claimed && self.ledger.predecessors_clear(&lease.plan),
            "export window closed",
        )?;
        Ok(Some(lease))
    }

    fn acknowledge(
        &mut self,
        provider: &mut impl Provider,
        mut lease: Lease,
        digest: &str,
        local: Option<&std::fs::File>,
    ) -> Result<()> {
        require(
            self.reconcile(provider, &lease.operation)? == Phase::Claimed,
            "export window closed",
        )?;
        // Inventory may block. Recheck the original file and its directory
        // entry before the final deadline check and receipt commit.
        if let Some(pin) = local {
            artifact::read(
                self.store.directory(),
                &artifact::name(&lease.operation),
                digest,
                pin,
            )?;
        }
        require(
            (self.clock)()? < lease.plan.export_before,
            "export window closed",
        )?;
        lease.exported = Some(digest.into());
        lease.phase = Phase::Releasing;
        let destination = if local.is_some() {
            Destination::Local
        } else {
            Destination::External
        };
        self.record(lease, None, Some(destination))
    }

    /// Fence work immediately. Reconcile even when creation never replied.
    pub fn cancel(&mut self, key: &str) -> Result<()> {
        let mut lease = self.get(key)?;
        if matches!(
            lease.phase,
            Phase::Provisioning | Phase::Ready | Phase::Claimed | Phase::Quarantined
        ) {
            lease.phase = Phase::Releasing;
            self.commit(lease)?;
        }
        Ok(())
    }
}
