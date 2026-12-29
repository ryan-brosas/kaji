# Remote execution and environment management

[Planning index](README.md) · [Worker protocol](daemon.md#worker-protocol) · [Session moves](continuity.md) · [Hub](hub.md) · [Rust lifecycle exercise](examples/environments.rs) · [Git workspaces](workspaces.md) · [Profile sync](profile-sync.md) · [Credentials](credentials.md)

**Give a task a destination without moving the conversation.** The project supervisor can stay on an always-on Hub while an actor edits on a VPS, a disposable box runs tests and the user reviews results from a phone. Moving the actor's driver is a separate operation with an ownership handoff.

This is a design proposal. The [offline exercise](#run-the-lifecycle-exercise) uses synthetic provider observations. No cloud account or live infrastructure is required.

## Choose the smallest useful destination

| Request | Execution path | Who owns the machine? | What persists? |
|---|---|---|---|
| “Read the build logs on my VPS” | Approved SSH workspace using a remote helper | Operator | Existing files. A dropped connection can leave a process outcome unknown |
| “Keep Builder running there overnight” | Enrolled resident worker with outbound authenticated transport | Operator | Supervisor journal, worker spool and explicitly retained workspace |
| “Give this project a dedicated VPS” | Managed provisioning profile plus a resident worker | Operator account, with explicit Kaji lifecycle rights | Named environment across jobs. Deletion requires a separate reviewed operation |
| “Verify P1 on clean Linux and ARM machines” | One disposable allocation per attempt | Kaji-managed within an approved provider account | Only exported evidence, receipts and charges after expiry |
| “Ask a hosted coding service to review this branch” | Hosted task adapter with an external locator | Provider | Whatever the service contract guarantees and Kaji has imported |

Start with an existing Linux VPS, then add a managed disposable provider. Reuse the resident worker protocol for both. Treat Codex Cloud as a hosted task until the installed adapter proves stronger capabilities. A service able to submit a branch and return a diff may have no general shell, worker enrollment or unpublished workspace import.

## Operator walkthrough

The following commands illustrate a future CLI. Every mutation goes through the [same supervisor](daemon.md) as the TUI and mobile Hub.

```sh
kaji env connect build-east --ssh my-build-host --root /srv/kaji/project
kaji env inspect build-east
kaji env enroll build-east --project kaji
kaji env plan clean-linux --snapshot B --patch P1 --ttl 30m
kaji run verify --environment clean-linux --snapshot B --patch P1
kaji env drain build-east
kaji env reconcile
```

1. **Connect.** Resolve the selected operator SSH profile. Show the host identity, workspace root, OS, architecture, remote helper revision and verified operations. A connection test has no permission to install a service.
2. **Enroll.** Preview the service account, persistent paths, project and grants. Pair a resident worker if work must outlive the terminal. Leave the SSH-only profile usable independently.
3. **Plan.** Show eligible targets and exclusion reasons, input manifest, region, image, maximum spend, data sent, output retention and hard expiry. Display which resources Kaji may destroy. Return a short-lived plan ID bound to the resolved profile and inputs.
4. **Run.** Resolve the plan again before admission. If price, image, destination, inputs or grants changed outside the approved bounds, require a new decision. Return a durable run ID immediately after admission.
5. **Manage.** From the phone inspect progress, request cancellation or stop new placements. Show task result, evidence readiness and resource cleanup independently. A passed test with an unconfirmed deletion remains a billable incident.

A representative Hub row during recovery would read `verify / P1 · tests passed · log verified · VM deletion pending · reserved $0.40`. Opening the row shows the last provider observation, owner, expiry, attempts, redacted receipt and next safe action. Keep cleanup incidents visible after the workflow is archived.

## Environment records and ownership

Use separate records for desired configuration, instantiated resources and execution. Store them under the [project authority](storage.md), with immutable revisions for every scheduling decision.

| Record | Contents |
|---|---|
| Profile | Name, owner, provider account reference, region set, permitted data classes, worker mode, image policy, resource bounds, retention and deletion rights |
| Provision plan | Canonical profile digest, approved quote, expiry, operation ID, idempotency key, requested resource graph and reserved budget |
| Allocation | Provider identity, account, region, opaque resource ID and generation, creation receipt, ownership class, observed state and billing interval |
| Worker instance | Enrollment ID, boot identity, binary and protocol versions, verified capabilities, heartbeat, capacity, isolation profile and health |
| Workspace | Allocation, project, root identity, base and patch digest, overlay, active writer, retention and export status |
| Attempt | Run, task revision, lease epoch, worker instance, frozen inputs, job locator, effect IDs, deadline and result handles |
| Cleanup record | Exact resources, disposal rights, dependency order, release attempts, outstanding charges, evidence of absence and operator escalation |

A stable name such as `build-east` is a selector. Never use a display name, IP address or provider tag alone to authorize deletion. Bind operations to account, region, immutable resource ID, generation and the creation record. Keep operator-owned volumes, networks and SSH keys outside the disposable resource set. An attached VPS can be drained, detached and have its Kaji identity revoked. The infrastructure controller has no delete grant for it.

### Separate state machines

```text
allocation   planned → creating → present → retiring → deletion pending → absent
worker       unpaired → enrolled → checking → ready → draining → retired
attempt      queued → leased → staging → running → exporting → settled
```

Track uncertainty on each record. An unreachable worker may still be executing on a present VM. An absent VM can have an unresolved write. A worker may be healthy while one project has exhausted its quota. Keep observed provider state, desired lifecycle and last verified time together. Only the owner of that transition can settle it.

## Provision through a controller

Implement a small Rust reconciliation loop. Read persisted desired state and a fresh provider observation. Compute one next action, commit the intent and send it through the durable outbox. Compare the record revision when applying the response. Reconcile again after every event, reconnect and periodic inventory scan. Serialize conflicting transitions for one allocation while allowing independent allocations to progress.

| Component | Proposed operations | Authority |
|---|---|---|
| `InfrastructureProvider` | Quote, create with key, lookup, inspect, request deletion, confirm release and report charges | Narrow provider credential in a broker. Constrained to approved accounts and resource classes |
| `WorkerConnector` | Pair, negotiate, renew, drain, rotate and revoke | Enrolled instance and project scope |
| `WorkspaceAdapter` | Materialize snapshot, read, stage edits, export and verify | One selected workspace and allowed operations |
| `JobRunner` | Prepare locator, start, attach, poll, cancel and collect | One assigned attempt with current lease |
| `PlacementPolicy` | Filter, explain, rank and reserve capacity | Read-only evaluation followed by an atomic reservation in the supervisor |

Keep adapters behind [compiled component factories](components.md). A hosted task adapter can implement `JobRunner` without exposing infrastructure deletion. A file helper can implement `WorkspaceAdapter` without becoming a scheduler. Register a capability only after the installed version, account and target profile pass its contract tests.

### Create exactly the requested resources

1. Resolve an approved provider profile, immutable image revision, network policy, compute shape, storage class, region, maximum runtime and export allowance. Reject missing guarantees such as independent expiry for a disposable profile.
2. Check organization, project and task caps in one reservation. Persist the operation ID, exact plan, original create key and lookup strategy **before** the first provider call. The provider account reference stays in the broker.
3. Ask the provider to create the allocation with the stable key. Include operator-readable project and expiry labels for inventory. Record returned child resources individually. A successful API response means provisioned capacity, not a ready worker.
4. If the reply is lost, look up the original operation. A recently empty inventory can be eventually consistent. Reissue only under the same guaranteed provider idempotency contract within its validity window. Otherwise retain the reservation, stop competing creates and escalate after bounded retries. Never invent a second key to clear a timeout.
5. If cancellation arrives during creation, retain the lookup obligation. Adopt the matching resource into cleanup as soon as it appears. Quarantine multiple or mismatched results for review. A controller restart must discover the same obligation.
6. Bind the provider locator, verify the instance identity, complete enrollment, test capabilities and verify the workspace before offering a slot. Failed bootstrap starts managed cleanup or leaves an attached VPS disabled with diagnostics.

For named managed VPS allocations, store the approved persistent lifetime and recurring cost separately. Expiring a task lease releases a slot. Deleting the underlying machine requires explicit retirement, a backup or acknowledged data loss, and a fresh ownership check. For reproducible long-lived infrastructure, an operator's existing IaC system can own the machine while Kaji imports it in attached mode. Avoid two controllers managing the same lifecycle.

## Connection and bootstrap

### Existing VPS over SSH

Use a trusted operator-supplied endpoint and verify the host key against an independently confirmed fingerprint or managed host CA. A changed identity pauses placement. Do not inherit repository-provided SSH options. Use a dedicated unprivileged account, explicit project root and restricted credential reference. Keep SSH authentication on the connecting authority.

Negotiate OS, CPU and helper compatibility. Prefer an existing approved `pi-env` binary. If missing, propose installation of a matching verified build in a user-owned directory as a separate action. Start its stdio protocol over the authenticated session. Validate the sync marker and version, then compare remote path and process semantics with local conformance fixtures. Scope filesystem operations at the host and enforce the allowed root on the remote side. Disable operations the adapter cannot confine.

If SSH drops, invalidate connection-bound handles. Reconnect for safe reads after checking the remote identity and workspace generation. A lost reply from a mutation requires inspecting its precondition and receipt. Use this mode first for bounded repository inspection. Require a durable runner for unattended jobs.

### Resident and disposable workers

Follow [worker enrollment and rotation](guest-transport.md#enrollment-and-certificate-lifecycle) for the trust bundle, instance binding and retirement rules. An authenticated connection still requires an explicit assignment. The [gateway placement rules](guest-gateway.md#placement-and-lease-limits) describe how allocation, certificate and credential deadlines interact.

For a running Rust guest, use the [worker migration protocol](guest-migration.md#vps-and-disposable-placement) to check remaining lifetime, restore a private workspace and transfer authority before scheduling.

An operator can install a verified worker binary as a dedicated service on a VPS. A disposable image can preinstall the same build. Bind the pairing challenge to the expected instance, project and expiry. Deliver a short-lived one-use enrollment grant through an approved bootstrap channel. Keep provider secrets, long-lived machine credentials and model keys out of images and startup logs.

The worker connects outbound using the [worker protocol](daemon.md#worker-protocol). Issue a revocable machine identity, check the running binary and sandbox profile, and negotiate the precise execution subset. Test storage capacity, verified artifact transfer, cancellation and output limits with harmless fixtures. Distinguish self-reported capabilities from properties enforced by the launcher or provider. A successful heartbeat proves connectivity only.

For updates, mark the worker draining, finish or checkpoint active work, install the pinned replacement and reconnect with a new instance identity. Admit jobs only after capability checks pass. On failure retain the previous verified build where compatible. Keep the project supervisor outside the machine being replaced.

## Scheduling and executing a job

Filter before ranking. A target must meet every required condition. The supervisor intersects the actor's grants, task policy, approved data destinations, worker limits and installed capabilities. Then rank eligible targets by expected finish time, incremental cost and transfer size. Explain the winner and retain the candidate set in the decision record.

| Requirement for a clean ARM64 verification of P1 | Result |
|---|---|
| Existing x86 VPS with a warm checkout | Exclude for architecture and clean-room requirement |
| Hosted reviewer with access only to base B | Exclude because P1 cannot be verified |
| ARM64 disposable worker outside the permitted region | Exclude for data placement |
| Approved ARM64 image in-region with export and expiry | Eligible subject to the final price and slot reservation |

Atomically reserve capacity and budget with an expiry. Recheck the selected instance, input digest, grant revision and available slot during claim. If nothing qualifies, return a blocked reason and permitted alternatives. Do not widen scope by picking a different region, sending private inputs to a hosted service or falling back to the laptop.

### Admit, materialize, execute and return

1. **Freeze input.** For read-only work use a verified immutable snapshot. For edits create a private overlay or dedicated worktree. Include authorized uncommitted and untracked files only through the [workspace manifest](continuity.md). Explicitly check submodules, LFS objects and platform-specific paths.
2. **Stage.** Transfer missing objects through scoped handles. Validate size, digest, root containment and exact base before invoking a recipe. Disable unreviewed hooks. A dependency fetch or initialization command needs its own allowed effects and limits.
3. **Start.** Persist a recoverable job locator and the assignment before dispatch. Bind tool calls to the chosen environment throughout the attempt. Reconnect by locator after a lost reply. If the runner cannot recover an uncertain start, block a second launch until reconciled.
4. **Execute.** Enforce CPU, memory, process, disk, wall-time, egress and output limits using the approved [sandbox profile](security.md#sandbox-profiles-and-placement). Separate operator cancellation from client disconnect. Revoke further admissions on lease loss. An offline-safe computation may run only until its explicit deadline.
5. **Export.** Upload the patch, test report, provenance and mandatory evidence. Verify the exact snapshot, toolchain, attempt and artifact references at the authority. Keep local scratch until receipt where the hard lifetime permits. Missing required evidence makes the result incomplete.
6. **Integrate.** Route overlapping edits into conflict review. Compare the current checkout to the expected base. Require independent checks on the same patch and [approval](security.md#approval-protocol) for any separate application. Returning a diff never implies permission to push a branch.

A shared VPS may run concurrent read-only jobs against a pinned base. Never share writable build directories between untrusted jobs. Key reusable caches by project, trust class, platform, toolchain, lockfile and image revision. Treat cache contents as disposable, validate restores and partition writes. Start with fresh disposable workers. Add warm pools only after measuring startup overhead and demonstrating isolation between successive occupants.

## Cost, expiry and teardown

Use integer billing units and a pinned quote. Include provider minimums, boot and idle time, storage, egress and retained resources. For an illustrative 30-minute allocation billed at one cent per started minute, reserve 30 cents for compute plus a bounded ten cents for storage and transfer. Two concurrent attempts need 80 cents before either can spend that combined amount. A 60-cent parent ceiling permits only one of these reservations at a time. Do not count a released reservation as a final provider invoice.

Set the hard provider expiry independently of the worker and supervisor. Subtract boot, export and teardown allowances when calculating the latest safe start and runtime deadline. For a 30-minute lifetime with three minutes each for boot and export and two for teardown, at most 22 minutes remain for execution. If startup overruns, shrink the job window or decline admission. An extension requires a revised quote, reservation and confirmed provider deadline.

| Operator action | Semantics |
|---|---|
| Pause queue | Hold new placements for the selected scope. Active jobs continue |
| Drain | Make a worker ineligible for new claims, resolve active jobs and flush the spool |
| Cancel | Request termination of the named attempt and track confirmation. Preserve unresolved effects |
| Detach | Revoke Kaji access and remove the binding after reconciliation. Leave the operator's VPS intact |
| Release disposable | Stop admissions, export within the remaining window, revoke access, request deletion and verify absence |
| Retire managed VPS | Review retained data and the exact resource list before separately authorizing destruction |
| Quarantine | Block new work on ownership mismatch, unexpected image or failed isolation checks. Preserve evidence for operator review |

Normal cleanup starts after export acknowledgment. At a hard deadline, terminate disposable resources even if output is incomplete. Record any missing evidence and unresolved effects independently. Release only owned dependencies in provider-required order, including transient volumes and reserved addresses. A successful delete request begins the verification step. Confirm absence through an authoritative provider observation. A timeout, permissions error or ambiguous lookup keeps cleanup open.

Run a periodic reconciliation loop outside the candidate worker. Compare allocation records with provider inventory, including incomplete creates and detached volumes. Retry safe cleanup operations with bounded backoff and surface owner, age, continuing cost and next action in the Hub. Never auto-delete an unrecognized resource from a matching label. Reconcile delayed invoices after teardown. If a provider cannot enforce a hard expiry, exclude it from the unattended disposable profile.

## Reuse from Pi and Fabric

The following pinned sources are engineering references. Follow the [reuse and licensing plan](upstream.md) before importing anything. No upstream worker or provider is running in this experiment.

| Reference | Reuse | Kaji-specific work |
|---|---|---|
| Pi [Rust daemon](https://github.com/earendil-works/pi/tree/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/env/daemon) and [SSH adapter](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/env/src/ssh.ts) | Evaluate the existing binary unchanged. Port platform selection, host identity review and helper discovery behavior | Rust client for the minimum approved subset, installer provenance, confinement and cancellation checks |
| Pi [environment semantics](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/env/docs/semantics.md) and [differential tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/env/test/differential.test.ts) | Local versus remote path resolution, staged writes, abort behavior and output decoding | Run against local stdio first and then a controlled SSH fixture. Require negotiated staged-write support for operations relying on it |
| Fabric [runner registry](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/agents/runner-registry.ts) | Pure prepare step, persisted locator, start, attach, liveness and confirmed stop. Optional wake and steering | Separate machine creation from job launch. Apply the same recovery discipline to both without treating a job locator as a VM identity |
| Fabric [hosted run state](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/agents/hosted-run.ts) and [adapter tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/runner-adapters.test.ts) | Bounded state, liveness checks, persistence before launch, capability refusal and structured result validation | Store receipts in the project journal, reject stale leases, validate evidence and track provider cleanup separately |

## Run the lifecycle exercise

From the repository root, run the tests with [pinned Prism Forge](verification.md#prism-forge).

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/fixtures/Cargo.toml --target-dir target/fixtures --test environments
```

The [Rust decision model](examples/environments.rs) returns one proposed action from a synthetic snapshot. Seven tests cover lost create replies after cancellation, budget and approval checks, readiness and drain, verified export before normal cleanup, expiry with incomplete evidence, attached VPS protection and mismatched identities.

The example models an attached VPS and one disposable allocation. It assumes trusted observations, a precomputed reservation and serialized state transitions. It cannot contact a provider, provision or destroy a resource, persist an operation, enforce a lease or verify an invoice. In production `Absent` must mean confirmed absence for the exact resource. A create lookup with no match is deliberately inconclusive.

## Delivery gates

The [remote job tests](../../apps/cli/tests/remote_job.rs) exercise the Linux
helper over local pipes. For both a prepared patch and a recorded model
draft, the first start loses its reply. An immediate retry uses the same
request and returns the existing receipt. A [process observer](../../apps/cli/tests/support/lost_start.rs)
counts one detached worker across both calls. The worker can finish
before the retry. A reservation without a confirmed launch stays uncertain
and starts no worker on retry. The tests cover the helper and its local
journal. SSH and host recovery still need a separate VPS run.

1. **Workspace adapter.** Compare local and remote fixture reads, path behavior, cancellation and interrupted writes. Demonstrate that disconnects never redirect work to the controller checkout.
2. **Existing VPS.** Pair an operator-owned Linux worker, claim a bounded process job, disconnect the terminal, resume on mobile and drain. Verify result integrity and that detaching leaves the host intact.
3. **Infrastructure simulation.** Inject lost create and delete replies, eventually consistent inventory, duplicate claims, quote changes, late reports and failed uploads. Restart the controller after each persisted transition. Check resource and budget invariants.
4. **Disposable canary.** In an authorized test account create one short-lived machine with an independent expiry. Run a fixed benign task, verify the exported artifact, interrupt the supervisor and confirm eventual deletion of every owned resource through provider inventory. Compare quoted and billed spend.
5. **Production readiness.** Measure cold-start latency, queue delay, staging bytes, runtime, export time, teardown lag, stranded resources and cost per verified task using the [eval plan](evals.md). Require a working drain and recovery drill before increasing concurrency.
