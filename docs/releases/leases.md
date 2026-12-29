# Supervise disposable verification workers

The Linux `fix` feature exposes `kaji_runtime::fix::lease`. A trusted Rust
host supplies a provider adapter, authenticates workers and chooses where
to store each result. Keep the controller on a separate, persistent machine. The
[SSH review](remote.md) and [local job](job.md) commands use existing hosts
and never enroll them for deletion.

## Establish a budget

Use `Controller::create(dir, profile, budget_microusd)` once. Use a private
directory outside the checkout and save `controller.ledger().id` with the
supervisor's configuration. Reopen with `Controller::open(dir, &id)`.
`lease::show(dir)` reads the last durable state without a provider. Run `kaji job leases DIR` for a read-only JSON summary. The
`committed_microusd` decimal string sums all holds and final invoices.
The `recovery` report groups operation keys by missing evidence. Keys in
`unconfirmed_resources` still need authoritative confirmation of absence.
Keys in `awaiting_invoice` are absent but retain the quote reservation.
`incomplete_exports` lists claimed attempts that closed without acknowledging
an artifact. Quarantine or a final invoice does not clear that warning.
The `inventory_conflicts` map preserves the first recorded reason for
quarantining each operation, even after a final invoice. A replacement
under the same operation, plan and expiry includes the observed resource
and generation if both labels are valid. Other mismatches retain only the
reason. The original allocation remains the only identity eligible for
verified deletion. Earlier journals may have a quarantine without a reason.

Rust hosts can read the same ledger and conflict map together with
`lease::inspect(dir)`. The existing `lease::show(dir)` still returns
the ledger alone. Reading either view never polls a provider or advances
a deadline.

A writer holds the directory lock for its lifetime. Run provider calls on a blocking
thread and impose timeouts in the adapter. After an unconfirmed journal
write, drop the controller and reopen it before continuing.

All attempts in a ledger share one ceiling, in millionths of a US dollar.
The ledger admits up to 32 attempts. `committed_microusd()` adds outstanding
quote reservations and final invoices. A quote must bound the entire
allocation, including dependent resources, transfers and teardown. A final
invoice that pushes the total above the ceiling blocks new reservations
and worker dispatches, including claims on previously reserved slots.
The quote is counted once. A total exactly at the ceiling permits a claim.
A retry of an existing claim still returns `Ok(false)`. Export, cancellation
and cleanup remain available for existing work under their usual rules.
Do not start a fresh ledger to bypass a hold.

## Submit and recover

1. Obtain operator approval for a `Plan`. Use a 64-character lowercase hex
   digest covering the exact profile, image, region, recipe, grants and
   inputs. Start each task at epoch 1. Set strictly increasing Unix deadlines
   for claim, export and independent provider expiry. Leave time for teardown.
2. Call `reserve(&mut provider, plan)`. It checks the current quote, commits
   the hold and creation key, then calls the adapter once. Repeating the same
   plan recovers the original key. A lost reply, including a crash before the
   send, requires inventory reconciliation. Never issue a second create to
   resolve an unknown outcome.
3. Drive `reconcile(&mut provider, &key)` after restart and periodically
   with bounded backoff through final billing. Use `reconcile_all(&mut provider)`
   to visit every unsettled operation once, starting with unconfirmed
   resources. Inspect each result by operation key. A failed inventory call
   for one key leaves its hold intact and the pass continues. If the outer
   call fails, check the profile and reopen the writer before retrying. A
   pass can already have committed some results. Check the deadlines even when
   the worker disconnects. Kaji starts no polling service.
4. At `Ready`, authenticate the worker, verify its staged inputs and call
   `claim(&mut provider, &allocation, worker_id)`. Dispatch only on
   `Ok(true)`. The `Claimed` phase confirms assignment. A duplicate claim
   returns `Ok(false)`. Recover by the original key after a lost reply. If dispatch is uncertain,
   reconcile the worker before taking another action.
5. Verify the job, input and provenance in the returned manifest. Choose
   [one local file](#keep-one-local-artifact) or persist the artifact in
   your own store. For your own store, call
   `export(&mut provider, &key, worker_id, digest, bytes)` with the expected
   BLAKE3 digest and the bytes read back from storage. The journal records
   the verified digest. A partial or late upload cannot complete the job.
   Both routes retain the [patch approval](fix.md) requirements.

If an allocation reappears while its invoice is pending, the supervisor
quarantines the attempt. That blocks new placements, worker claims and
artifact admission for later attempts of the same task, including after
restart. Reconcile every earlier allocation before continuing.

## Keep one local artifact

Use `controller.export_local(&mut provider, &key, worker_id, digest, bytes)`
for one nonempty result up to `fix::MAX_PATCH` (256 KiB). Pass the expected
BLAKE3 digest from the checked manifest. Use a private ledger per project.
This route needs a local Linux filesystem that supports unnamed temporary
files, hard links and directory sync, plus access to `/proc/self/fd`.

Kaji syncs the bytes before linking the file into the locked ledger directory.
It never replaces an existing file. It syncs the directory and holds the
file open through the receipt commit. Before and after checking provider
inventory, Kaji verifies the bytes and checks that the same private file
still occupies the slot. Removal, replacement or a digest mismatch during
inventory blocks acknowledgment. Kaji checks the export deadline again
before committing the digest. The lease then enters `Releasing`.
Continue reconciliation through billing.

After a lost reply, reopen the same ledger. Call `controller.local_artifact(&key)`
to verify and read the bytes. A digest alone cannot select an artifact.
The journal and `kaji job leases` omit the contents. If the receipt is
missing and the lease is still eligible, repeat the local export with the
same bytes. A conflicting file blocks the retry. A missing or damaged file
after acknowledgment requires operator recovery.

Reserve the `.kaji-export-` prefix inside the private ledger. Keep other
writers out. Holding the file open cannot prevent a separate process from
changing its name or contents after the final check. A crash
between publication and commit can leave a complete file without a receipt.
Keep the ledger and its files together, including after settlement. At most
32 attempts can publish one file each, or 8 MiB of payloads per ledger.
There is no automatic collection, replication or recovery of lost files.

## Check local availability

Run `kaji job leases DIR --availability` before relying on an exported
result. Rust hosts can call `lease::availability(dir)`. Both return a map
keyed by operation. Only acknowledged exports appear, including settled
attempts. A file left by an interrupted publication has no entry.

| Status | Meaning |
| --- | --- |
| `verified_local` | Kaji read the private file and verified its digest against the receipt. |
| `unavailable_local` | The receipt names local storage but the file is missing, unsafe, unreadable or fails verification. Recover it before use. |
| `external` | The supervisor acknowledged an external store. Check availability there. |
| `unknown` | The receipt predates storage tracking. Consult the original supervisor records. |

The command reads one ledger snapshot, then checks each local file.
It never contacts a provider, returns artifact contents or changes a
receipt. A successful command can report unavailable files. A verified
file can change after the check. Read it with `local_artifact` when
you need the bytes. The ordinary `kaji job leases DIR` report still
describes recorded receipts and cleanup obligations.

## Cleanup and provider obligations

`cancel(&key)` fences the attempt. Cancellation, verified export or a missed
deadline enters `Releasing`. Keep reconciling even when creation never
replied. An unexported task can start its next epoch only after confirmed
removal. An exported task cannot be resubmitted under the same name.

- Bind each profile to one provider account and immutable policy. Use
  1–128 ASCII letters, digits, dots, hyphens or underscores for profile,
  task, worker, resource and generation labels. Keep secrets in the adapter.
- `Provider::quote` resolves the live terms. Reject a missing hard expiry.
  `create` must enforce those exact terms and the original operation key.
  The provider must terminate the job independently if the supervisor dies.
- `inventory` must verify ownership of the complete disposable group.
  An empty, eventually consistent listing means `Unknown`. A different
  generation or plan quarantines the lease. Investigate before cancelling
  it. Never delete an unrecognized resource based on a name or tag.
- `delete` must recheck the generation and ownership atomically and tolerate
  retries. Even a successful delete leaves the hold open. Report `Absent`
  only when creation is terminal and every owned resource, including volumes
  and addresses, is confirmed gone. Without a final invoice, the phase stays
  `AwaitingInvoice`. Only a final bill moves it to `Settled`.

The [offline tests](../../packages/kaji-runtime/src/fix/lease/tests.rs)
exercise a simulated provider and real SQLite recovery. A live adapter still
needs the [disposable canary](../planning/environments.md#delivery-gates)
in an authorized test account.
