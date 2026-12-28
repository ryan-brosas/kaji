# Native Turso storage and AgentFS

[Planning index](README.md) · [Storage contract](storage.md) · [Harness](harness.md) · [Daemon](daemon.md) · [Session continuity](continuity.md)

**Kaji should run a complete local session without an account.** Evaluate embedded [Turso Database](https://docs.turso.tech/introduction) as the preferred Rust engine for that session. Use one optional Turso Cloud database for the alpha's users, projects and selected summaries. A project keeps one supervisor with authority to commit work.

This is a design proposal. The [current agent loop](../../packages/kaji-runtime/src/agent.rs) keeps messages in memory. The [SQLite crash fixture](examples/storage_test.py) models part of the storage contract. Neither exercises Turso today.

## Where state lives

For [release A](DECISIONS.md), ship the SQLite reference first. Turso is the next candidate to evaluate on a separate store. Keep hosted sync and AgentFS out of the local acceptance path. A second engine needs an independent restore, fencing and migration comparison before it can own an existing project.

```text
CLI and TUI ── local IPC ──► project supervisor ──► embedded journal + outbox
                                    │                        │
                                    └──► artifact store      │ approved summaries
                                                             ▼
phone and web ── HTTPS ──► Kaji gateway ─────────────────► Turso Cloud
                                │                         directory + summaries
                                └── authenticated commands to the active supervisor
```

| State | Owner | What crosses machines |
|---|---|---|
| Local-only project | Local supervisor | Nothing by default. Keep working when disconnected |
| Linked account and project directory | Gateway backed by Turso Cloud | Identities, organizations, memberships, project grants, device registrations and current authority identity |
| Session, branch, actor and guest state | Active project supervisor on durable disk | Authorized changes through the [scoped feed](storage.md#sync-protocol). Publish selected current-state summaries to the directory |
| Approvals, leases, budgets and tool receipts | Same supervisor as the journal | Authenticated requests and committed receipts. A cached status cannot authorize an action |
| Workspace, patch and checkpoint bytes | [Artifact store](storage.md#artifact-lifecycle) | Verified objects referenced by a manifest. Keep large payloads outside the directory |
| Benchmark evidence | Runner and artifact store | Opt-in scores, run identity, cost, versions and evidence references. Keep raw traces local by default |

Linking a project lets a phone find it. If the laptop sleeps, the phone can show the last published summary and its age. Continuing work while the laptop sleeps requires [promotion to an always-on supervisor](continuity.md). A cloud directory entry alone cannot run an agent or restore a workspace.

## Rust implementation

Keep the [storage interfaces](storage.md#rust-storage-boundaries) independent of the [Rust SDK](https://docs.turso.tech/sdk/rust/reference). Start with a storage module and split crates when their dependencies need separate builds.

| Boundary | Proposed implementation |
|---|---|
| `ProjectStore` and `HistoryReader` | Open a project database outside the checkout with `turso::Builder::new_local`. Route typed commands to one async writer task through a bounded Tokio channel. Use short reader snapshots |
| `ArtifactStore` and `RecoveryCoordinator` | Publish immutable bytes before committing references. Verify the manifest, component versions, journal cursor and outstanding effects before resuming |
| `ReplicaFeed` | Serve authorized snapshots and opaque cursors. Publish selected summaries from the durable outbox independently of client delivery |
| Gateway directory | Confirm the hosted engine. Use `turso_serverless` for a Turso database or `libsql` with its remote feature for a libSQL database. Keep the remote driver out of the local build |

The daemon owns the file. A foreground CLI can acquire the same exclusive ownership lock when the daemon is absent. Other clients attach over IPC. Turso defaults to [one process per file](https://docs.turso.tech/sql-reference/multiprocess-access). Keep experimental multi-process access disabled and never open a live file simultaneously with SQLite and Turso.

Start with WAL, full synchronization and foreign keys enabled and verified locally. Benchmark concurrent writes separately. Track migrations in a `_schema_version` table. [Cloud limitations](https://docs.turso.tech/cloud/limitations) include read-only `user_version` and unsupported `journal_mode` and `busy_timeout` settings. Apply local pragmas only to the embedded adapter. Check the [compatibility matrix](https://github.com/tursodatabase/turso/blob/main/COMPAT.md) for the chosen release, especially backup support. Require a verified, restorable export before changing engines.

## Commit a turn and publish its status

1. Commit the prompt and validated tool intent against the expected head and owner epoch. Allocate a stable effect ID before starting an external action.
2. Run inference and tools outside the transaction. Stream previews to subscribers. Keep partial tokens out of the cloud write path.
3. Verify required objects, then commit the result, receipt, head, event and pending publication together. A retry with the same caller, command ID and request digest returns the original authorized receipt. A conflicting digest fails. Reconcile an uncertain external effect before retrying it.
4. Publish a redacted snapshot of the latest session status. The gateway authenticates the publisher, checks current project scope and fences obsolete authorities. Acknowledge the outbox entry only after the remote transaction commits. A lost reply can cause redelivery.

For example, the following [upsert](https://docs.turso.tech/sql-reference/statements/upsert) keeps a delayed status from replacing a newer one. Assume a unique key on `(org_id, project_id, incarnation, session_id)`. Check the active incarnation and publisher in the same gateway transaction. Readers select the active incarnation only.

```sql
INSERT INTO session_summaries
    (org_id, project_id, incarnation, session_id, seq, state)
VALUES (?1, ?2, ?3, ?4, ?5, ?6)
ON CONFLICT (org_id, project_id, incarnation, session_id)
DO UPDATE SET seq = excluded.seq, state = excluded.state
WHERE excluded.seq > session_summaries.seq;
```

On a skipped update, acknowledge an older snapshot or an identical duplicate. Flag equal sequences with different content for reconciliation. Only replaceable summaries may skip intermediate revisions. Journal replication still requires ordered delivery and gap detection.

## Shared accounts and project isolation

Use a single alpha database with explicit organization and project keys. Resolve a login by unique issuer and subject to an internal user ID. Require project grants to reference both an organization membership and a project in that organization. Index memberships by user and grants by organization, user and project. Test two organizations with identical project and session IDs.

Keep `TURSO_DATABASE_URL` and a scoped `TURSO_AUTH_TOKEN` in gateway deployment configuration. Supply the token through a secret store. Separate migration privileges from routine access. [Database permissions](https://docs.turso.tech/sdk/authorization/fine-grained-permissions) apply to tables and actions. Kaji must enforce row scope on every request. Phones, plugins, guests and disposable workers receive only Kaji credentials for their assigned operations.

On revocation, reject new requests and invalidate affected subscriptions. When current grants cannot be verified, pause new privileged remote work. An outage must never cause a client to start a second scheduler. Local-only projects remain independent.

## Replication and worker moves

[Turso Sync](https://docs.turso.tech/sync/usage) uses [last push wins](https://docs.turso.tech/sync/conflict-resolution). Two devices could each believe they own the same session if they push independent updates to its lease. Limit any Sync trial to isolated, user-owned preferences or drafts where overwriting is acceptable. Keep the shared directory behind the gateway.

For a laptop-to-VPS move, pause at a safe boundary, pin the journal cursor, export the workspace delta and guest checkpoint, then verify the destination has every required object. Follow the [handoff protocol](guest-migration.md) to fence the old owner and advance its epoch. Reconcile unsettled calls before resuming. The phone reattaches to the same session ID through the Hub. A [Turso Sync checkpoint](https://docs.turso.tech/sync/checkpoint) compacts the database log. Kaji's guest checkpoint must separately capture the next execution decision.

## Memory and parallel workspaces

Apply [context policy](context.md) before ranking memories. Keep turn scratch in memory, actor and session records local, and publish only explicitly shared project knowledge or user preferences. Record source events, audience, validity and embedding model revision. Compare [vector retrieval](https://docs.turso.tech/sql-reference/functions/vector) with structured lookup under the same token budget. Test revocation and deletion against every derived index.

Prototype [AgentFS overlays](https://docs.turso.tech/agentfs/guides/overlay) alongside [Git worktrees](workspaces.md). Give two actors separate writable deltas over the same pinned base. Export each delta including deletions, reconstruct it on a clean worker and test the combined patch before integration. Keep OS sandboxing and the Kaji effect ledger in force. An overlay cannot restrict network access or prove an external write succeeded.

Check the [upstream Rust manifest](https://github.com/tursodatabase/agentfs/blob/main/sdk/rust/Cargo.toml) before following the [SDK guide](https://docs.turso.tech/agentfs/sdk/rust). The inspected Turso package is `agentfs-sdk` 0.6.4, which depends on `turso` 0.4.x. The embedded candidate inspected was 0.8.4. Keep this experiment optional and use separate files until dependency compatibility and migration are proven.

## Alpha budget and release gates

Start on [Free](https://turso.tech/pricing) with paid overages off. At review the allowance was 5 GB storage, 500 million monthly row reads, 10 million monthly row writes and 3 GB monthly embedded sync. Check organization-wide usage before larger runs. [Metering](https://docs.turso.tech/help/usage-and-billing) includes scans and index maintenance. A single quota can block cloud access.

For example, 500 cases per day at 30 logical row writes each produces 450,000 writes over 30 days before indexes and retries. Prefer one summary per benchmark run plus selected failures. Measure actual billed usage and separate local execution latency from cloud publication latency. Review the Developer plan at sustained 70% usage or when a longer recovery window is valuable. Pause optional uploads under pressure, bound the local queue and surface lag. Preserve required receipts and lease deadlines.

1. **Local durability.** Run the [SQLite crash fixture](storage.md#run-the-crash-fixture), then port the cases to both Rust adapters. Kill the writer before and after commit, retry a lost receipt, reject stale epochs, restore on a clean machine and compare replayed heads. Keep `rusqlite` as the reference until parity holds.
2. **Gateway.** Verify the hosted engine and scoped credentials against an isolated test database. Test migrations, revocation, tenant collisions, redelivery, conflicting duplicates and quota exhaustion. Confirm offline replay still works with no cloud configuration.
3. **Continuity.** Lose connectivity mid-transfer, remove a required object and race an old worker report against promotion. Require one active owner and zero repeated settled effects.
4. **Optional features.** Recheck [feature maturity](https://docs.turso.tech/feature-status) and run [paired evaluations](evals.md). At review the embedded engine was production-ready, hosted Turso was opt-in beta, and Sync and AgentFS were beta. Gate each independently.
