# The production async guest runtime for kaji-rust/1

[Planning index](README.md) · [Agent loop](agent-loop.md) · [Unified VM](unified-vm.md) · [Resources and effects](guest-resources.md) · [Session handoff](continuity.md) · [Run the experiment](#run-the-experiment)

**Keep guest execution in a synchronous, resumable Rust VM. Give Tokio ownership of the live work around it.** A guest `.await` leaves behind a typed continuation and a set of durable operation IDs. A worker can lose every Rust future and still know which instruction to resume, which results it has and which effects need investigation.

This is the proposed execution contract for one code-mode call inside the local harness. The [runnable prototype](examples/native-guest/tests/bytecode/unified/async_runtime.rs) exercises the existing compiler, SQLite VM and Tokio on a trusted file. The [migration experiment](guest-migration.md#run-the-experiment) adds loopback transfer between processes. Enrolled hosts, isolation and production tool adapters remain integration work.

## Local receipt order

The [local journal](../../packages/kaji-runtime/src/journal/turn.rs) checks
each [guest transition](../../packages/kaji-runtime/src/guest/execute.rs)
against the previous pending requests. Each invocation numbers requests
from zero. A wait adds one or two consecutive ordinals. Each receipt
removes one pending ordinal and preserves the other request and charge
count. Either lane can finish first.

The [replay test](../../packages/kaji-runtime/src/journal/writer.rs) changes
the second receipt and its public event to repeat the first ordinal.
[Full verification](../releases/inspect.md#verify-a-session-journal) rejects
the duplicate. An outstanding request also blocks a new wait and completion
of the outer call. These checks use a single journal. The two-worker trace
below runs in the experiment.

## Follow a join across two workers

Consider the first iteration of the [collection program](examples/native-guest/collection-guest.rs).

```rust
let results = kaji.join2(kaji.lookup(left), kaji.lookup(right)).await?;
```

The compiler builds two inert requests in source order. The supervisor sees one group. The agent loop sees a single outer tool call throughout. In this trace the right lookup finishes first, the developer moves the session and the new worker restarts just before the VM consumes the pair.

| Committed point in the fixture | What survives | What the runtime may do next |
|---|---|---|
| A, epoch 1, revision 3 | PC 2 at Join, outer cursor 1, empty collector, group 0 with two intents, 125 fuel left | Dispatch the two authorized snapshot reads |
| A, revision 4 | Lane 1 has a hit. Lane 0 has no receipt | Stop launches, drain the local tasks and freeze. Keep both call charges |
| B acquires epoch 2 at revision 4 | Same invocation, PC, group, fuel and lane 1 result | Reject A's writes. Reconcile lane 0. This immutable lookup is safe to repeat |
| B, revision 5 | Both receipts are durable. The ready notification is lost | Discover the full group on reopen. Launch zero reads |
| B, revision 6 | PC 3, ordered lanes in the destination register, pair consumed, fuel still 125 | Iterate left then right. The next Join receives ordinal 1 |
| B, revision 44 | Three hits, four logical calls, 38 fuel spent | Deliver the existing result to the original outer call |

Worker ownership changes have their own control record in the fixture. The VM revision counts instructions, receipts and resumes. Production also journals control changes in session order. A phone attaching to that journal need only provide a cursor. A change of viewer never requires a worker move.

## Runtime boundaries

A Rust `async fn` per guest block would give a convenient in-memory continuation, but its compiler-generated state can include loans, library internals and process-local wakeups. Persisting it across builds and architectures would couple the storage format to the executor. Use Rust futures for bounded host attempts and a versioned [register frame](unified-vm.md#record-layout) for guest progress. This also keeps the existing verifier, resource checks and source maps on the execution path.

```text
agent turn
  outer code-mode call
    invocation supervisor ─── session writer ─── SQLite, receipts, delivery outbox
      ready queue → verified VM slice → proposed transition
      active group
        lane 0 → one supervised adapter attempt → evidence
        lane 1 → one supervised adapter attempt → evidence
```

| Owner | Exclusive responsibility | Lifetime |
|---|---|---|
| Agent turn | Outer call identity, parent allocation, steering and stop | Through terminal delivery or explicit reconciliation |
| Session writer | Serialize revisions, epochs, budgets, intents, receipts and durable wake decisions | Across process restarts |
| Invocation supervisor | One outstanding slice or commit per invocation, active group, timers and admission gate | One owner epoch |
| VM | Transform owned values under a verified image and a bounded allowance | One synchronous slice |
| Tool supervisor | Own an attempt, transport, bounded output, permit and child process until settled or transferred to recovery | From claim through observed exit or durable transfer |

Use one host Tokio runtime per process. The local CLI can build it once. A daemon or embedding application supplies a handle. Keep runtime creation and `block_on` out of VM and adapter APIs. Use Tokio's multithreaded runtime, time, sync and macros in the host, enabling I/O features only for the adapters that need them. A current-thread driver with identical VM semantics is useful for tests.

The proposed VM interface takes one owned slice of work and returns a proposal.

```rust
struct Work {
    image: Arc<VerifiedImage>,
    input: Input,
    expected: Revision,
    epoch: Epoch,
    allowance: SliceBudget,
}

enum Input {
    Advance(ReadyFrame),
    Resume(PendingFrame, SettledGroup),
}

enum Exit {
    Resumed(ReadyFrame),
    Interrupted(ReadyFrame),
    Yield(ReadyFrame),
    Submit(PendingFrame, RequestGroup),
    Return(OwnedValue),
    Trap(Diagnostic),
}

trait GuestVm {
    fn run_slice(&self, work: Work, stop: &AtomicBool) -> Proposal;
}
```

The loader constructs `Resume` only for a complete, validated group. That slice performs one transition, consuming the ordered receipts and returning `Resumed` before any further bytecode runs. A partial group stays parked. An interrupted pure slice offers its last safe frame to the writer. A winning stop or epoch change can invalidate that proposal. Keep the previous committed frame until the writer accepts its replacement.

A `Proposal` carries the expected revision and epoch, an exit, usage deltas and the source location of the last safe point. Results cross task boundaries as owned, bounded `Send` data. Resolve `syn` nodes and spans into stable IDs before scheduling. Keep raw SQLite handles, transaction guards, borrowed VM slots and transport decoders inside their owners. The VM never applies a proposed write directly. The session writer validates the proposal against current state before publishing anything.

Send synchronous SQLite requests through a bounded queue to a dedicated writer thread. Keep short bounded VM slices on the driver initially. Move verified CPU work to a fixed-size queue of workers if latency measurements justify it. Acquire capacity **before** submitting blocking work. A started [blocking task](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html) can continue after abort. Put tools requiring hard termination behind a supervised process boundary with independent OS limits.

## Structured concurrency

The [language](kaji-rust-1.md#parallel-async-protocol) exposes sequential awaits and one fixed-width read join at a time. Keep arbitrary spawn, races, nested fan-out and user futures outside this profile. Only the entry block can suspend. Each tool group belongs to one invocation and each accepted attempt has one supervisor responsible for observing its exit.

1. **Admit as a group.** Normalize both requests against the same immutable snapshot. Check independence and permissions, reserve calls, result bytes and logical concurrency together, and commit all intents with the pending frame. Any denial leaves the group unlaunched.
2. **Claim each attempt.** Check owner, gate, deadline, grants and attempt allowance at the dispatch boundary. Acquire bounded physical execution capacity without holding a writer transaction. After any wait, conditionally record a unique attempt under the stable lane ID and recheck authority before handing off to the adapter. Release the unused permit if the claim loses. Handle partially launched groups explicitly.
3. **Own the children.** Keep one [`JoinSet`](https://docs.rs/tokio/latest/tokio/task/struct.JoinSet.html) for live lane tasks and a task-ID-to-attempt map so a panic can still be attributed. Use owned semaphore permits. A channel closing, a panic or a dropped receiver triggers inspection of the attempt record. A child must return its evidence or transfer responsibility to a durable supervisor before exiting.
4. **Settle independently.** Drain completions in arrival order. Validate each outcome against its request and persist it in the original slot. A known tool error is a typed lane value. Settle its sibling as well. Outer policy failure, cancellation and uncertain effects go through supervisor control.
5. **Resume in source order.** Once the group is complete, install the ordered values in a single transition. Guest matching and `?` determine which error propagates. A fast lane cannot select the return value. Drain all local task exits before closing the scope.

Keep operation identity stable across attempts and moves. Bind `(invocation, ordinal, lane)` to a request digest, snapshot, descriptor version and result schema. Store epoch, worker and attempt separately. A replayed step cannot mint a second logical ticket. A new transport attempt costs actual resources and needs separate authorization under the [budget ledger](guest-resources.md#budget-and-reservation-ledger).

### Local owner isolation

The [local driver](../../packages/kaji-runtime/src/driver/effects.rs)
waits for capacity before starting a pair. Each session owns at most one
pending pair. Four process-wide permits cap the work at four coordinator
threads and eight scoped read threads. A waiting owner can cancel without
starting a coordinator. Once started, both reads drain before the owner
releases its journal. Tokio's blocking pool only joins the coordinator
after the result channel settles.

The [owner regression](../../packages/kaji-runtime/src/driver/guest_tests.rs)
holds both reads with a single Tokio blocking thread. An unrelated owner
must read and answer before either lane is released. A second phase checks
that a shutdown cannot free the journal while the pair is still running.
This covers local read isolation. The capacity bound says nothing about
remote adapters, a stalled filesystem or fairness among queued invocations.

## Cooperative scheduling

The local [session owner](../../packages/kaji-runtime/src/driver/effects.rs)
now takes back the live VM at a pure yield. After at most 64 instructions
the [interpreter](../../packages/kaji-runtime/src/guest/vm.rs) yields unless
it has already reached another boundary. The worker releases its inspector
lock and blocking thread. The owner checks for a queued stop before an
ordinary admission and can submit the same VM for another slice. Its turn,
instruction pointer, fuel and receipts stay intact. A pure yield adds no
journal record. Saved programs drive the same slices inline.

The [single-worker regression](../../packages/kaji-runtime/src/driver/guest_tests.rs)
queues unrelated work at the first yield. It must run before the second.
The test stops the guest both before resubmission and while the next slice
is queued, then checks the saved search charge and revalidation bytes
after reopening. This covers a local session. The queue across actors and
cost-based scheduling below remain proposals.

Tokio schedules host tasks. Kaji schedules **runnable invocations**. A tight bytecode loop could spend an entire poll in ordinary Rust without touching a Tokio resource. [Tokio's cooperative budget](https://docs.rs/tokio/latest/tokio/task/coop/index.html) alone cannot bound that loop.

Give the supervisor a FIFO queue with at most one entry per ready invocation. Across actors, rotate nonempty actor queues before revisiting the same actor. Park work waiting for a receipt, approval, capacity or storage acknowledgment. Its wakeup is a hint to re-read the durable state. Maintain the queue and the in-flight set in one owner to avoid concurrent polls of a frame.

```text
when ready(id):
    if id is in flight: remember a pending wake
    else if id is eligible and absent: push to tail

one driver turn:
    observe stop latch and deadlines
    drain a bounded batch of writer acknowledgments and child exits
    accept a bounded batch of ordinary commands
    take one ready invocation, mark in flight
    run one bounded slice and submit its proposal
    return to the event loop

when writer replies:
    clear in-flight mark and reconcile any pending wake
    on stale proposal: discard speculative outputs and reload
    on yield or fully settled join: enqueue once
    on pending group: register required work and park
    on terminal commit: notify the outer call through the outbox
```

A receipt may commit between checking a pending frame and parking it. Have the writer return the resulting revision and readiness, retain a wake that arrives during the transition, and recheck the revision after registering interest. Scan unfinished invocations on startup and after a notification gap. A crash between the last receipt and the wake must only delay progress.

### Choose a safe quantum

- **Fuel** is the lifetime limit on guest work. **Quantum** is the short allowance before a peer gets a turn. Deduct actual deterministic cost once from fuel on commit. Reset only the quantum. Remaining fuel, call tickets and charged bytes survive a move.
- Emit verified safe points at bounded block boundaries, back edges, submissions, resumes and exits. Cost each region through its next safe point, including drops, copies and size-dependent work. Start a region only if its worst case fits the remaining fuel and slice allowance. If it fits a fresh slice, yield and retry. If it exceeds the maximum slice, split during lowering or reject at verification. This prevents endless zero-progress yields.
- Follow the [loan rules](guest-types.md#ownership-and-borrowing). No live reference, callback environment, partial aggregate or unsent descriptor may cross a durable boundary. Bound synchronous regions holding temporary borrows. Recompute an interrupted pure region from its previous safe point. Check stop between regions and before any effect.
- Chunk large scans, encodes and copies into bounded operations with owned resumable cursors, or move them into metered tools. Count instructions **and** bytes processed. Use elapsed host time as a latency guard at safe points. Keep time readings out of guest values and replay decisions.
- Start the scheduling experiment with a maximum of 256 cost units per visit, at most 16 completions and 8 ordinary commands per driver turn. Treat these as tunable hypotheses. Measure the worst region and queue delay before choosing defaults. With `N` ready peers on one driver, a full rotation costs up to `N` slices plus control, storage and runtime delays. The queue guarantees service order. Wall-clock latency depends on those delays.

### Tokio wakeups and backpressure

Use bounded `mpsc` queues for normal commands and writer work. Reserve a control path for stop, lease loss and child exits. Keep only the latest replaceable UI progress in `watch`. Charge queued bytes as well as message counts. Reserve space for each eventual receipt before admitting a group. If the sink slows down, stop accepting new groups and spill bounded evidence to durable storage. Draining an existing child must never require the launch permit it currently owns.

Use [`tokio::select!`](https://docs.rs/tokio/latest/tokio/macro.select.html) over cancellation-safe receives, joins and timers. Keep partial transport frames and write offsets inside the adapter task across polls. If sending a critical event can be interrupted, keep the event owned until a queue slot is reserved or place it in the durable outbox. Retain a queued semaphore acquisition across turns to preserve its place. Remove completed branches and disarm a latched stop after handling it, so a permanently ready signal cannot starve receipts. Call `yield_now` after a bounded burst for host responsiveness. The explicit queue determines which guest runs next.

## Cancellation and shutdown

For local file operations the [owner](../../packages/kaji-runtime/src/driver/mod.rs)
joins the active worker before releasing the journal. A completed sibling
keeps its receipt. When reads or evidence checks spent additional bytes
without a new receipt, the [writer](../../packages/kaji-runtime/src/journal/writer.rs)
stores the call and byte counts in the same transition that holds the
turn. It derives a prepaid reservation from the last committed waiting
set and retains only committed proofs, handles and frame state.

The [owner tests](../../packages/kaji-runtime/src/driver/guest_tests.rs)
pause before and after file loads, let either sibling finish first and
check charges after reopening and resuming. These cases exercise orderly
shutdown on one host. Abrupt loss can discard uncommitted work. Remote
reconciliation and bounded filesystem drain time remain open.

Use a child [`CancellationToken`](https://docs.rs/tokio-util/latest/tokio_util/sync/struct.CancellationToken.html) per outer call, invocation and active group. Parent cancellation propagates down. Cancelling a speculative read group cannot stop an unrelated turn. Scope commands to turn, invocation and control identity so a delayed stop cannot cancel a follow-up. The token wakes live tasks. The durable control record decides what a restarted worker may do.

| Event | Admission and execution | Durable response |
|---|---|---|
| User stop, deadline or revocation | Close the launch gate immediately and wake the supervisor | Serialize the reason and cutoff with claims. Acknowledge stop after commit. If persistence fails, remain closed and report an unconfirmed stop |
| Stop before intent commit | Reject the pending proposal | No group debit or tool launch |
| Stop after reservation, before claim | Cancel known unstarted lanes | Preserve the admission charges and release only proven unused capacity |
| Stop after claim | Ask the adapter to cancel and observe its exit | Keep verified outcomes and usage. An unknown external effect blocks safe continuation |
| Last receipt races stop | Serialize both. Check the gate again at resume and return | A receipt can settle evidence after stop. It cannot revive the guest |
| Return commits first | Preserve the terminal result and delivery key | A later stop can still hold the next outer action |
| Owner loses authority | Cease scheduling immediately and shut down local attempts | Send late evidence to the current authority for validation. Reject writes from the old epoch |

**Drain in stages.** First signal cooperative shutdown, stop timers and close admission. Then continue polling the group for a bounded grace interval. Persist known outcomes, including successes that beat cancellation. Abort remaining abort-safe async tasks and drain every `JoinSet` exit. A panic carries an attempt ID and may leave an uncertain effect. For subprocesses request termination, escalate through the owned process group, reap descendants and collect bounded output. For remote jobs query the stable locator. Release capacity only after stop is proven or responsibility is durably transferred. Aborting a waiter cannot establish that the remote job stopped.

Distinguish three user actions. Detaching a TUI or phone drops a subscription. Pausing freezes a resumable frame after quiescence. A confirmed stop closes this execution scope. A later deliberate retry needs fresh authorization, a new cancellation scope and reconciliation of earlier effects. Steering and follow-ups stay with the [agent loop](agent-loop.md). Never splice new guest source into a suspended image.

For shutdown, stop accepting outer calls, place active invocations into a recoverable pause or explicit stop, flush the writer and leave durable reconciliation work for anything unconfirmed. Keep the writer alive until supervisors have accounted for their children. If the process is killed first, startup recovery applies the same rules as a lost worker.

## Durable suspension and recovery

Use the [existing SQLite protocol](unified-vm.md#transition-protocol) for pending groups, individual receipts, ordered resume and return. Add durable control and attempt records. Keep the database local to its writer. Do not hold a transaction while awaiting a tool, transfer, permission or network acknowledgment.

| Persist | Reconstruct locally |
|---|---|
| Session, outer call and invocation IDs, epoch, revision, phase, stop reason, delivery key | Cancellation tree, observer subscriptions and task handles |
| Verified image digest, ABI, cost schedule, catalog, source map and workspace manifest | Validated instruction cache, dispatch table and local grants |
| PC, live owner bits, owned register roots, cursors, cleanup state, pending group and next ordinal | Ready queue, timers, wake flags and task-ID map |
| Remaining fuel, reservations, charged usage, deadline policy and attempts | Physical permits, connection pools and local monotonic timers |
| Normalized requests, stable IDs, lane states, result references, receipt digests and operation locators | Adapter futures and transport connections |

### Three independent state machines

Keep control, frame and attempt state separate. A cancelled invocation can still have a pending frame and a confirmed external success. A frozen invocation can have every receipt it needs to resume. Collapsing these into a single status would discard evidence or accidentally restart work.

| State | Legal transitions | Guard |
|---|---|---|
| Control | Running → quiescing → frozen → running under authorized activation. Running, quiescing or frozen → stopping → stopped | Only running permits bytecode or new attempts. A stop invalidates any pending activation |
| Frame | Ready → ready after a yield, pending on submit, or terminal on return or trap. Pending → ready on resume | Only one revision can consume a group. Terminal delivery has a unique key |
| Attempt | Reserved → claimed → settled. Reserved → cancelled before claim. Claimed → uncertain → reconciled | A timeout after claim records uncertainty. A retry is a separate attempt under the same operation |

Mark unresolved evidence as a durable block on admission. Recovery can settle it while the VM stays parked. A supervisor may leave the foreground only after the reconciliation owner has durably accepted responsibility. The stop gate, terminal frame and unresolved block all take precedence over a stale ready notification.

### Commit and wake

For each proposed transition, the writer checks the expected epoch, revision, phase and parent gate in the same transaction as the state change. Apply resource deltas, append the corresponding session event and write any dispatch or delivery outbox entry atomically. A failed check discards the proposal. An ambiguous commit requires lookup by transition or operation identity. Never replay an adapter call to discover whether a database commit succeeded.

Store large results as verified immutable blobs before committing references. On restore validate size ceilings before decoding, image and map compatibility, legal PC and register ownership, cursor ranges, exact group width, request and result types, ordinal monotonicity and remaining budgets. Reject an incompatible continuation with a [source-mapped diagnostic](guest-diagnostics.md#source-maps-from-tokens-to-receipts). Retain the original checkpoint for a compatible worker. Recompiling a draft starts a different invocation.

### Decide the next action from evidence

| Recovered state | Action |
|---|---|
| Ready, no pending group | Queue one slice under the current owner |
| Committed intent with proof it was never claimed | Revalidate the target and claim under the existing logical ticket |
| Claimed, no receipt, immutable lookup | Query the original attempt first. A bounded repeat is allowed on the identical snapshot under a new attempt allowance |
| Claimed write, shell or opaque MCP operation | Inspect the target's durable receipt or job locator. Retry only under a proven idempotency contract. Otherwise require reconciliation |
| Some slots settled | Retain each value and charge. Investigate unresolved lanes only |
| All slots settled | Consume once at the waiting instruction, clear pending and advance the PC atomically |
| Identical duplicate or conflicting evidence | Ignore an identical receipt. Preserve the first receipt and block execution on a conflict |
| Stopping, frozen, unresolved or terminal | Drain, await transfer, reconcile or redeliver as appropriate. Never put these directly on the ready queue |

A known miss, a known failed call and an absent receipt are three distinct states. Keep an explicit attempt-start boundary even for a single `.await`. A crash immediately after recording start can leave the system unable to prove whether the target accepted a request. SQLite alone cannot give arbitrary tools exactly-once execution.

**Replay** consumes recorded receipts and control decisions at their committed boundaries. It has no dispatch authority. **Live recovery** may perform still-authorized work after reconciliation. Compare the sequence of logical groups, ordered results, resource debits and terminal output between runs. Wake counts, worker IDs and completion arrival order can differ.

## Move a suspended invocation

The [cross-machine migration protocol](guest-migration.md) specifies portable checkpoints, resumable object transfer, evidence from old attempts and activation on a VPS or disposable worker.

Use the [session ownership protocol](continuity.md#transfer-authority-exactly-once-at-the-coordinator) once for the enclosing actor. A guest cannot independently elect a worker. A local harness needs no Hub for ordinary execution. The first remote promotion establishes a durable authority and freezes local scheduling across restart before any target can run.

1. **Prepare.** Record a move ID, source worker and epoch, destination and expected journal head. Close the gate to new effects, finish or discard bounded pure proposals and drain local children. Keep receiving evidence during quiescence. Block the move on an uncontrolled writer or an unresolved effect with no safe recovery path.
2. **Freeze.** Persist a non-runnable checkpoint and the exact session cursor. Bind the continuation to the image, source map, workspace manifest, receipt and artifact roots, outstanding attempts, charged budgets and deadline. Capture a consistent logical export or SQLite snapshot. Copying only the live database file can omit committed WAL pages.
3. **Restore in standby.** Transfer missing blobs and verify every digest. The target checks ABI, verified frame, effect catalog, snapshot, required isolation and available capacity. Obtain destination-local credentials and re-evaluate grants. An environment-bound approval must be renewed. No target dispatch is allowed in standby.
4. **Switch ownership.** The authority checks the move ID, frozen head, old epoch, target readiness and absence of a winning stop. In one transaction consume readiness, increment the epoch, record the new owner and enqueue activation. If control or evidence changed the frozen head, invalidate readiness and revalidate. A lost acknowledgment is resolved by reading the move receipt.
5. **Activate.** Reconstruct queues and timers on the destination, reconcile attempts and queue the legal next transition. Accept retries of the same activation idempotently. Reject stale epochs at journal writes, broker submissions and receipt acceptance. Keep the old workspace isolated until shutdown is confirmed.

Persist an absolute expiry from the authority and the remaining allowance at freeze. For a hard deadline, transfer and queue time count. Recompute the local monotonic timer from the smaller of the saved allowance and authoritative time remaining, allowing for clock uncertainty. If freshness cannot be established, remain paused. A worker-local `Instant` has no portable meaning. Recheck deadline and lease at dispatch even when a timer has yet to fire.

**Failure cases.** Before the switch, resume the source only after the authority confirms the move was aborted. A stop during transfer invalidates activation or goes to the winning owner. After the switch, recover a lost target under a higher epoch. Never let a partitioned source take ownership on timeout. A check against two independently copied SQLite databases cannot fence either machine. For external systems that cannot check epochs, require revocation, verified shutdown or reconciliation before allowing conflicting work.

An enrolled VPS or disposable process can host this driver if it satisfies the [environment contract](environments.md). Export checkpoints before expiry and show the last verified save separately from live progress. A hosted task adapter that only accepts a branch and returns a patch can run a delegated job. It cannot resume a Kaji frame without worker support.

## Run the experiment

From the repository root, with stable Rust and a C compiler for bundled SQLite, run the following commands. The first command populates the dependency cache.

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge test --no-llvm-fallback --locked --offline --manifest-path "$manifest" \
  --target-dir target/native-guest --test bytecode unified::async_runtime
```

This command runs the [migration tests](guest-migration.md#run-the-experiment), [authenticated transport tests](guest-transport.md#run-the-experiment), [HTTPS gateway tests](guest-gateway.md#run-the-experiment) and four local tests below. It needs loopback access. The [local tests](examples/native-guest/tests/bytecode/unified/async_runtime.rs) use the [recursive frontend](guest-frontend.md), existing resource admission and the same VM commit function as the [crash matrix](unified-vm.md#run-the-crash-matrix). One-shot channels control real Tokio lane tasks without sleeps.

| Test | Assertion |
|---|---|
| Bounded turns | Two invocations alternate one transition at a time. One completes while its peer stays at revision 3 with 125 fuel |
| Cancellation | Drain a blocked child, accept a late result once and reopen the file. No launch, resume or ownership claim is allowed |
| Handoff | Reject the old connection, launch only missing lane 0, ignore a duplicate and reopen after both receipts. Match the uninterrupted VM output, revision and fuel |
| Conflicting receipt | Change a hit into a miss after the group is ready. Preserve the committed revision and block resume |

The local fixture uses one coordinator per epoch, a current-thread Tokio runtime, synchronous SQLite calls, a single database authority and trusted assertion-based decoding. Its only tools are repeatable lookups. It models ownership transfer between local connections and controls lane completion explicitly. It omits transport claims, actual process migration, a production writer thread, physical capacity pools, live credentials and network faults. The [planning regression runner](examples/regressions.sh) includes it.

## Local paired reads

The [dispatcher](../../packages/kaji-runtime/src/actions/dispatch.rs)
runs two isolated reads and joins both threads. A worker that unwinds
reports a failed read in its original slot. The first settlement carries
both physical debits and reserves only the missing slot. A failed read
cannot contribute handles. The [paired tests](../../packages/kaji-runtime/src/actions/dispatch/tests.rs)
inject a panic after charging either or both workers, with each side
finishing first. This covers local reads with unwinding enabled.

An offline experiment at `7577b3d` used three recorded session owners with
separate SQLite journals. Two owners ran the mixed guest block. The
[test read gate](../../packages/kaji-runtime/src/driver/guest_tests.rs)
held both pairs after loading their files. A third owner then submitted a
dependent search and read. The host began stopping and releasing the
pairs after a 150 ms timer. Each cell below counts runs where the third
owner reached its read before the first pair was released.

| Tokio runtime | Two blocking threads | Four blocking threads |
| --- | --- | --- |
| Current thread | 0 of 10 | 10 of 10 |
| Two async workers | 0 of 10 | 10 of 10 |

All 40 short turns eventually answered. All 80 busy turns stopped with
only their two earlier searches settled. The experiment measured read
progress under deliberate contention. It gives no general latency bound.
Each pair held a blocking worker until both reads drained. The
[local owner isolation](#local-owner-isolation) change keeps the
two-lane limit and frees that worker while reads are in progress.

## Integration gates

1. **Local driver.** Run mixed single calls and joins through the production writer. Differentially compare inline and supervised runs over varied quanta, lane orders and yields. Run current-thread and multithreaded Tokio tests. Require identical logical effects, charges and ordered output.
2. **Fairness and shutdown.** Saturate command and evidence queues, stall an adapter, inject child panics and cancel at every claim boundary. Use paused Tokio time for deadline races. Assert bounded queues, no orphaned child, no admission after stop and progress for a quiet actor alongside busy peers.
3. **Durability.** Extend the process-exit matrix through claim, receipt, resume, terminal delivery and cancellation. Inject missing wakeups, disk errors and ambiguous commit replies. Check that no uncertain mutation is retried and no logical budget is replenished.
4. **Remote handoff.** Exercise an enrolled worker with separate storage and an authoritative coordinator. Cut connectivity at each move phase, race a stop with activation and lose the destination after commit. Require a single authorized owner, verified artifact roots and preserved operation identity before enabling disposable workers.

Trace invocation, revision, source span, epoch, ordinal, lane and attempt with each decision. Measure queue age, longest uninterrupted region, stop-to-gate and stop-to-drain latency, receipt-to-resume delay, checkpoint bytes and migration downtime separately. Count stale writes, retry attempts, conflicting evidence and unresolved effects. Keep guest payloads and credentials out of metrics and trace labels.
