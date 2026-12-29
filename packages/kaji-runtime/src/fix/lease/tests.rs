use super::*;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use tempfile::TempDir;

const PAYLOAD: &[u8] = b"verified job report";

#[derive(Clone, Copy, Debug)]
enum LocalChange {
    Remove,
    Replace,
    Rewrite,
}

struct Cloud {
    root: TempDir,
    account: &'static str,
    quote: u64,
    lost_reply: bool,
    unreachable: Option<String>,
    creates: u32,
    deletes: u32,
    observed: Inventory,
    change_local_on_inventory: Option<LocalChange>,
}

impl Cloud {
    fn new() -> Self {
        Self {
            root: tempfile::Builder::new()
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()
                .unwrap(),
            account: "account-1",
            quote: 40,
            lost_reply: false,
            unreachable: None,
            creates: 0,
            deletes: 0,
            observed: Inventory::Unknown,
            change_local_on_inventory: None,
        }
    }

    fn start(&self) -> Controller {
        let mut c = Controller::create(self.root.path(), self.account, 60).unwrap();
        c.clock = || Ok(100);
        c
    }

    fn reopen(&self, c: Controller) -> Controller {
        let id = c.ledger().id.clone();
        let clock = c.clock;
        drop(c);
        let mut c = Controller::open(self.root.path(), &id).unwrap();
        c.clock = clock;
        c
    }

    fn ready(&mut self, c: &mut Controller) -> Allocation {
        let key = c.reserve(self, plan()).unwrap();
        assert_eq!(c.reconcile(self, &key).unwrap(), Phase::Ready);
        c.ledger().leases[&key].allocation.clone().unwrap()
    }

    fn confirm(&mut self, key: &str, cost: Option<u64>) {
        self.observed = Inventory::Absent {
            operation: key.into(),
            invoice_microusd: cost,
        };
    }
}

impl Provider for Cloud {
    fn profile(&self) -> &str {
        self.account
    }

    fn quote(&mut self, plan: &Plan) -> Result<Plan> {
        Ok(Plan {
            quote_microusd: self.quote,
            ..plan.clone()
        })
    }

    fn create(&mut self, key: &str, plan: &Plan) -> Result<()> {
        // The provider can see the durable hold before any billable action.
        let view = show(self.root.path())?;
        assert_eq!(view.leases[key].phase, Phase::Provisioning);
        assert_eq!(view.leases[key].plan, *plan);
        self.creates += 1;
        self.observed = Inventory::Present(Allocation {
            operation: key.into(),
            resource: "vm".into(),
            generation: self.creates.to_string(),
            plan_digest: plan.digest.clone(),
            expires: plan.expires,
        });
        require(!self.lost_reply, "create disconnected")
    }

    fn inventory(&mut self, key: &str) -> Result<Inventory> {
        if self.unreachable.as_deref() == Some(key) {
            return Err(Error::other("inventory disconnected"));
        }
        if let Some(change) = self.change_local_on_inventory.take() {
            let path = self.root.path().join(artifact::name(key));
            assert_eq!(std::fs::read(&path).unwrap(), PAYLOAD);
            match change {
                LocalChange::Remove => std::fs::remove_file(path).unwrap(),
                LocalChange::Rewrite => std::fs::write(path, [0; PAYLOAD.len()]).unwrap(),
                LocalChange::Replace => {
                    let replacement = self.root.path().join("replacement");
                    std::fs::write(&replacement, PAYLOAD).unwrap();
                    std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o600))
                        .unwrap();
                    assert_ne!(
                        std::fs::metadata(&path).unwrap().ino(),
                        std::fs::metadata(&replacement).unwrap().ino()
                    );
                    // Keep both files linked. Only the slot identity changes.
                    std::fs::rename(&path, self.root.path().join("original")).unwrap();
                    std::fs::rename(replacement, path).unwrap();
                }
            }
        }
        Ok(self.observed.clone())
    }

    fn delete(&mut self, expected: &Allocation) -> Result<()> {
        let view = show(self.root.path())?;
        let lease = &view.leases[&expected.operation];
        assert_eq!(lease.phase, Phase::Releasing);
        assert_eq!(lease.allocation.as_ref(), Some(expected));
        self.deletes += 1;
        self.observed = Inventory::Unknown;
        require(!self.lost_reply, "delete disconnected")
    }
}

fn plan() -> Plan {
    Plan {
        task: "verify".into(),
        epoch: 1,
        digest: "a".repeat(64),
        quote_microusd: 40,
        claim_before: 120,
        export_before: 180,
        expires: 200,
    }
}

#[test]
fn lost_replies_hold_the_shared_budget_until_absence_and_billing() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    cloud.lost_reply = true;
    assert!(c.reserve(&mut cloud, plan()).is_err());
    let mut c = cloud.reopen(c);
    let key = c.reserve(&mut cloud, plan()).unwrap();
    assert_eq!(cloud.creates, 1);
    let other = Plan {
        task: "other".into(),
        ..plan()
    };
    assert!(c.reserve(&mut cloud, other.clone()).is_err());
    c.cancel(&key).unwrap();
    let mut c = cloud.reopen(c);
    let present = std::mem::replace(&mut cloud.observed, Inventory::Unknown);
    assert!(c.reconcile(&mut cloud, &key).is_err());
    assert_eq!(cloud.deletes, 0);
    cloud.observed = present;
    assert!(c.reconcile(&mut cloud, &key).is_err());
    assert_eq!(cloud.deletes, 1);
    let mut c = cloud.reopen(c);
    assert_eq!(c.ledger().leases[&key].phase, Phase::Releasing);
    assert!(c.reconcile(&mut cloud, &key).is_err());
    cloud.confirm("foreign", Some(0));
    assert!(c.reconcile(&mut cloud, &key).is_err());
    cloud.confirm(&key, None);
    assert_eq!(
        c.reconcile(&mut cloud, &key).unwrap(),
        Phase::AwaitingInvoice
    );
    assert_eq!(c.ledger().committed_microusd(), 40);
    assert!(c.reserve(&mut cloud, other.clone()).is_err());
    let mut c = cloud.reopen(c);
    cloud.confirm(&key, Some(20));
    assert_eq!(c.reconcile(&mut cloud, &key).unwrap(), Phase::Settled);
    cloud.lost_reply = false;
    let second = c.reserve(&mut cloud, other).unwrap();
    assert_eq!(c.ledger().committed_microusd(), 60);
    cloud.confirm(&second, Some(u64::MAX));
    c.reconcile(&mut cloud, &second).unwrap();
    assert_eq!(c.ledger().committed_microusd(), u128::from(u64::MAX) + 20);
}

#[test]
fn duplicate_claim_and_interrupted_export_never_dispatch_or_release_twice() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    let a = cloud.ready(&mut c);
    let key = &a.operation;
    let mut c = cloud.reopen(c);
    assert!(c.claim(&mut cloud, &a, "ada").unwrap());
    let mut c = cloud.reopen(c);
    assert!(!c.claim(&mut cloud, &a, "ada").unwrap());
    assert!(c.claim(&mut cloud, &a, "bob").is_err());
    let digest = blake3::hash(PAYLOAD).to_hex();
    assert!(c.export(&mut cloud, key, "bob", &digest, PAYLOAD).is_err());
    assert!(
        c.export(&mut cloud, key, "ada", &digest, &PAYLOAD[..3])
            .is_err()
    );
    let mut c = cloud.reopen(c);
    assert_eq!(c.reconcile(&mut cloud, key).unwrap(), Phase::Claimed);
    assert_eq!(cloud.deletes, 0);
    c.export(&mut cloud, key, "ada", &digest, PAYLOAD).unwrap();
    let mut c = cloud.reopen(c);
    assert_eq!(c.reconcile(&mut cloud, key).unwrap(), Phase::Releasing);
    assert_eq!(cloud.deletes, 1);
    assert_eq!(c.ledger().committed_microusd(), 40);
    c.export(&mut cloud, key, "ada", &digest, PAYLOAD).unwrap();
    assert!(c.claim(&mut cloud, &a, "ada").is_err());
    cloud.confirm(key, Some(10));
    assert_eq!(c.reconcile(&mut cloud, key).unwrap(), Phase::Settled);
    assert_eq!(
        c.ledger().leases[key].exported.as_deref(),
        Some(digest.as_str())
    );
    assert!(c.reserve(&mut cloud, Plan { epoch: 2, ..plan() }).is_err());
    assert_eq!((cloud.creates, cloud.deletes), (1, 1));
    assert!(c.local_artifact(key).is_err());
}

#[test]
fn a_fenced_controller_or_foreign_profile_cannot_sweep_pending_deletes() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    let a = cloud.ready(&mut c);
    c.cancel(&a.operation).unwrap();
    cloud.account = "different";
    assert!(c.reconcile_all(&mut cloud).is_err());
    cloud.account = "account-1";
    c.revision = None;
    assert!(c.reconcile_all(&mut cloud).is_err());
    assert_eq!(cloud.deletes, 0);
    let mut c = cloud.reopen(c);
    c.reconcile_all(&mut cloud).unwrap();
    assert_eq!(cloud.deletes, 1);
}

#[test]
fn recovery_checks_other_deadlines_after_a_provider_error_and_retains_missing_exports() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    cloud.quote = 20;
    let blocked = Plan {
        task: "blocked".into(),
        quote_microusd: 20,
        ..plan()
    };
    let first = c.reserve(&mut cloud, blocked).unwrap();
    cloud.unreachable = Some(first.clone());
    cloud.quote = 40;
    let allocation = cloud.ready(&mut c);
    let second = &allocation.operation;
    assert!(c.claim(&mut cloud, &allocation, "ada").unwrap());
    let mut c = cloud.reopen(c);
    c.clock = || Ok(180);
    let pass = c.reconcile_all(&mut cloud).unwrap();
    assert!(pass[&first].is_err());
    assert_eq!(pass[second].as_ref().unwrap(), &Phase::Releasing);
    assert_eq!((cloud.creates, cloud.deletes), (2, 1));
    let mut c = cloud.reopen(c);
    let report = c.ledger().recovery();
    assert_eq!(
        report.unconfirmed_resources,
        [first.as_str(), second.as_str()]
    );
    assert_eq!(report.incomplete_exports, [second.as_str()]);
    assert_eq!(c.ledger().committed_microusd(), 60);

    cloud.confirm(second, None);
    c.reconcile_all(&mut cloud).unwrap();
    let report = c.ledger().recovery();
    assert_eq!(report.unconfirmed_resources, [first.as_str()]);
    assert_eq!(report.awaiting_invoice, [second.as_str()]);
    assert_eq!(c.ledger().committed_microusd(), 60);
    cloud.confirm(second, Some(10));
    c.reconcile_all(&mut cloud).unwrap();
    let mut c = cloud.reopen(c);
    assert_eq!(c.ledger().committed_microusd(), 30);
    cloud.unreachable = None;
    cloud.confirm(&first, Some(5));
    assert_eq!(c.reconcile_all(&mut cloud).unwrap().len(), 1);
    assert!(c.reconcile_all(&mut cloud).unwrap().is_empty());
    let final_report = c.ledger().recovery();
    assert_eq!(final_report.incomplete_exports, [second.as_str()]);
    assert_eq!(c.ledger().committed_microusd(), 15);
    assert_eq!((cloud.creates, cloud.deletes), (2, 1));
}

#[test]
fn expiry_fences_late_workers_and_replacement_needs_a_new_epoch() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    let a = cloud.ready(&mut c);
    let key = &a.operation;
    c.claim(&mut cloud, &a, "ada").unwrap();
    let mut next = Plan { epoch: 2, ..plan() };
    assert!(c.reserve(&mut cloud, next.clone()).is_err());
    c.clock = || Ok(180);
    let digest = blake3::hash(PAYLOAD).to_hex();
    assert!(c.export(&mut cloud, key, "ada", &digest, PAYLOAD).is_err());
    assert_eq!(cloud.deletes, 1);
    let mut c = cloud.reopen(c);
    assert_eq!(c.ledger().leases[key].phase, Phase::Releasing);
    assert!(c.ledger().leases[key].exported.is_none());
    cloud.confirm(key, Some(10));
    c.reconcile(&mut cloud, key).unwrap();
    assert!(c.reserve(&mut cloud, next.clone()).is_err());
    next.claim_before = 220;
    next.export_before = 280;
    next.expires = 300;
    assert!(
        c.reserve(
            &mut cloud,
            Plan {
                epoch: 3,
                ..next.clone()
            }
        )
        .is_err()
    );
    let new_key = c.reserve(&mut cloud, next).unwrap();
    assert_ne!(new_key, *key);
    assert!(c.claim(&mut cloud, &a, "ada").is_err());
    assert!(c.export(&mut cloud, key, "ada", &digest, PAYLOAD).is_err());
    assert_eq!(cloud.deletes, 1);
}

#[test]
fn profile_price_and_generation_changes_fail_closed() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    assert!(Controller::open(cloud.root.path(), &c.ledger().id).is_err());
    cloud.account = "other";
    assert!(c.reserve(&mut cloud, plan()).is_err());
    cloud.account = "account-1";
    cloud.quote = 50;
    assert!(c.reserve(&mut cloud, plan()).is_err());
    assert_eq!(cloud.creates, 0);
    cloud.quote = 40;
    let a = cloud.ready(&mut c);
    let key = &a.operation;
    assert!(
        c.reserve(
            &mut cloud,
            Plan {
                digest: "b".repeat(64),
                ..plan()
            }
        )
        .is_err()
    );
    cloud.quote = 50;
    assert!(c.claim(&mut cloud, &a, "ada").is_err());
    c.cancel(key).unwrap();
    cloud.observed = Inventory::Present(Allocation {
        generation: "new".into(),
        ..a.clone()
    });
    assert!(c.reconcile(&mut cloud, key).is_err());
    let mut c = cloud.reopen(c);
    cloud.observed = Inventory::Unknown;
    assert!(c.reconcile(&mut cloud, key).is_err());
    let (ledger, conflicts) = inspect(cloud.root.path()).unwrap();
    assert_eq!(
        conflicts[key],
        InventoryConflict::Replaced {
            resource: "vm".into(),
            generation: "new".into()
        }
    );
    assert_eq!(ledger.leases[key].allocation.as_ref(), Some(&a));
    assert_eq!(c.ledger().leases[key].phase, Phase::Quarantined);
    assert_eq!(cloud.deletes, 0);
    assert_eq!(c.ledger().committed_microusd(), 40);
    drop(c);
    assert!(Controller::open(cloud.root.path(), "0").is_err());
}

#[test]
fn a_lost_claim_reply_never_grants_a_second_dispatch() {
    let mut cloud = Cloud::new();
    if let Some(dir) = std::env::var_os("KAJI_LEASE_TEST_CRASH") {
        let dir = Path::new(&dir);
        let ledger = show(dir).unwrap();
        let mut c = Controller::open(dir, &ledger.id).unwrap();
        c.clock = || Ok(100);
        let a = ledger.leases[&ledger.key(&plan())]
            .allocation
            .clone()
            .unwrap();
        cloud.observed = Inventory::Present(a.clone());
        c.claim(&mut cloud, &a, "ada").unwrap();
        panic!("the process continued past its claim");
    }

    let mut c = cloud.start();
    let a = cloud.ready(&mut c);
    let id = c.ledger().id.clone();
    drop(c);
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "fix::lease::tests::a_lost_claim_reply_never_grants_a_second_dispatch",
        ])
        .env_clear()
        .env("TMPDIR", cloud.root.path())
        .env("KAJI_LEASE_TEST_CRASH", cloud.root.path())
        .env("KAJI_TEST_CUT", "after-4")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(71), "{out:?}");
    let mut c = Controller::open(cloud.root.path(), &id).unwrap();
    c.clock = || Ok(100);
    assert!(!c.claim(&mut cloud, &a, "ada").unwrap());
    assert_eq!(c.ledger().leases[&a.operation].phase, Phase::Claimed);
}

#[test]
fn contradictory_inventory_is_quarantined_across_restart() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    let allocation = cloud.ready(&mut c);
    let key = allocation.operation.clone();
    assert!(c.claim(&mut cloud, &allocation, "ada").unwrap());
    assert!(c.ledger().recovery().incomplete_exports.is_empty());
    cloud.confirm(&key, None);
    assert_eq!(
        c.reconcile(&mut cloud, &key).unwrap(),
        Phase::AwaitingInvoice
    );
    let missing = c.ledger().recovery().incomplete_exports;
    assert_eq!(missing, [key.as_str()]);
    cloud.observed = Inventory::Present(allocation);
    assert!(c.reconcile(&mut cloud, &key).is_err());
    let c = cloud.reopen(c);
    assert_eq!(c.ledger().leases[&key].phase, Phase::Quarantined);
    assert_eq!(
        inspect(cloud.root.path()).unwrap().1[&key],
        InventoryConflict::Reappeared
    );
    let report = c.ledger().recovery();
    assert_eq!(report.incomplete_exports, missing);
    assert_eq!(report.unconfirmed_resources, [key.as_str()]);
    assert!(report.awaiting_invoice.is_empty());
    assert_eq!(cloud.deletes, 0);
}

#[test]
fn every_unresolved_predecessor_fences_newer_dispatch_export_and_replacement() {
    for already_claimed in [false, true] {
        let mut cloud = Cloud::new();
        let mut c = cloud.start();
        let first = cloud.ready(&mut c);
        cloud.confirm(&first.operation, None);
        assert_eq!(
            c.reconcile(&mut cloud, &first.operation).unwrap(),
            Phase::AwaitingInvoice
        );

        cloud.quote = 10;
        let second = c
            .reserve(
                &mut cloud,
                Plan {
                    epoch: 2,
                    quote_microusd: 10,
                    ..plan()
                },
            )
            .unwrap();
        assert_eq!(c.reconcile(&mut cloud, &second).unwrap(), Phase::Ready);
        let current = c.ledger().leases[&second].allocation.clone().unwrap();
        if already_claimed {
            assert!(c.claim(&mut cloud, &current, "new").unwrap());
        }
        cloud.observed = Inventory::Present(first.clone());
        assert!(c.reconcile(&mut cloud, &first.operation).is_err());
        let mut c = cloud.reopen(c);
        cloud.observed = Inventory::Present(current.clone());
        if already_claimed {
            let hash = blake3::hash(PAYLOAD).to_hex();
            assert!(
                c.export(&mut cloud, &second, "new", &hash, PAYLOAD)
                    .is_err()
            );
        } else {
            assert!(c.claim(&mut cloud, &current, "new").is_err());
        }
        cloud.confirm(&second, Some(10));
        assert_eq!(c.reconcile(&mut cloud, &second).unwrap(), Phase::Settled);
        let third = Plan {
            epoch: 3,
            quote_microusd: 10,
            ..plan()
        };
        assert!(c.reserve(&mut cloud, third.clone()).is_err());
        assert_eq!(cloud.creates, 2);
        cloud.confirm(&first.operation, Some(40));
        assert_eq!(
            c.reconcile(&mut cloud, &first.operation).unwrap(),
            Phase::Settled
        );
        c.reserve(&mut cloud, third).unwrap();
    }
}

#[test]
fn late_invoices_block_new_dispatch_but_preserve_recovery() {
    for (invoice, claimed) in [(41, false), (40, false), (61, true), (u64::MAX, false)] {
        let mut cloud = Cloud::new();
        let mut c = cloud.start();
        let first = c.reserve(&mut cloud, plan()).unwrap();
        cloud.confirm(&first, None);
        assert_eq!(
            c.reconcile(&mut cloud, &first).unwrap(),
            Phase::AwaitingInvoice
        );
        cloud.quote = 20;
        let key = c
            .reserve(
                &mut cloud,
                Plan {
                    task: "other".into(),
                    quote_microusd: 20,
                    ..plan()
                },
            )
            .unwrap();
        assert_eq!(c.reconcile(&mut cloud, &key).unwrap(), Phase::Ready);
        let allocation = c.ledger().leases[&key].allocation.clone().unwrap();
        if claimed {
            assert!(c.claim(&mut cloud, &allocation, "ada").unwrap());
        }
        cloud.confirm(&first, Some(invoice));
        assert_eq!(c.reconcile(&mut cloud, &first).unwrap(), Phase::Settled);
        let mut c = cloud.reopen(c);
        assert_eq!(c.ledger().committed_microusd(), u128::from(invoice) + 20);
        cloud.observed = Inventory::Present(allocation.clone());
        let dispatch = c.claim(&mut cloud, &allocation, "ada");
        if invoice > 40 && !claimed {
            assert_eq!(dispatch.unwrap_err().to_string(), "lease budget exhausted");
            assert!(
                show(cloud.root.path()).unwrap().leases[&key]
                    .worker
                    .is_none()
            );
            c.cancel(&key).unwrap();
        } else {
            assert_eq!(dispatch.unwrap(), !claimed);
            let digest = blake3::hash(PAYLOAD).to_hex();
            c.export(&mut cloud, &key, "ada", &digest, PAYLOAD).unwrap();
        }
        assert_eq!(c.reconcile(&mut cloud, &key).unwrap(), Phase::Releasing);
        assert_eq!((cloud.creates, cloud.deletes), (2, 1));
        cloud.confirm(&key, Some(19));
        assert_eq!(c.reconcile(&mut cloud, &key).unwrap(), Phase::Settled);
        assert_eq!(c.ledger().committed_microusd(), u128::from(invoice) + 19);
    }
}

#[test]
fn quarantine_keeps_the_legacy_lease_and_excludes_untrusted_labels() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    let allocation = cloud.ready(&mut c);
    let key = &allocation.operation;
    let before = c.ledger().leases[key].clone();
    let (_, rows) = Store::inspect(cloud.root.path(), PROFILE).unwrap();
    assert_eq!(*rows.last().unwrap(), serde_json::to_vec(&before).unwrap());
    assert!(inspect(cloud.root.path()).unwrap().1.is_empty());

    cloud.observed = Inventory::Present(Allocation {
        resource: "untrusted\nvalue".repeat(256),
        ..allocation.clone()
    });
    assert!(c.reconcile(&mut cloud, key).is_err());
    let (_, rows) = Store::inspect(cloud.root.path(), PROFILE).unwrap();
    let row = rows.last().unwrap();
    assert!(!String::from_utf8_lossy(row).contains("untrusted"));
    // Older readers must still see the fence and the original allocation.
    let old: Lease = serde_json::from_slice(row).unwrap();
    assert_eq!(old.phase, Phase::Quarantined);
    assert_eq!(old.allocation, before.allocation);
    cloud.confirm(key, Some(7));
    assert_eq!(c.reconcile(&mut cloud, key).unwrap(), Phase::Settled);
    let (ledger, conflicts) = inspect(cloud.root.path()).unwrap();
    assert_eq!(ledger.leases[key].phase, Phase::Settled);
    assert_eq!(conflicts[key], InventoryConflict::InvalidLabel);
    assert_eq!(cloud.deletes, 0);
}

#[test]
fn local_export_recovers_on_both_sides_of_the_receipt_commit() {
    if let Some(dir) = std::env::var_os("KAJI_LEASE_LOCAL_CUT") {
        let dir = Path::new(&dir);
        let ledger = show(dir).unwrap();
        let allocation = ledger.leases[&ledger.key(&plan())]
            .allocation
            .clone()
            .unwrap();
        let mut cloud = Cloud::new();
        cloud.observed = Inventory::Present(allocation.clone());
        let mut c = Controller::open(dir, &ledger.id).unwrap();
        c.clock = || Ok(100);
        let digest = blake3::hash(PAYLOAD).to_hex();
        c.export_local(&mut cloud, &allocation.operation, "ada", &digest, PAYLOAD)
            .unwrap();
        panic!("the process continued past its export receipt");
    }

    for cut in ["before-5", "after-5"] {
        let mut cloud = Cloud::new();
        let mut c = cloud.start();
        let allocation = cloud.ready(&mut c);
        let key = &allocation.operation;
        assert!(c.claim(&mut cloud, &allocation, "ada").unwrap());
        let id = c.ledger().id.clone();
        let digest = blake3::hash(PAYLOAD).to_hex();
        drop(c);

        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "fix::lease::tests::local_export_recovers_on_both_sides_of_the_receipt_commit",
            ])
            .env_clear()
            .env("KAJI_LEASE_LOCAL_CUT", cloud.root.path())
            .env("KAJI_TEST_CUT", cut)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(71), "{cut}: {out:?}");

        let mut c = Controller::open(cloud.root.path(), &id).unwrap();
        c.clock = || Ok(100);
        let before = Store::inspect(cloud.root.path(), PROFILE).unwrap().1;
        let lease = &c.ledger().leases[key];
        if cut == "before-5" {
            assert_eq!(before.len(), 4);
            assert_eq!(lease.phase, Phase::Claimed);
            assert!(lease.exported.is_none());
            assert!(c.local_artifact(key).is_err());
        } else {
            assert_eq!(before.len(), 5);
            assert_eq!(lease.phase, Phase::Releasing);
            assert_eq!(lease.exported.as_deref(), Some(digest.as_str()));
            assert_eq!(c.local_artifact(key).unwrap(), PAYLOAD);
        }

        c.export_local(&mut cloud, key, "ada", &digest, PAYLOAD)
            .unwrap();
        assert_eq!(c.ledger().leases[key].phase, Phase::Releasing);
        assert_eq!(
            c.ledger().leases[key].exported.as_deref(),
            Some(digest.as_str())
        );
        assert_eq!(c.local_artifact(key).unwrap(), PAYLOAD);
        let after = Store::inspect(cloud.root.path(), PROFILE).unwrap().1;
        assert_eq!(after.len(), 5);
        assert_eq!(&after[..before.len()], before);
        c.export_local(&mut cloud, key, "ada", &digest, PAYLOAD)
            .unwrap();
        assert_eq!(Store::inspect(cloud.root.path(), PROFILE).unwrap().1, after);
        assert_eq!(cloud.deletes, 0);
        assert_eq!(c.reconcile(&mut cloud, key).unwrap(), Phase::Releasing);
        assert_eq!(cloud.deletes, 1);
    }
}

#[test]
fn local_export_does_not_acknowledge_a_file_changed_during_inventory() {
    for change in [
        LocalChange::Remove,
        LocalChange::Replace,
        LocalChange::Rewrite,
    ] {
        let mut cloud = Cloud::new();
        let mut c = cloud.start();
        let allocation = cloud.ready(&mut c);
        let key = &allocation.operation;
        assert!(c.claim(&mut cloud, &allocation, "ada").unwrap());
        let digest = blake3::hash(PAYLOAD).to_hex();
        cloud.change_local_on_inventory = Some(change);
        assert!(
            c.export_local(&mut cloud, key, "ada", &digest, PAYLOAD)
                .is_err(),
            "{change:?}"
        );
        assert!(cloud.change_local_on_inventory.is_none());
        let path = cloud.root.path().join(artifact::name(key));
        match change {
            LocalChange::Remove => assert!(!path.exists()),
            LocalChange::Replace => assert_eq!(std::fs::read(path).unwrap(), PAYLOAD),
            LocalChange::Rewrite => {
                assert_eq!(std::fs::read(&path).unwrap(), [0; PAYLOAD.len()]);
                // Restore the original contents before an identical retry.
                std::fs::write(path, PAYLOAD).unwrap();
            }
        }
        assert_eq!(c.ledger().leases[key].phase, Phase::Claimed);
        assert!(c.ledger().leases[key].exported.is_none());
        assert!(c.local_artifact(key).is_err());
        assert_eq!((cloud.creates, cloud.deletes), (1, 0));

        let mut c = cloud.reopen(c);
        assert_eq!(c.ledger().leases[key].phase, Phase::Claimed);
        assert_eq!(
            c.ledger().leases[key].allocation.as_ref(),
            Some(&allocation)
        );
        assert!(c.ledger().leases[key].exported.is_none());
        assert!(c.local_artifact(key).is_err());
        c.export_local(&mut cloud, key, "ada", &digest, PAYLOAD)
            .unwrap();
        assert_eq!(c.ledger().leases[key].phase, Phase::Releasing);
        assert_eq!(
            c.ledger().leases[key].exported.as_deref(),
            Some(digest.as_str())
        );
        assert_eq!(c.local_artifact(key).unwrap(), PAYLOAD);
        assert_eq!((cloud.creates, cloud.deletes), (1, 0));
    }
}

#[test]
fn local_artifacts_are_private_to_the_committed_operation() {
    use std::fs;
    use std::os::unix::fs::symlink;

    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    let a = cloud.ready(&mut c);
    let key = &a.operation;
    assert!(c.claim(&mut cloud, &a, "ada").unwrap());
    let digest = blake3::hash(PAYLOAD).to_hex();
    let foreign = Cloud::new();
    let other = foreign.start();
    assert!(
        c.export_local(&mut cloud, key, "bob", &digest, PAYLOAD)
            .is_err()
    );
    assert!(
        c.export_local(&mut cloud, key, "ada", &digest, &PAYLOAD[..3])
            .is_err()
    );
    let large = vec![0; crate::fix::MAX_PATCH + 1];
    let oversize = blake3::hash(&large).to_hex();
    assert!(
        c.export_local(&mut cloud, key, "ada", &oversize, &large)
            .is_err()
    );
    let path = cloud.root.path().join(artifact::name(key));
    c.clock = || Ok(180);
    assert!(
        c.export_local(&mut cloud, key, "ada", &digest, PAYLOAD)
            .is_err()
    );
    c.clock = || Ok(100);
    assert!(!path.exists());
    c.export_local(&mut cloud, key, "ada", &digest, PAYLOAD)
        .unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(c.local_artifact(key).unwrap(), PAYLOAD);
    assert!(other.local_artifact(key).is_err());
    assert!(c.local_artifact(&digest).is_err());
    assert!(
        !serde_json::to_string(c.ledger())
            .unwrap()
            .contains("verified job report")
    );

    let alias = cloud.root.path().join("alias");
    fs::hard_link(&path, &alias).unwrap();
    assert!(c.local_artifact(key).is_err());
    fs::remove_file(&path).unwrap();
    symlink(&alias, &path).unwrap();
    assert!(c.local_artifact(key).is_err());
    fs::remove_file(&path).unwrap();
    assert!(
        c.export_local(&mut cloud, key, "ada", &digest, PAYLOAD)
            .is_err()
    );
    fs::write(&path, b"corrupt").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(c.local_artifact(key).is_err());
    assert!(
        c.export_local(&mut cloud, key, "ada", &digest, PAYLOAD)
            .is_err()
    );
    assert_eq!(fs::read(path).unwrap(), b"corrupt");
}

#[test]
fn only_identical_local_bytes_can_finish_an_unacknowledged_export() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    let a = cloud.ready(&mut c);
    let key = &a.operation;
    assert!(c.claim(&mut cloud, &a, "ada").unwrap());
    let bytes = vec![0x81; crate::fix::MAX_PATCH];
    let digest = blake3::hash(&bytes).to_hex();
    cloud.unreachable = Some(key.clone());
    assert!(
        c.export_local(&mut cloud, key, "ada", &digest, &bytes)
            .is_err()
    );
    let mut c = cloud.reopen(c);
    assert!(c.local_artifact(key).is_err());
    cloud.unreachable = None;
    let changed = blake3::hash(PAYLOAD).to_hex();
    assert!(
        c.export_local(&mut cloud, key, "ada", &changed, PAYLOAD)
            .is_err()
    );
    assert!(c.local_artifact(key).is_err());
    c.export_local(&mut cloud, key, "ada", &digest, &bytes)
        .unwrap();
    cloud.confirm(key, Some(10));
    assert_eq!(c.reconcile(&mut cloud, key).unwrap(), Phase::Settled);
    assert_eq!(cloud.reopen(c).local_artifact(key).unwrap(), bytes);
}

#[test]
fn legacy_exports_stay_unknown_even_with_matching_local_bytes() {
    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    let allocation = cloud.ready(&mut c);
    let key = &allocation.operation;
    assert!(c.claim(&mut cloud, &allocation, "ada").unwrap());
    // Write a pre-destination receipt exactly as the original controller did.
    let mut old = c.get(key).unwrap();
    old.phase = Phase::Releasing;
    old.exported = Some(blake3::hash(PAYLOAD).to_hex().to_string());
    c.store
        .append(c.revision.unwrap(), &serde_json::to_vec(&old).unwrap())
        .unwrap();
    let c = cloud.reopen(c);
    assert_eq!(c.ledger().leases[key], old);
    let dir = cloud.root.path();
    assert_eq!(availability(dir).unwrap()[key], ExportStatus::Unknown);
    let path = dir.join(artifact::name(key));
    std::fs::write(&path, PAYLOAD).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(c.local_artifact(key).unwrap(), PAYLOAD);
    assert_eq!(availability(dir).unwrap()[key], ExportStatus::Unknown);

    // A later row cannot silently reclassify that receipt or change its digest.
    let (id, mut rows) = Store::inspect(dir, PROFILE).unwrap();
    let mut forged = serde_json::to_value(&old).unwrap();
    forged["destination"] = "local".into();
    rows.push(serde_json::to_vec(&forged).unwrap());
    assert!(replay(id, &rows).is_err());
    let digest = old.exported.as_mut().unwrap();
    let digit = if digest.starts_with('0') { "1" } else { "0" };
    digest.replace_range(..1, digit);
    *rows.last_mut().unwrap() = serde_json::to_vec(&old).unwrap();
    assert!(replay(id, &rows).is_err());
    old.exported = None;
    *rows.last_mut().unwrap() = serde_json::to_vec(&old).unwrap();
    assert!(replay(id, &rows).is_err());
}

#[test]
fn pinned_reader_uses_original_directory_and_rechecks_its_privacy() {
    use std::fs;

    let mut cloud = Cloud::new();
    let mut c = cloud.start();
    let allocation = cloud.ready(&mut c);
    let key = &allocation.operation;
    assert!(c.claim(&mut cloud, &allocation, "ada").unwrap());
    let digest = blake3::hash(PAYLOAD).to_hex();
    c.export_local(&mut cloud, key, "ada", &digest, PAYLOAD)
        .unwrap();
    drop(c);

    let (id, rows, root) = Store::inspect_pinned(cloud.root.path(), PROFILE).unwrap();
    let snapshot = replay(id, &rows).unwrap();
    let receipt = snapshot.ledger.leases[key].exported.as_deref().unwrap();
    assert_eq!(receipt, digest.as_str());
    let slot = artifact::name(key);
    let parent = tempfile::tempdir().unwrap();
    let moved = parent.path().join("original");
    fs::rename(cloud.root.path(), &moved).unwrap();
    fs::create_dir(cloud.root.path()).unwrap();
    fs::set_permissions(cloud.root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let replacement = cloud.root.path().join(&slot);
    fs::write(&replacement, b"replacement contents").unwrap();
    fs::set_permissions(replacement, fs::Permissions::from_mode(0o600)).unwrap();

    let pin = crate::confined::resolve(&root, &slot, rustix::fs::OFlags::PATH).unwrap();
    assert_eq!(
        artifact::read(&root, &slot, receipt, &pin).unwrap(),
        PAYLOAD
    );
    fs::set_permissions(&moved, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(artifact::read(&root, &slot, receipt, &pin).is_err());
}

#[test]
fn availability_reports_only_acknowledged_exports_without_changing_recovery() {
    use std::{collections::BTreeMap, fs};

    fn claim(cloud: &mut Cloud, c: &mut Controller, task: &str) -> Allocation {
        let key = c
            .reserve(
                cloud,
                Plan {
                    task: task.into(),
                    quote_microusd: 20,
                    ..plan()
                },
            )
            .unwrap();
        assert_eq!(c.reconcile(cloud, &key).unwrap(), Phase::Ready);
        let allocation = c.ledger().leases[&key].allocation.clone().unwrap();
        assert!(c.claim(cloud, &allocation, "ada").unwrap());
        allocation
    }

    fn view(c: &Controller, dir: &Path) -> BTreeMap<String, ExportStatus> {
        let rows = Store::inspect(dir, PROFILE).unwrap().1;
        let ledger = serde_json::to_value(c.ledger()).unwrap();
        let recovery = serde_json::to_value(c.ledger().recovery()).unwrap();
        let result = availability(dir).unwrap();
        assert_eq!(Store::inspect(dir, PROFILE).unwrap().1, rows);
        assert_eq!(serde_json::to_value(c.ledger()).unwrap(), ledger);
        assert_eq!(
            serde_json::to_value(c.ledger().recovery()).unwrap(),
            recovery
        );
        assert!(!format!("{result:?}").contains("verified job report"));
        result
    }

    let mut cloud = Cloud::new();
    cloud.quote = 20;
    let mut c = cloud.start();
    let local = claim(&mut cloud, &mut c, "local");
    let digest = blake3::hash(PAYLOAD).to_hex();
    assert!(view(&c, cloud.root.path()).is_empty());
    c.export_local(&mut cloud, &local.operation, "ada", &digest, PAYLOAD)
        .unwrap();
    let rows = Store::inspect(cloud.root.path(), PROFILE).unwrap().1;
    let old: Lease = serde_json::from_slice(rows.last().unwrap()).unwrap();
    assert_eq!(old, c.ledger().leases[&local.operation]);
    let external = claim(&mut cloud, &mut c, "external");
    c.export(&mut cloud, &external.operation, "ada", &digest, PAYLOAD)
        .unwrap();

    let pending = claim(&mut cloud, &mut c, "pending");
    cloud.unreachable = Some(pending.operation.clone());
    assert!(
        c.export_local(&mut cloud, &pending.operation, "ada", &digest, PAYLOAD)
            .is_err()
    );
    cloud.unreachable = None;
    assert!(
        cloud
            .root
            .path()
            .join(artifact::name(&pending.operation))
            .exists()
    );
    assert!(c.ledger().leases[&pending.operation].exported.is_none());

    let mut expected = BTreeMap::from([
        (local.operation.clone(), ExportStatus::VerifiedLocal),
        (external.operation.clone(), ExportStatus::External),
    ]);
    assert_eq!(view(&c, cloud.root.path()), expected);
    let mut c = cloud.reopen(c);
    assert_eq!(view(&c, cloud.root.path()), expected);
    for key in [&local.operation, &external.operation] {
        cloud.confirm(key, Some(10));
        assert_eq!(c.reconcile(&mut cloud, key).unwrap(), Phase::Settled);
        assert_eq!(
            c.ledger().leases[key].exported.as_deref(),
            Some(digest.as_str())
        );
    }
    assert_eq!(view(&c, cloud.root.path()), expected);

    let path = cloud.root.path().join(artifact::name(&local.operation));
    fs::remove_file(&path).unwrap();
    expected.insert(local.operation.clone(), ExportStatus::UnavailableLocal);
    assert_eq!(view(&c, cloud.root.path()), expected);
    let c = cloud.reopen(c);
    assert_eq!(view(&c, cloud.root.path()), expected);
    fs::write(&path, b"corrupt").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(view(&c, cloud.root.path()), expected);
    fs::write(&path, PAYLOAD).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(view(&c, cloud.root.path()), expected);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    expected.insert(local.operation, ExportStatus::VerifiedLocal);
    assert_eq!(view(&c, cloud.root.path()), expected);
}
