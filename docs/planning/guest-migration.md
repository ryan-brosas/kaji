# Cross-machine worker migration for kaji-rust/1

[Planning index](README.md) · [Async guest runtime](guest-async.md) · [Session handoff](continuity.md) · [Worker protocol](daemon.md#worker-protocol) · [Run the experiment](#run-the-experiment)

**Move the next legal VM transition.** Freeze the invocation with its original outer call ID, transfer a verified checkpoint to an inactive worker, resolve outstanding effects and let a single authority change who may advance it. The existing agent turn continues. The model does not have to reconstruct its program from a transcript.

This is a proposed production protocol. The [Rust experiment](examples/native-guest/tests/bytecode/unified/migration.rs) sends a real suspended join to a second process over loopback. The source, destination and coordinator each have their own SQLite database. It tests two recovery paths and the ownership decision. The [transport fixture](guest-transport.md#run-the-experiment) enrolls the child and transfers the checkpoint over mutual TLS. A deployed worker gateway and durable artifact service remain integration work.

## Local recovery today

The [local owner test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
stops a process after either read in a pair records its receipt. One
session holds the journal. A competing opener gets `Busy`. After shutdown,
the old handle cannot submit a new command. The next owner rejects a stale
revision and resumes the missing read on an explicit command.

The [guest loader](../../packages/kaji-runtime/src/guest/execute.rs) compares
the pending requests, receipt ordinal, and remaining call budget with the
restored frame and dispatcher. At the initial wait, the VM has charged
both reads and the dispatcher has charged neither in the saved journal.
If the owner stops both active reads before either finishes, the dispatcher
has charged both and reserved the pair in input order. After one receipt,
the dispatcher has charged both and reserved the other request.
A missing or mismatched reservation stops the guest before it
rechecks saved evidence or dispatches a read. The [dispatcher](../../packages/kaji-runtime/src/actions/dispatch.rs)
still counts physical bytes read during a valid resume.

This covers one state directory. The [integration gates](#integration-gates)
remain open for a worker on another machine.

## Follow one move

The laptop has just admitted two searches in the [collection program](examples/native-guest/collection-guest.rs). The developer wants to close it, keep the current turn running on a VPS and follow it from a phone. Lane 1 already has a result. Lane 0 has a started attempt and no committed receipt.

| Point | What Kaji knows | Next action |
|---|---|---|
| Laptop A, owner epoch 1 | Revision 4, PC 2 at Join, group 0, outer cursor 1, two charged calls, 125 fuel left | Close admission. Retain the pair and lane 1. Stop or account for A's remaining local task |
| Authority, move M | A is frozen. Checkpoint C includes the pending frame, snapshot and first receipt | Pin C independently of A. Stage B with no dispatch rights |
| VPS B, standby | B can restore the exact image and read back C from its own store | Report readiness for M, C and this instance of B |
| Decision for lane 0 | A verified late result exists, or the stopped lookup has no recoverable result | Adopt the result, or authorize one repeat against the identical snapshot. Record the choice |
| Authority, epoch 2 | B owns the invocation. A remains fenced. The activation reply is lost | Retrieve the durable decision for M. Redeliver it without changing epoch |
| B, revision 5 | Both results are durable | Resume the join once, in source order. The next group has ordinal 1 |
| B, revision 44 | Three hits, four logical calls and 38 fuel consumed | Deliver the original outer call's result. The phone reads it from the same session |

A repeated read adds a physical attempt. Record its cost even when both paths have the same logical VM trace. A missing receipt for a shell command would produce a different outcome. Kaji would pause for evidence before allowing further dependent work.

**When can the laptop sleep?** Show “Safe to disconnect” after the authority has the checkpoint and all required objects, A has durably relinquished execution, and no remaining job depends on A. Show “Running on B” only after B acknowledges activation and can make progress. A standby import alone satisfies neither condition.

## What moves and who decides

Keep ordinary tool placement cheap. A local actor can delegate a bounded command to a remote tool adapter while its VM stays local. Use this protocol when the **continuation itself** must survive the source disappearing. Moving the guest follows the enclosing actor's [ownership decision](continuity.md#transfer-authority-exactly-once-at-the-coordinator). A guest cannot independently elect a worker.

| Role | Owns | Must survive |
|---|---|---|
| Session authority | Current actor owner, monotonic epoch, session cursor, move decisions, dispatch claims, budgets, stop state and terminal delivery | Loss of either worker |
| Artifact store | Immutable image, workspace, register payloads, receipts and checkpoint objects pinned by project | Loss of the source disk and expiry of a disposable box |
| Worker | A verified local projection, supervised adapter attempts, pending report spool and private worktree | Local restart where supported. Replacement relies on the verified remote prefix |
| Client | Authenticated command ID and event cursor | Reconnects and duplicate requests |

A local-only project has one local authority until explicitly promoted. Freeze locally across restart, import under the same session identity into non-runnable staging, then record an authenticated release bound to the destination authority, move and checkpoint. A lost release acknowledgment leaves A frozen until the decision can be read. Once promoted, keep the authority on a durable host independent of the disposable worker. Follow the [first promotion rules](continuity.md#transfer-authority-exactly-once-at-the-coordinator).

### Identities and ordering

Keep these fields distinct in every durable protocol message.

| Key | Scope and meaning |
|---|---|
| Project incarnation, session, actor, outer call, invocation | Stable lineage. A recompiled draft receives a new invocation |
| Move ID and request digest | Deduplicate identical move requests. Reject reuse with a different source, checkpoint or target |
| Worker ID and instance ID | Enrolled machine and current boot or allocation. A recycled hostname cannot inherit readiness |
| Owner epoch | Authority to advance the actor. Changes on transfer even if the VM revision stays fixed |
| Operation ID | Invocation, dynamic group ordinal and lane, bound to normalized arguments, descriptor generation and snapshot |
| Attempt ID and lease generation | One physical submission and its current authorization. Keep old attempts for evidence |
| Session cursor, frame revision, evidence revision | Order session events, VM transitions and independently arriving operation reports respectively |

Do not conflate a worker heartbeat with a renewed attempt lease. At the authority, check assignment, instance, epoch, attempt, current grant and cutoff at every admission. An old worker may submit evidence through a separate intake path. It cannot publish new canonical state. A local SQLite update on B cannot revoke A's credentials or stop a process on A.

## Build a portable checkpoint

Choose a logical export over copying a live SQLite file or serializing Tokio tasks. A logical export can cross CPU architectures and database layouts, restrict the transferred data and validate every required reference. Use SQLite's consistent read view for the export. A database backup remains useful for local disaster recovery.

1. **Quiesce.** Stop new VM slices, effect claims and workspace writers. Let the current bounded pure region reach a verified safe point or discard it. End temporary loans. Reap local processes or transfer supervision by durable locator. Establish the status of any process that could still change the workspace.
2. **Capture the workspace.** Pin the base commit, index layer, working-tree layer and permitted untracked files under the [worktree protocol](continuity.md#restore-the-actual-worktree). Verify paths, modes, links, submodules, LFS and ignored dependencies. If a tool used an earlier read snapshot, retain that exact snapshot separately from the current worktree.
3. **Commit the cut.** Check the expected authority epoch, session head, workspace generation and VM revision. Atomically mark frozen and capture the component references, operation prefix and counters. Prevent new changes to that prefix. Put later input into the ordered inbox and late reports into an evidence journal. Stops still reach the authority.
4. **Seal.** Read the frozen version and emit a manifest with mandatory and optional references. Pin all required objects through transfer. A consistency failure invalidates this candidate. A later delta requires another verified cut or a separately validated recovery decision.

The following is a proposed manifest layout. Root names stand for content digests. A full manifest also carries exact lengths and schema versions for each object.

```text
format          kaji-guest-checkpoint/1
lineage         project_incarnation, session, actor, call, invocation
cut             move, source_instance, epoch, session_cursor, vm_revision, evidence_revision
program         guest_profile, image_root, bytecode_abi, verifier_version, cost_schedule
bindings        source_map_root, tool_catalog_root, result_schema_root, policy_revision
continuation    frame_root, register_blobs, cursor_root, cleanup_state, next_group
operations      pending_group, intent_root, attempt_root, receipt_root, delivery_key
resources       allocation_root, fuel_left, usage_root, reservations_root, deadline
workspace       base_oid, index_root, overlay_root, admitted_files_root, read_snapshot_roots
dependencies    required_objects, optional_previews, component_versions
```

Use versioned canonical bytes with explicit integer widths, bounded lengths, deterministic map order and project-scoped content digests. Define byte order in the wire format. Encode paths losslessly with an explicit platform contract and reject unrepresentable names or case collisions at the destination. Keep absolute roots, environment variables, access tokens, raw grants, live sockets, file descriptors, local task IDs and monotonic clock values out of the portable state. Review content inside guest values and tool outputs for export restrictions too.

The **checkpoint root** covers the immutable state. A separate move authorization binds that root to the intended destination, expiry, identity and policy. Holding the bytes grants no right to read other project objects, execute the guest or call a tool.

## Transfer and verify

The [authenticated worker transport](guest-transport.md) defines how each peer proves its identity, how leases survive reconnects and how a transfer resumes at a verified part boundary.

Use the existing [worker connection](daemon.md#worker-protocol) for control messages and authenticated, scoped [artifact transfers](storage.md#artifact-lifecycle) for bytes. A slow workspace upload must leave room for cancellation, lease renewal and receipts. B connects outbound. Neither worker needs a direct inbound connection from the other.

```mermaid
sequenceDiagram
    participant A as Source worker
    participant H as Session authority
    participant S as Artifact store
    participant B as Destination worker
    H->>A: Prepare(move, expected epoch, expected head)
    A->>S: Stage missing objects and publish manifest C
    A->>H: Frozen(move, C, cut, release)
    H->>S: Verify and pin mandatory objects
    H->>B: Stage(move, C, instance, compatibility requirements)
    B->>S: Fetch missing ranges and verify complete objects
    B->>H: Ready(move, C, instance, verified roots, expiry)
    H->>H: Reconcile attempts and commit owner plus activation
    H--xB: Activation reply lost
    B->>H: Decision(move, instance)
    H->>B: Activate(epoch, C, recovery plan, lease)
    B->>H: Activated(move, epoch, restored revision)
```

### Make a large move resumable

Pre-stage immutable base objects while A is still running. Freeze only for the changed workspace layers and the small VM state. Account for the cost of abandoned staging and enforce project limits on object count, total bytes, expanded bytes and simultaneous streams.

1. The authority issues a short-lived transfer reservation scoped to the project, move, object, direction and size. The manifest describes each object's total length, digest and ordered chunks. Treat chunk size as a transport setting independent of the VM format.
2. The receiver records verified byte ranges under a private staging ID. Check offset arithmetic, expected length, chunk identity and quota before allocating or writing. Repeating the same part succeeds. Conflicting bytes invalidate the part. Persist progress only after durable storage confirms it.
3. After reconnect, request the missing ranges for the same immutable root. A different root starts a separate transfer. Verify the assembled length and digest, publish immutable bytes and pin them before committing any reference. A part acknowledgment alone cannot satisfy readiness.
4. B applies the same checks into an isolated staging directory. Restore the database into a fresh local store marked standby. Flush and reopen it, read back the required roots, then report readiness. A partial import stays invisible to the scheduler. Expire abandoned staging after a retention interval.

For example, a 10 MiB artifact split into 4, 4 and 2 MiB parts needs only the middle 4 MiB retransmitted when parts 0 and 2 were verified before disconnection. The final 10 MiB digest still has to match. A missing optional preview may degrade inspection. A missing 30-byte pending request prevents execution.

### Standby validation

- **Program.** Verify the exact bytecode, ABI, guest profile, resource schedule, tool versions, schemas and source-map bindings. Rebuild verifier facts from the image. A different native CPU is acceptable when the portable representation and all required tools are compatible. Never silently recompile the suspended program.
- **Frame.** Check the PC against the [verified entry map](unified-vm.md#ownership-verification-at-a-fixed-point), live values, types, initialized owners, cursor ranges, cleanup and allocation bounds. A pending Join must point to a Join of the recorded width, with a live input pair and an uninitialized result. A consumed hit cannot reappear after restore.
- **Ledger.** Check every ordinal and lane, normalized argument digest, snapshot, result tag, receipt provenance, attempt and delivery identity. Distinguish an empty result from an absent receipt. Recompute totals from the ledger and reject any new allowance or missing charge. Check that the pending group precedes the next unused ordinal.
- **Environment.** Materialize the exact workspace in a private location with repository hooks disabled. Verify actual bytes after checkout. Check sandbox, egress, disk, memory, compatible tool implementations, destination-local secret references and data placement before granting any effect.
- **Control.** Bind readiness to the instance, move, checkpoint, required roots, verified profile and a short expiry. A replacement VM with the same address must validate again. A stop, superseding move or material state change invalidates stale readiness.

## Reconcile in-flight tools

Ask two questions for every lane. What happened to the original attempt? What is the destination authorized to do now? A completed effect can remain true even after permission for a new attempt has been revoked.

Read the authority's intent and attempt records first. Query the original adapter, durable job locator and verified artifact store. Keep a **positive proof of non-submission** distinct from a failed status request. A missing locator, a transport timeout and a disconnected worker each leave the outcome uncertain.

| Evidence at the cut or in the late-report journal | Decision | Permitted action |
|---|---|---|
| Matching committed receipt, including a known error or miss | Consume | Keep its original slot and charge. No dispatch |
| Intent reserved, authoritative proof of no claim or submission | Submit | Claim once under current authority after the usual checks |
| Original job still running under independent supervision | Follow | Reattach by locator. Transfer monitoring responsibility and retain the original attempt ID |
| Matching late result with complete evidence | Adopt | Validate and append the receipt through the current authority. Consume once |
| Lost attempt for a repeatable read on the same immutable snapshot | Repeat conditionally | Ensure prior work is accounted for. Authorize a fresh attempt under the same operation with remaining capacity |
| Mutation with a documented target-side idempotency key | Query first | Check the same target, tenant, key, request and retention window. Resubmit only inside the proven contract and with current permission |
| Opaque mutation, inconclusive tool status or conflicting receipt | Block | Preserve both the original intent and the evidence. Require reconciliation. Withhold automatic retry and dependent execution |

### Adapter-specific evidence

| Adapter | What makes recovery safe | What should stop the move |
|---|---|---|
| `read`, `grep`, `find`, `lookup` | Same content root, path policy, tool version, ordering and result limits | A mutable checkout has changed, a search was incomplete or the required snapshot is unavailable |
| Reviewed `edit` or `write` | Durable operation receipt tied to path, base digest, exact postimage, exported delta and operation ID | A matching file alone cannot prove who applied the change. Divergent bytes or an unexported overlay require inspection |
| `bash` or build | Supervised job locator, execution environment, recorded exit and verified artifacts | A lost shell reply may hide external effects. Process disappearance does not prove failure |
| MCP tool | Server identity, tool contract and a durable target-specific result or idempotency guarantee | Request IDs correlate messages. They do not establish repeatability across reconnects |
| Delegated actor or workflow | Existing child ID, task revision, accepted result or subscribed progress stream | Recreating the child would duplicate work. An inaccessible child needs resolution |

**Example of a blocked move.** An edit changed a file on A and the connection broke before the patch was exported. B still has the old tree. Preserve the expected before and after digests and recover A's supervised receipt and delta. Verify the delta on the pinned base before rebuilding B's workspace. If the only copy was lost, report the gap. A separately authorized recovery patch starts a fresh operation. The system cannot report that the original edit was recovered.

### Late receipts and ordering

Bind a report to project, invocation, operation, attempt, producing instance, original epoch, normalized request, tool version, snapshot and result reference. Authenticate provenance, validate schema and limits, and verify the referenced bytes. Deduplicate by report identity and compare normalized outcomes for the same logical operation. Preserve attempt-specific usage independently. A stale worker has no right to advance the frame.

A verified late read can become an entry in a **recovery plan** targeting the frozen frame. Record the evidence cursor and plan digest in the move decision. This preserves the immutable checkpoint. A late change to the workspace, required artifacts, grants or frame invalidates the affected checks. Rebuild and verify those roots before switch. If another report arrives between planning and commit, the evidence revision check fails and the authority recalculates the plan.

After switch, serialize late evidence with new claims. Before claiming a repeat, check for a newly settled slot. If a repeat is already in flight, drain both attempts and retain their physical costs. Identical results produce one logical settlement. Conflicting results block further progress and surface both records. Never let arrival order choose the result of a join.

## Commit a single owner

Persist one decision per move and one current actor owner. Keep the conditional update, accounting changes, recovery plan, move event and activation outbox entry within the same authority transaction. The following is transaction pseudocode. External calls, hashing and transfer complete before the transaction starts.

```text
begin serialized transaction
  if move has a decision
      require matching request digest
      return recorded decision
  require source instance, owner epoch, frozen head and checkpoint match
  require target instance, verified roots, capacity and readiness still valid
  require control gate permits transfer and evidence revision matches the plan
  require all blocking effects reconciled and source release recorded
  consume readiness and transfer outstanding allocations
  set owner to target and increment epoch
  persist decision with checkpoint, plan, new epoch and delivery identity
  append move event and activation outbox entry
commit
```

The historical decision is immutable. Delivering an activation also requires that the named owner and epoch are **still current** and no stop supersedes them. This prevents a delayed activation from restarting B after a later move to C. A retry after a lost reply reads the existing decision. A competing destination must start from the current owner.

When the authority cannot reach A, a heartbeat timeout alone cannot prove quiescence. Require a durable release or independently enforced fencing at every relevant effect boundary. A remote process with a previously issued credential might still be able to mutate the target. Revoke its access or establish its outcome before allowing conflicting work. Use separate worktrees so a detached process cannot modify B's state.

## Resume execution on B

1. **Install the activation.** Authenticate the move decision against the live authority. In one local transaction bind the restored store to the move, checkpoint, new owner epoch and plan digest. Persist a unique activation marker. On duplicate delivery, reopen the existing state and return its current revision. Never overwrite progress with the original export.
2. **Rebuild local resources.** Allocate execution permits, fresh cancellation scopes, Tokio supervisors and bounded queues. Remap logical workspace paths to the verified checkout. Resolve destination-local credentials. Recheck [permissions and approvals](security.md#approval-protocol). Pause if any required authority is missing. A grant for one target does not automatically apply to another.
3. **Restore time and budgets.** Keep fuel, spent calls, held reservations and output charges. Keep attempt costs distinct. Reacquire physical capacity before dispatch. For an absolute deadline use the minimum of the saved remaining allowance, the authority's remaining time less clock uncertainty and the worker's remaining safe lifetime. Recreate local timers from that interval. Refuse a new launch if the interval is exhausted.
4. **Apply the plan.** Settle adopted receipts by operation identity and mark plan items consumed in the same transaction. Reattach live jobs. Claim only permitted outstanding attempts. The VM remains parked until the group's slots have legal outcomes. A stop arriving during activation blocks dispatch and permits evidence collection.
5. **Wake the original frame.** For a complete pending group, verify the PC and slots, consume the pair, install results in lane order, clear pending and advance once. This transition consumes no new call credits or instruction fuel. A ready frame enters the [cooperative queue](guest-async.md#cooperative-scheduling). A terminal frame redelivers the saved outer result. No path reruns the entire block to recreate local variables.

### Make progress survive the next loss

After activation, B's local store is a working projection. Require an authority acknowledgment before an effect can leave the broker. Persist intents, attempt identities and usage before dispatch. Publish required result bytes before committing their receipts. Report a result as saved only when the authority has committed the corresponding transition and object references. Batch pure VM work between safe points. After a lost worker, recompute only the pure suffix since the last acknowledged cut.

Deduplicate transition reports by invocation, expected revision and transition identity. Store the original reply and reject reuse with different contents. If an acknowledgment is lost, query before retrying. On disconnect, close effect admission and retain a bounded local spool. Show unsaved progress separately. This keeps network latency off individual pure instructions while protecting the boundaries that could change the outside world.

## VPS and disposable placement

| Concern | Enrolled VPS | Disposable worker |
|---|---|---|
| Bootstrap | Pair a verified resident service under a dedicated account. Check instance identity at reconnect | Allocate from an approved image. Enroll this allocation with an expiring one-use grant |
| Restore | Verify existing project-scoped cache objects. Stage into a fresh worktree | Assume an empty disk. Include boot, download and verification time in admission |
| Runtime | Renew explicit leases. Reattach supervised jobs by stable locator after a restart | Keep remote checkpoints current. Reject work that cannot finish and export before the hard cutoff |
| Exit | Retain a bounded spool until authority acknowledgment. Remove superseded grants and private worktrees | Drain early, export mandatory bytes, confirm the last remote cut, revoke grants and verify provider teardown |

Use one [resident worker protocol](environments.md#resident-and-disposable-workers) for both. SSH-only inspection can supply remote tools for a local session. Full continuation requires an enrolled runtime capable of verified restore, supervision and fenced dispatch. A hosted task service that accepts a branch and returns a patch can participate through a delegated job. Require explicit worker capabilities before offering migration there.

For a disposable box with 12 minutes remaining, allow 3 minutes for final export, 2 for teardown and 1 for uncertainty. Six minutes remain for restore and execution. If restore takes two minutes, a job with a five-minute worst case no longer fits. Start draining or select another eligible worker. Check both the provider's limit and the guest deadline. A successful renewal of one does not extend the other.

### Failure decisions

| Interruption | Recovery |
|---|---|
| Source dies before a verified export | Use the last independently verified cut only after fencing and reconciliation. Surface any gap in unsynced changes |
| Upload stalls or B fails verification | Keep A frozen and resume missing parts, or confirm an abort with the authority before thawing A |
| Phone sends stop during staging | Serialize it with the ownership change. Stop first cancels activation. Switch first routes stop to B |
| B dies after switch but before activation acknowledgment | Query the committed decision. Redeliver only to the same eligible instance. Replacing B requires a higher epoch |
| B disappears after a remote submission | Recover the durable claim and inspect the original target. A replacement cannot infer failure from the lost worker |
| Box expires during export | Keep the preceding verified checkpoint. Mark missing logs, artifacts or edits explicitly. Preserve unresolved operation IDs |
| Local user edits files while B runs | Keep the remote overlay separate. Return a patch against the original base and run [workspace integration](workspaces.md) against the current checkout |

## Run the experiment

From the repository root, use stable Rust and a native C toolchain for bundled SQLite and AWS-LC. The experiment needs permission to start its own test binary and bind an ephemeral TCP port on `127.0.0.1`. After the dependency fetch it requires no external service.

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge test --no-llvm-fallback --locked --offline --manifest-path "$manifest" \
  --target-dir target/native-guest --test bytecode 'async_runtime::migration::'
```

The command runs the [transport tests](guest-transport.md#run-the-experiment) and [HTTPS tests](guest-gateway.md#run-the-experiment) alongside the four [migration tests](examples/native-guest/tests/bytecode/unified/migration.rs) below. They extend the [Tokio experiment](guest-async.md#run-the-experiment). They also run under the [regression suite](examples/regressions.sh).

- **Transfer.** Run the same guest twice. A second process receives a bounded logical export, builds its own standby database and sends a readback for comparison. The authority records ownership and the lane decision together, reopens after a lost reply and delivers the saved decision. One run repeats only the missing lookup in group 0. The other adopts a late result. Both destination exports match the uninterrupted VM byte for byte, including the frame, event kinds and operation rows. A stays frozen and unchanged.
- **Cutover.** Reject the wrong checkpoint, a different instance of the target and an intervening stop. None may authorize the destination.
- **Tool recovery.** Refuse a second opaque mutation, a running attempt, a changed snapshot and an unrelated receipt. Only the trusted read path can repeat.
- **Import.** Reject truncated bytes, a missing operation, incompatible snapshot contents and an occupied destination. Incomplete transfers cannot become runnable.

The test pins a single trusted program and snapshot on both sides, uses a 64 KiB frame limit and compares entire serialized exports in place of a content-addressed store. It exercises one move and one fixed pending group. The source process also drives the coordinator. Reopening its database simulates loss of the decision reply. The child uses temporary credentials and reconnects over mTLS after the first verified part. Production HTTPS, live cloud provisioning and real external mutations are outside this exercise.

## Integration gates

1. **Portable export.** Add independent loader validation and golden images across x86-64 and ARM64. Test oversized inputs, wrong ABI, illegal owner maps, mismatched request bindings, missing roots and interrupted chunk transfer.
2. **Independent authority.** Run A, B and the coordinator in separate processes with authenticated worker identities and isolated disks. Drop each protocol reply, restart each process and race two targets, cancellation, stale activation and late evidence. Assert one admitted owner and one terminal delivery.
3. **Real adapters.** Begin with read-only snapshots on an enrolled VPS. Add supervised jobs and reviewed edits only after testing lost target acknowledgments, authoritative status queries and a visibly blocked outcome for uncertain effects.
4. **Disposable recovery.** Force expiry during boot, after claim, after a tool effect and during export. Restore onto a clean replacement. Verify saved roots, budget conservation, explicit gaps, credential revocation and teardown.

Track freeze duration, bytes reused and retransmitted, time to first resumed instruction, age of the last verified checkpoint, reconciliation outcomes, stale claims rejected and unused lifetime at drain. Correlate traces by move, invocation and attempt. Keep payloads, credentials and private paths out of metric labels.
