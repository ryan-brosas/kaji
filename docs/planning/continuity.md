# Continue one Kaji session across machines

Design proposal · [Hub](hub.md) · [Component model](components.md) · [Local acceptance fixture](examples/handoff_test.py) · [Storage and sync](storage.md) · [Git workspaces](workspaces.md)

**Keep the conversation on a durable host. Move the workspace as often as needed.** The phone follows a session ID. It should never need to know which box holds the current checkout.

The recommended setup is a small always-on Hub with a resident Rust supervisor and storage independent of any disposable worker. Initially the workspace can be on the laptop. Once the agent runs against a verified remote copy and has no remaining laptop dependencies, the laptop can sleep. A purely local session can opt in later through a one-time transfer. No upload happens by default.

## What the user sees

Imagine the agent has partially fixed a reconnect bug and just finished a failing test. One file has different staged and unstaged changes. A new binary fixture is untracked.

1. On the laptop, choose **Continue elsewhere**. Select an existing VPS or a fresh box with a cost ceiling and expiration. The preview lists workspace changes, selected files, omitted data, destination, model access, setup steps and unresolved jobs. Select the fixture explicitly. Fix blockers or stay local.
2. Kaji displays **Finishing current tool batch → Saving work → Verifying destination → Switching owner**. The old checkout stays intact. During the transfer, open the same session link on the phone after authentication. A message such as “also test timeout” gets a durable queued receipt once the Hub accepts it.
3. The phone shows the last failing command, its output, the pending diff, actor and original task. It shows **Continuing on eu-2 · Saved through event 184 · 1 message queued**. No new chat or recap prompt is necessary.
4. Only after the active owner confirms readiness, all required data is backed by independent storage and the dependency check passes, both clients show **Safe to close laptop**. Success does not depend on the laptop serving a tunnel, file mount, credential helper, model proxy or pending approval.
5. Later choose **Move workspace** to put tests on a disposable machine. Or **Run a copy** to create a separate child with its own writable checkout. When back at the laptop choose **Review remote changes** before integrating them.

A phone can initiate the move if the paired laptop worker is online and authorized. A powered-off laptop cannot contribute unsynced files. In that case show the last verified checkpoint, its age and the gap. Offer a clearly labeled recovery branch or wait for reconnection. Never imply the missing changes are present.

## Three operations with different costs

| Operation | What changes | What stays |
|---|---|---|
| Attach a phone | An authenticated client subscribes from a cursor | Agent, model, workspace, supervisor and session ID |
| Move workspace | Replace the scope's filesystem and process bindings together at a safe point | Agent loop, session, inbox and model credentials on the durable host |
| Transfer the agent | A new resident driver restores state and takes a higher ownership epoch | Logical actor, session ID, selected branch, task lineage, evidence and consumed budget |

Prefer attachment first, then workspace moves. Transfer the driver only for local-only sessions, controller relocation or a provider that requires co-located execution. A plain SSH shell cannot preserve a driver after its controller shuts down. A hosted coding task that cannot restore Kaji's state is a child task with linked evidence. The parent Kaji session remains authoritative. That is the initial boundary for Codex Cloud.

## Capture the next decision, not just a summary

A checkpoint names a consistent prefix of the session journal and an immutable workspace manifest. A checkpoint is valid only when all referenced required blobs are present and verified. The journal remains authoritative. Model context is a projection of that journal.

| Record | Required contents |
|---|---|
| Identity | Project, session, actor and parent IDs, selected leaf, branch path, last committed event, writer epoch, checkpoint format and component versions |
| Conversation | Exact persisted user and assistant messages, original program calls, call IDs, finalized tool results, attachment references, compaction entries and original recoverable ranges. Keep alternate branches in the store, outside the active prompt |
| Next operation | Explicit continuation such as await input, deliver queued steering, send model request or await job. Include completed step IDs, outstanding calls, scheduler timers, inbox cursors, follow-ups and child locators |
| Model context | Model and provider settings, prompt and skill revisions, tool schemas, working directory relative to the snapshot, context budget and active summary. Keep provider-required opaque continuation data only where export is permitted |
| Ownership and cost | Task revisions, reservations and actual spend, deadlines, pending decisions, environment binding and effect receipts. Re-evaluate grants at destination |
| Workspace | Base object and any required unpublished commits, index and worktree manifests, modes, approved new files, deletions, source snapshot digest, approved environment recipe and artifact references |

Use a versioned export per stateful component, for example a stable component ID, state schema version, required flag and blob digest. A restore factory either reads that version, migrates a copy or returns an explicit incompatibility. Never serialize Rust handles, process IDs as portable jobs, raw credentials or plugin memory. Keep secrets in destination-local stores behind rebinding references.

**Continuity test.** Before switching, reconstruct the next model-visible request in a dry run. Compare the ordered messages, call/result pairing, active leaf, pending user input and prompt versions to the source. Report allowed differences such as workspace description and tool availability. If the destination lacks a required model, context capacity, attachment or provider continuation feature, pause and offer an explicit rebase onto a compatible model. Hidden model state, cache hits and identical future wording cannot be guaranteed.

The [context builder](context.md#building-one-model-request) records why each range entered the request. Restore its source references and recheck current grants before rendering on the destination.

If the destination needs a different model or account, follow the [model switch protocol](providers.md#switch-models-without-losing-the-session) before resuming inference.

### Safe points

- Let an in-flight model message finish or mark the attempt interrupted. Never execute partial streamed arguments. Preserve provider usage and reconcile billing uncertainty before retrying.
- Finalize a whole outer Fabric program and its parallel tool batch. A nested move request schedules a transition after that boundary. A crashed program may have completed writes. Preserve the per-effect ledger and inspect the resulting files before continuing. Never replay the entire program to reconstruct its return value.
- A completed test remains a historical result tied to the snapshot and environment where it ran. An identical pending test should run only when requested or when fresh evidence is required.
- A local terminal, open socket, debugger, background watcher or in-memory test database cannot generally move. Finish, checkpoint through an application-specific exporter, or stop with confirmation. An independently supervised job may continue by stable locator if its output is accessible without the source. A job still writing the source tree blocks capture.
- Queue messages arriving after the checkpoint cursor in a separate ordered inbox. Deliver them once logically at the next appropriate boundary. A stop request interrupts the transfer and goes to the current owner. Revoke approvals tied to the old target.

## Restore the actual worktree

A branch name or a single diff loses important state. For example, if HEAD contains A, the index contains B and the editor saved C, the destination must show B as staged and C as the working copy.

1. Quiesce agent writers. Use a filesystem snapshot where available. Otherwise capture under a cooperative lock with before/after manifests and retry on change. Other editors may ignore locks. Ask the user to save buffers and flag changes after the snapshot. Never stash, reset, clean or commit in the user's checkout.
2. Materialize the exact base in an isolated directory. Prefer a verified fetch by object ID. If commits exist only locally, preview the additional history required, then authorize a bounded Git bundle or choose a file-only export with explicit history limitations. Never copy the entire Git directory or send remote configuration.
3. Record two layers, HEAD → index and index → working tree. Preserve raw bytes, executable bits, deletion records and supported symlinks. Add only approved untracked data. Review tracked secrets and historical content too. An ignored file pattern alone does not imply safety. Exclude local caches, credentials and build output unless a specific safe artifact is requested.
4. Reject unsafe paths, escaping links, device files, incompatible case collisions and oversized expansions. Disable untrusted hooks and filters during restore. Block unsupported unmerged indexes, sparse checkouts, submodules, LFS objects or filesystem semantics until an explicit adapter verifies them. A dependency setup recipe needs independent approval and must not silently edit restored source.
5. Verify the base, index tree and working-file manifest independently. Check artifact readability and required tools. Remap project paths in execution bindings, preserving historical messages verbatim. Keep a clean comparison point for later return.

The first remote release can accept clean snapshots only. Enable dirty workspaces after the two-layer checks pass on both machines. A restore that silently drops an untracked fixture is a failed restore.

## Transfer authority exactly once at the coordinator

When a code-mode call is suspended, include its [guest checkpoint and recovery plan](guest-migration.md) in the actor move. The destination must verify the pending frame and operation ledger before reporting readiness.

Use a single durable authority for ownership decisions. Each operation has a move ID. Each write is scoped to a monotonically increasing epoch. An epoch prevents a stale writer from committing new state. It cannot undo an external request already accepted by another service.

```mermaid
sequenceDiagram
    participant L as Laptop
    participant H as Hub
    participant W as Destination
    participant P as Phone
    L->>H: Request move M for session S at epoch 4
    H->>L: Quiesce and seal event 184
    L->>H: Upload verified journal and workspace references
    H->>W: Restore checkpoint C in standby
    P->>H: Queue message with command ID
    W->>H: Ready for C with target and capability report
    H->>H: Atomically switch owner to W at epoch 5 and enqueue activation
    H->>W: Activate S at epoch 5
    W->>H: Confirm active and consume inbox
    H->>P: Continue S from cursor 184
    H->>L: Safe to close after dependency check
```

**First promotion from local-only mode.** Before contacting a Hub that can take ownership, persist a local transfer record and suspend local scheduling across restart. Import the session under its existing ID into a non-runnable staging area. Reject unrelated ID collisions. Bind a signed or authenticated release acknowledgment to the move, checkpoint, source and destination. Only the selected Hub can accept it. Once released, the source stays fenced even if the reply is lost. It must consult the Hub for the outcome. Before release, abort requires invalidating standby activation. After release, never let an offline laptop decide to become the writer again. Prefer temporary unavailability over two active drivers.

**Subsequent moves.** In one Hub transaction assert the move is pending, source and epoch still match, the frozen session head is unchanged, the target verified the exact checkpoint and no unresolved blocking effects remain. Update ownership, increment the epoch, consume readiness, append the move event and write an activation outbox entry. A retry returns the existing receipt. The destination must validate the grant and deduplicate activation before issuing effects. For a workspace-only move update the binding epoch instead of the driver epoch. The session has one authoritative driver throughout.

**Fencing scope.** Check epochs at journal writes, dispatch admission, outbound job submission and result acceptance. Use separate workspaces so detached processes cannot modify the winner's files. If an old process can still spend credentials or mutate a shared external resource, require a verified stop, effective revocation or reconciliation. A heartbeat timeout alone is insufficient.

| Failure | Recovery |
|---|---|
| Upload fails or target cannot restore | Keep the original checkout. Retry missing blobs. Resume the source only after confirming no release or competing activation |
| Source dies before the first verified checkpoint | Recover its local journal when available. Mark unsynced work unavailable. Never claim a complete remote continuation |
| Hub commits but its reply is lost | Read the move receipt and owner. Redeliver the same activation. The old epoch cannot append |
| Destination fails after commit | Launch a replacement from the last verified checkpoint under a newer epoch after fencing and reconciling effects. Never roll the epoch backward |
| Phone reconnects after sending a message | Retry with the same command ID and payload. Return its stored receipt, then catch up by cursor. Reject a different payload under the same ID |
| Provider accepted a write but outcome is unknown | Query by locator or idempotency key. If unresolved, pause for a decision. Do not silently rerun |

## Keep a disposable box disposable

Store the journal and required artifacts outside the box. Pre-stage large unchanged objects by content digest within the project. Transfer only missing chunks over an authenticated encrypted channel. Protect stored data, verify digests after upload and limit download grants to the intended destination.

For Kaji-mediated edits, durably capture the resulting file delta and outcome before reporting the edit as saved. For unrestricted shell processes, checkpoint after each mutating command and periodically during long jobs when consistent snapshots are possible. Display **latest verified save**, **changes since save** and **box expires in** separately. A crash between saves can lose shell changes. Work requiring zero loss of acknowledged file writes needs independently durable storage with verified write semantics. Refuse that guarantee on ephemeral-only disks.

Before expiry, stop admitting work with insufficient time to finish and export. Flush a final checkpoint, verify it outside the worker, restore a replacement if requested and only then release the old box. A hard provider timeout may still destroy unsaved bytes. Escalate early and keep the last known-good checkpoint. Retain referenced checkpoints until the user confirms recovery or the disclosed retention window ends.

### Bring work home

Compare the original handoff working tree W0, returned tree W1 and current laptop tree L. Apply only the remote delta W0 → W1 to an isolated copy of L using a three-way merge. Preserve the user's local staging by default. Present remote staging changes separately. If L changed the same lines or added a conflicting path, stop for review. Verify the combined result before an explicit apply. Never reapply the original dirty overlay as if it were new remote work. Moving execution back requires another ownership transfer. Reviewing a patch does not.

## Evidence and implementation order

The [local inspection tests](../../apps/cli/tests/inspect.rs) reconnect through
fresh CLI processes in direct and guest modes. A reader can
[recover one excerpt](../releases/inspect.md#recall-a-file-read-from-the-active-turn)
under a smaller byte budget without resuming the owner. Changing the
source outside the excerpt also invalidates the link. This evidence
covers local reads only. Transfer of the writer, pending commands,
provider state and workspace still needs the steps below.

[Pi sessions](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/session-manager.ts) reconstruct an active branch with compaction. [Pi Durable](https://github.com/earendil-works/pi/tree/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/durable) separates read-only observation from recovery. [Fabric handoff](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/agents.md#trajectory-preserving-handoff) waits for a finalized program and forks a worker in the same workspace. Kaji adds cross-machine workspace verification and a single continuing session identity.

Run `python3 docs/planning/examples/handoff_test.py -v` from the repository root with Git installed. This standalone specification uses temporary Git repositories and a single-session SQLite model. It checks the two-layer fixture, destination and checkpoint matching, a competing request after a lost reply, stale writer rejection, an uncertain job, inbox deduplication and three-way return with and without conflicts. It uses trusted fixture paths and simulated readiness. It is neither production transfer code nor a distributed crash test.

Build the Rust implementation in this order.

1. Attach two clients to a resident session. Verify reconnect, command deduplication and identical active-branch reconstruction.
2. Rebind a clean local workspace to a second isolated directory, then to a paired VPS. Verify a laptop shutdown does not interrupt the next model turn.
3. Add dirty snapshots and three-way return. Test binary changes, local-only commits, changed files during capture, missing blobs, unsupported path semantics and conflicts.
4. Add local-only promotion. Kill each process before and after release and commit. Confirm at most one owner can dispatch, including after reconnect.
5. Expire an actual sandbox during a shell write. Restore the last verified checkpoint on a fresh box, report any gap and verify no completed external action was repeated.
