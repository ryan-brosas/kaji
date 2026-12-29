# Storage, persistence and synchronization

[Planning index](README.md) · [Session continuity](continuity.md) · [Hub](hub.md) · [Replay](observability.md) · [Crash fixture](examples/storage_test.py) · [Daemon protocol](daemon.md) · [Core harness](harness.md) · [Unified guest VM](unified-vm.md)

**One project has one authoritative writer. A session can have many readers and move between workers.** Start with SQLite on durable local storage and an adjacent immutable artifact store. A paired phone follows a filtered feed. A VPS can run an actor without owning the project database. A disposable machine can disappear after its results have been verified elsewhere.

This is a proposal for the Rust runtime. The standalone SQLite exercise at the end tests a subset of the contract.

## What survives when I close my laptop?

| Arrangement | Durable copy | What continues |
|---|---|---|
| Local only | User-owned directory outside the checkout | Resume committed work on that machine. A sleeping laptop stops local scheduling. No upload by default |
| Laptop with a backup | Local authority plus the latest verified backup | Recovery up to the backup cursor. A backup cannot schedule work |
| Always-on Hub | Resident supervisor with persistent disk and verified artifact storage | Phone and terminal can reconnect independently. Remote jobs survive only if their dependencies are also available |
| Enrolled VPS worker | Leased attempt, bounded report spool and temporary workspace | Report accepted work to the supervisor. Retain unacknowledged results until receipt or the declared expiry |
| Disposable box | Reconstructible inputs and scratch | Export required deltas, logs and results before release. A provider success status alone cannot establish recoverability |

For everyday use, put the authority on an always-on machine once remote continuity matters. Keep a local-only project local until its owner explicitly promotes it. Follow the [first promotion protocol](continuity.md) to fence the old scheduler across restarts. Never operate two writable copies of a restored project.

## Walk through a move

1. Lead on the laptop has a session leaf L7. The Hub has committed project cursor 184. Builder on a VPS receives a task for base B, owner epoch 4 and lease 11. The user closes the laptop. The Hub keeps scheduling because B and the task inputs were already verified there.
2. Builder produces patch P1. The worker journals a report ID locally, uploads the bytes and waits for the authority to verify them. The supervisor commits the artifact reference, task outcome, event 185 and notification together. If the reply is lost, the same report ID retrieves the original receipt.
3. A clean box verifies P1. Its evidence references exactly B and P1. A phone returning after a disconnect requests changes since its opaque cursor. It sees the result summary and retrieves the diff only on authorized expansion.
4. The user moves Builder to a fresh VPS. Stage a checkpoint at a safe session boundary, verify required artifacts at the destination, then change ownership to epoch 5. Messages accepted during staging remain ordered in the inbox. A late epoch-4 report cannot overwrite the new head.
5. If the box disappears before its only copy of a required log reaches durable storage, show incomplete evidence. Recompute a safe check under a new attempt when authorized. An external write without a receipt needs reconciliation first.

Show three distinct facts in the UI. **Saved** means the authority committed the change. **Ready to move** means the named destination has access to every required input. **Backed up** names the last independently verified recovery point. Show age, cursor and missing dependencies for each.

## Rust storage boundaries

Use one writer behind a bounded Tokio request channel. The SQLite reference design uses a dedicated thread owning a synchronous `rusqlite` connection. The [native Turso plan](turso.md) evaluates an async Rust writer against the same recovery contract and uses an optional cloud directory for users and projects. Keep transactions short. Do not run network calls, model inference, guest code or large artifact copies while holding the write lock. Give readers short snapshot transactions and page through results. Reserve capacity for stop, ownership and effect receipts before admitting more work.

```text
terminal / Hub ── authenticated command ──► project supervisor
worker spool ──── leased report ─────────►   │
                                              ├─ writer → SQLite + durable outbox
verified upload ── immutable object store ◄────┘                │
                                              scoped snapshots + changes
                                                               ↓
                                      clients / projections / worker inboxes
```

Start with a separate directory per project, keyed by an opaque ID. Store `state.sqlite3` and its SQLite-managed companions on a local filesystem with supported locking and flush semantics. Use WAL mode, `synchronous=FULL`, foreign keys on every connection and bounded busy waits. Monitor WAL growth, checkpoint lag, free disk and the oldest reader. Do not put an open SQLite database on a shared drive or sync its files between machines.

| Interface | Rust responsibility |
|---|---|
| `ProjectStore` | Accept typed commands, expected revisions and idempotency keys. Return a committed receipt or typed conflict |
| `HistoryReader` | Read a consistent snapshot, branch ancestry, events by cursor and pending work. Enforce current read scope |
| `ArtifactStore` | Stage, verify, publish, open, pin and retire immutable objects. Local files first, optional object storage behind the same contract |
| `ReplicaFeed` | Issue scoped snapshots and resumable pages. Own cursor generation, filtering, tombstones and retention floors |
| `RecoveryCoordinator` | Validate checkpoints, fence writers and reconcile outstanding effects before enabling scheduling |

Keep domain operations such as `claim_task` and `commit_tool_result` above the backend. Avoid exposing arbitrary table writes to components. Run one conformance suite against memory and SQLite, with additional restart tests for durable backends. Consider PostgreSQL only when measured write contention, concurrent projects or availability goals warrant a server. Preserve one ordered commit authority per project during that change.

## Local question branches

The [opt-in session](../releases/inspect.md#branch-from-an-answer) uses a
single writer and one ordered feed. Each new branch records the selected
answer cursor and checks the latest session revision. Its turn ID identifies
the new child. The [reducer](../../packages/kaji-runtime/src/journal/branch.rs)
walks only parent questions and applied steering. The [checkpoint tests](../../packages/kaji-runtime/src/journal/writer.rs)
recover links and receipts without copying a parent reservation.
Independent writers and branch-specific access controls remain open.

## Logical schema

The authority stores the following records. Names are illustrative. Scope every primary key, foreign key and uniqueness constraint to the project even if the first deployment uses one file per project.

| Tables | Key and invariant |
|---|---|
| `projects`, `sessions`, `branches` | Project incarnation and committed head. Sessions have stable IDs. Branches point to a selected entry and revision. Advance only against the expected leaf |
| `entries` | Immutable entry ID, session, parent, kind, visible payload reference and creation sequence. A fork references an existing ancestor and obtains its own head |
| `events` | Unique project sequence and event ID, schema version, entity ID and revision, causation links, sanitized facts and payload references. Append in the same transaction as the transition |
| `commands`, `reports` | For [interactive commands](session-admission.md), use caller, session and command ID within the project incarnation. For reports use enrolled worker instance plus report ID. Store request digest, receipt and committed sequence range |
| `actors`, `mailbox`, `deliveries` | Actor revision, active session and branch, template revision, owner epoch, wake policy, next wake time, mailbox sequence and delivery IDs |
| `runs`, `steps`, `tasks`, `attempts` | Pinned graph version, dependencies, board task revision, input snapshot, lease, placement, deadline and provider locator. Steps reference board tasks |
| `turns`, `calls`, `effects` | Provider attempt, stable invocation and nested call index, normalized input reference, effect ID, reservation, uncertainty and result receipt |
| `decisions`, `reservations` | Frozen intent, policy revision, approver, expiry, consumption and budget accounting. Consuming one approval and reserving its effect are atomic |
| `objects`, `artifact_refs`, `pins` | Immutable byte identity and size, logical artifact, origin, sensitivity, retention, readiness and current references. Keep authorization per logical reference |
| `checkpoints`, `moves` | Frozen cursor, workspace manifest, component versions, required objects, transfer status, source and target epochs |
| `outbox`, `subscriptions` | Reliable notification or effect delivery, target, next attempt and acknowledgement. Cursor for each durable consumer |
| `projections`, `index_progress` | Rebuildable timeline, search, summaries and last processed sequence. Never consult a lagging index for permission or admission |

Index event scans by project and sequence, ancestry by entry ID, mail by recipient and position, open work by status and due time, and artifact references in both directions. Test planner behavior with long histories and many sleeping actors. Keep large binaries outside hot rows.

The journal records accepted transitions. The current entity tables enforce transactional invariants and support fast reads. Update both through one writer. Require replay from a verified checkpoint plus retained transitions to reproduce the corresponding domain state. If a consistency check disagrees, pause admissions and diagnose the mismatch. Never rebuild active grants from a stale search index.

### Commit one result

```text
prepare and verify required objects outside the transaction
BEGIN IMMEDIATE
  authenticate scope and validate current role against authoritative state
  look up (caller, command_id)
    same request → return authorized receipt, no new mutation
    different request → reject ID reuse
  check head, owner epoch, task lease, policy and required object pins
  allocate the next contiguous project sequence range
  append entries and events, update entity revisions and references
  insert receipt, mandatory audit facts and durable outbox rows
COMMIT
return receipt, wake consumers
```

Authenticate the channel before admission. A retried command may return its historical receipt only if the caller can still read it. Check the existing receipt before stale-write checks so a lost reply after a successful commit does not create a false conflict. Retain IDs through the supported retry window. Once an old namespace expires, reject stale retries and require reconciliation. Preserve unresolved effect identities beyond ordinary retention.

Use unique constraints and compare-and-swap updates inside the transaction. A zero-row update is a conflict. A failed commit emits no success response. If the commit outcome itself is uncertain, reopen and query the receipt before retrying. Outbox delivery is at least once. Receivers record deduplication and the local change atomically before acknowledging. External effects still require [reservation and reconciliation](security.md#approval-protocol).

## Persist useful agent state

- **Conversation.** Store normalized messages, content blocks, tool-call/result pairs, selected branch and provenance. Order a branch by parent links. A project sequence includes unrelated sessions. Preserve the fork point and never append another branch's later entries to the current prompt.
- **Turn.** Persist accepted user input, steering and follow-up delivery, chosen model, catalog revision, context source IDs, budget and next action. Treat streaming deltas as replaceable progress. Mark interrupted output explicitly. A partial argument stream cannot become an executable call on restart.
- **Program.** Persist a call's issue index and completion order separately. Commit the normalized result before releasing it to the guest. Replay only when the engine, program, bindings, deterministic inputs and prior request sequence match. Stop on divergence. An unresolved non-repeatable effect prevents automatic continuation.
- **Actor.** Persist mailbox position, deduplicated message IDs, wake condition, cancellation and active attempt. Rehydrate services from the pinned profile. A sleeping actor needs a durable timer and inbox, not an idle runtime thread. Atomically transfer an admitted message into the turn queue before advancing its delivery cursor.
- **Workflow.** Restore the exact graph and task revisions, pending edges, accepted evidence and spent reservations. Recompute ready work from committed facts. Claim through a fresh lease check. A completed sibling never needs to run again just because its coordinator restarted.
- **Memory.** Store summaries with source ranges, model and prompt revision, audience and validity. Keep compaction separate from deletion. Invalidate derived summaries, search and embeddings on purge or access change. See [context engineering](context.md).

Never serialize open sockets, live Rust futures, process handles, raw credentials or private provider reasoning into the checkpoint. Resolve secrets locally from authorized references. A remote process needs a stable locator and provider status check. An incompatible component version blocks resume until a supported migration or explicit fork.

## Sync protocol

Separate ordinary client catch-up, worker report delivery and transfer of write authority. Only the last can create a new scheduler.

| Exchange | Required behavior |
|---|---|
| `Open(scope, cursor?)` | Authenticate and negotiate schema. Return an authorized snapshot at a consistent high-water mark H or resume an existing cursor |
| `Changes(cursor, limit)` | Read a bounded page after the last committed position. Return an opaque continuation scoped to project incarnation, audience, filter and policy generation |
| `Ack(subscription, cursor)` | Persist only after the consumer has applied the page and its cursor together. Repeating a page is safe |
| `Submit(command, expected_revision)` | Deduplicate under the caller ID and reject conflicting revisions. A client draft never becomes an accepted command merely by reconnecting |
| `Report(instance, report_id, attempt, lease)` | Check the current assignment, verify evidence, commit and return the same receipt on replay. Record stale reports separately from accepted task outcomes |
| `Fetch(artifact, range)` | Authorize the specific reference, fetch missing ranges and verify the final size and digest before marking complete |

Create the snapshot and H from the same database view. Stream changes strictly after H. A large snapshot can be materialized as an immutable export so a slow phone does not hold a reader open. Clients apply a full page in one local transaction. A crash before that commit causes redelivery. A crash after commit and before acknowledgment returns the saved cursor.

A full internal journal reader treats a sequence gap as an error. A scoped feed can skip hidden events and must never expose private activity counts. Bind its continuation to the last scanned position, including pages with no visible records. Invalidate cursors on access changes, restore to another incarnation or expiry below the retained history floor. Replace the old projection with a fresh authorized snapshot. Keep unsent drafts separately and never auto-submit a queued approval.

Use authenticated HTTPS for snapshots and pages. The [Hub stream](hub.md) can notify clients that newer data is ready. A dropped live notification cannot lose a committed event. Phones should default to a small private cache of permitted summaries and fetch artifacts on demand. Workers persist outbound reports in a bounded spool with retry backoff. On saturation stop accepting more durable work and expose the backlog.

**Conflict policy.** Append independent messages using distinct IDs and let the supervisor order accepted inputs. Require expected revisions for assignments, approval decisions, branch changes and edits. On conflict show the current state and let the caller rebase or fork. Avoid last-write-wins on ownership, financial reservations and file changes. Offline edits belong to a new local branch until explicitly reconciled.

## Artifact lifecycle

Use project-scoped content addressing for immutable bytes. Keep a logical artifact ID for every source, owner and access policy. The same bytes may back a patch and an attachment with different audiences. A digest alone never authorizes a download. Avoid cross-project deduplication and existence probes.

1. **Stage.** Create a short-lived upload reservation with expected size, content type, project and quota. Stream into private temporary storage while computing the digest. Large files may use resumable parts with a verified final manifest.
2. **Publish bytes.** Validate length and digest. On local storage flush the file, publish atomically on the same filesystem and flush the directory where supported. On object storage require completed immutable upload and verification. Never mark a multipart upload readable while incomplete.
3. **Commit references.** Hold a publication pin through the database transaction. Mark the object ready, attach its logical references, append the result and release the staging pin atomically. A crash between byte publication and the database commit can leave an orphan. Prefer that recoverable leak over a committed result naming missing bytes.
4. **Transfer.** Compare required digests at the destination, send only missing objects and verify there. Pin required inputs through handoff. Keep optional previews separate. Missing optional logs degrade inspection. Missing required files block a runnable checkpoint.
5. **Collect.** Mark reachable objects from retained branches, evidence, checkpoints, outstanding transfers, backups and legal retention holds. Expire abandoned staging uploads after a grace period. Recheck references and pins in the writer transaction before claiming deletion. Prevent new links to a deleting generation. Retry physical deletion idempotently and record the result.

Set per-project limits for disk, individual results, temporary upload bytes and outbox growth. Evict rebuildable indexes and expired previews first. Reserve space for failure reports and checkpoint metadata. When required persistence fails, stop admitting effects. On a purge remove access immediately, propagate tombstones, invalidate derived content and track remaining backup retention. Preserve only policy-permitted minimal audit facts. A deleted reference cannot imply that shared bytes have already disappeared everywhere.

## Recovery, backup and evolution

The Linux harness can [compare a diagnostic backup with live history](../releases/inspect.md#compare-a-backup-with-live-history).
It verifies a common prefix and reports later commits and open model
reservations at each cursor. This covers one journal while the original
is available. Cross-host fencing, external artifacts and the decision to
activate a replacement remain open.

| Failure | Safe response |
|---|---|
| Process exits before commit | Roll back the whole metadata transition. Reclaim unreferenced staged bytes after the grace period |
| Commit succeeds but reply is lost | Return the stored receipt for the same request. Retry outbox delivery independently |
| Target accepted an effect but result is missing | Check the stable target locator and effect ID. Keep the status unknown until reconciled |
| Database is healthy but a required blob is missing | Mark the affected checkpoint incomplete. Restore verified bytes from another copy or report the gap |
| Checkpoint is corrupt or reader schema is too old | Try an earlier compatible checkpoint plus retained events. Refuse unsupported state transitions |
| Hub disappears during promotion | Keep the released source fenced. Query the selected authority or begin explicit disaster recovery |
| Local disk fills | Stop new writes that need durable intent, preserve read access where safe and surface the blocked state |

**Startup order.** Acquire exclusive scheduler authority, verify schema and database health, load the latest complete checkpoint, fold the retained tail and validate heads and references. Reconcile open effects, reservations, remote leases and cleanup obligations before scheduling. Resume timer and inbox processing only after ownership checks. Rebuild optional indexes asynchronously.

**Backup.** Use the SQLite online backup API or a supported consistent snapshot, never a copy of only the live main file. Pin candidate artifacts against collection while exporting. Derive the exact object manifest and cursor from the copied database, verify every required object and publish the backup descriptor last. Encrypt backups under separately controlled keys and store them in a distinct failure domain. Keep a previous verified generation until a restore drill passes.

**Restore.** Restore into an isolated, non-runnable directory. Verify database integrity, referential checks, artifact sizes and digests, schema versions and the replayed head. Report the backup age and possible lost interval. Fence the previous authority through the external enrollment or coordination service before activating a replacement. Mint a new incarnation and rebind workers. A counter restored from an old backup cannot by itself fence a surviving writer. If fencing is impossible, allow inspection or a new project fork only. Reconcile possible post-backup effects before releasing outbox work.

**Upgrade.** Version database schema, event payloads, object manifests and feed protocol independently. Keep ordered migrations and historical fixtures. Take a verified backup, stop incompatible writers, migrate under exclusive control and verify replay before resuming. Use deterministic readers for older events. Refuse unfamiliar authority-changing events. Never silently downgrade an upgraded store. Measure restore duration and recovered cursor against the project's agreed recovery time and data-loss targets.

## Reuse from Pi and Fabric

Use behavioral contracts and fixtures from the inspected revisions under the [reuse policy](upstream.md). The SQLite exercise is original. Live database compatibility with either upstream is outside this proposal.

| Pinned source | Reuse in Kaji | Boundary |
|---|---|---|
| Pi [session manager](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/session-manager.ts) | Parent-linked entries, leaf selection and branch reconstruction | Offer a versioned JSONL import or export for supported entries. Preserve source IDs and mark unsupported entries. Import no live authority |
| Pi Durable [SQLite commits](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/durable/src/storage/sqlite/commit.ts) | Load check state, validate batches against prior accepted changes and group writes | Begin with one command transaction. Batch only after measuring lock time and proving identical per-command receipts |
| Pi Durable [storage conformance](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/durable/src/testing/storage-conformance.ts) | Test cursor stability across inserts, deep fork ancestry, task status scans and detached results | Run the same cases against Rust memory and disk stores. Add epoch, scoped feed and crash tests |
| Fabric [durable execution journal](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/durable-journal.ts) | Record results before guest delivery, reuse nested-call identity and stop on unknown non-repeatable effects | Require matching inputs and current authorization before restoring a program. Keep external reservations in the host ledger |
| Fabric [actor log](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/actors/log-store.ts) and [mesh storage](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/mesh/store.ts) | Bounded message previews, actor addressing and revision-aware shared state | Put durable inbox acceptance and cursor advancement in SQLite. A trimmed preview is never the delivery ledger |
| Fabric [atomic file writes](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/core/atomic-write.ts) and [durability tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/atomic-durability-regressions.test.ts) | File and directory durability, temporary cleanup and retry after interrupted publication | Validate filesystem-specific guarantees on each supported platform. Object stores require separate publication tests |

## Run the crash fixture

```sh
python3 docs/planning/examples/storage_test.py -v
```

The [Python standard-library fixture](examples/storage_test.py) uses real SQLite WAL databases and temporary files. It forces child processes to exit immediately before and after commit, retries a command, fences stale owners and heads, and reopens a second database after a simulated lost acknowledgment. It checks corrupt bytes, delivery gaps and conflicting duplicates.

This intentionally models one trusted project, one actor and one full replica. Its actor head doubles as the event cursor. It stages bytes eagerly and removes all temporary data at teardown. Production needs separate branch and feed cursors, authenticated requests, quotas, publication pins and garbage collection. Process exit tests do not establish power-loss durability, network recovery, physical disk guarantees or a Rust implementation.

## Release gates

[Full session verification](../releases/inspect.md#verify-a-session-journal)
checks all recorded commits as well as checkpoint recovery at one cursor.
[Tests](../../packages/kaji-runtime/src/journal/writer.rs) inject inconsistent
receipts, events and intermediate checkpoints in decoded rows before the
latest checkpoint. SQLite row checks remain independent. [Process cases](../../apps/cli/tests/inspect.rs)
check both branch modes without the original checkout. An active owner
can still inspect an interrupted session.

The [diagnostic backup](../releases/inspect.md#make-a-diagnostic-backup)
adds a local drill for gates 1 and 5. The [writer tests](../../packages/kaji-runtime/src/journal/writer.rs)
copy an open writer at revision 151 with a committed WAL entry. The writer
advances to 152. After the original is removed the copy still verifies at
151 and cannot resume even under the live filename. Separate child processes
exit after copying, after verification, after rename and after directory
sync. Only the last two leave a visible, verifiable backup. An exit after
rename tests process loss while the filesystem stays mounted. Durability
after power loss remains open. The [CLI check](../../apps/cli/tests/inspect.rs)
compares the saved receipt and [history pages](../releases/inspect.md#read-history-from-a-backup)
without the checkout or original session. Reading a page uses full replay.
An inconsistent early receipt, event or checkpoint blocks even the final
empty page. The copy remains diagnostic and cannot take ownership.
The [blocked writer case](session-admission.md#offline-evidence) checks a
failed stop against the live journal and the copy. In a separate local
stress run at `2ff74b0`, a scripted writer completed 100 turns and advanced
during each of 20 backup calls. All 20 copies verified independently after
moving the original. This exercise does not pinpoint commits within SQLite's
copy step or simulate power loss.

The [SQLite tests](../../packages/kaji-runtime/src/journal/sqlite/tests.rs)
exercise an older schema and use `max_page_count` to check append rollback
when SQLite runs out of pages. Independent encrypted storage, clean-machine
restore, external fencing, reconciliation and measured recovery objectives
remain open.

For gate 2, [local worker exports](../releases/leases.md#keep-one-local-artifact)
store one bounded file per operation in the private ledger directory.
The [publisher](../../packages/kaji-runtime/src/fix/lease/artifact.rs)
links a synced temporary file and holds it open through receipt commit.
It rechecks the file identity and digest after provider inventory. The
[lease tests](../../packages/kaji-runtime/src/fix/lease/tests.rs) interrupt
the process on both sides of the receipt commit, then verify visibility
and retry. A simulated provider also removes, replaces or rewrites the
file during inventory. Each case leaves the receipt absent. The ledger
directory still requires exclusive ownership.

[Availability inspection](../releases/leases.md#check-local-availability)
reads one snapshot and checks committed local files against their digests.
The tests cover lost or damaged files after settlement, a missing receipt
and older records without a storage location. This observation does not
repair files or verify external storage. Content sharing, transfer pins,
collection and purge across replicas still need separate evidence.

1. **Local store.** Run conformance tests for branches, compaction, inboxes and atomic receipts. Inject commit errors, abrupt exits and disk limits. Compare recovered state with [offline replay](observability.md).
2. **Artifact store.** Interrupt every publication and deletion stage. Race a pin against cleanup. Prove two projects cannot read each other's objects and purged material disappears from indexes and subsequent authorized snapshots.
3. **Sync.** Drop replies, duplicate pages, revoke access mid-page and resume below the history floor. Compare the recovered client with a fresh authorized snapshot. Confirm no stale device command replays automatically.
4. **Remote continuity.** Promote a local project, move an actor during concurrent messages, expire a worker and restore to another host. Check one active writer, no lost accepted input and explicit handling of uncertain effects.
5. **Operations.** Restore a backup on a clean machine and migrate an old schema. Measure recovery time, maximum lost interval, commit latency, WAL growth, artifact transfer bytes and client catch-up time under the [evaluation plan](evals.md).
