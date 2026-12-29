# Inside the Rust agent loop

[Core harness](harness.md) · [Provider protocol](providers.md) · [Action execution](code-mode.md) · [Session storage](storage.md) · [Rust scheduling tests](#run-the-scheduling-tests) · [Core tools](core-tools.md) · [Async Rust interpreter](syn-interpreter.md) · [Loops and parallel reads](kaji-rust-1.md) · [Compiler diagnostics](guest-diagnostics.md)

**One session owner decides what can happen next.** Model streams, tool tasks, timers and terminal input can progress concurrently. Each sends a typed input back to that owner. Only an accepted transition may start another effect.

This is a design for the local `kaji-runtime` library. The CLI, TUI and a headless caller should be able to drive the same loop without a daemon.

## What the user experiences

Imagine asking Kaji to find why an extra CLI argument fails. Two searches start. While they run, the developer types “Check the exit code too” and queues “Then suggest a clearer error message.”

| Moment | User sees | Driver decision |
|---|---|---|
| Request 1 streams two calls | Live text and provisional call names | Assemble both calls privately. Start neither |
| Authoritative completion arrives | Two searches in progress | Commit the complete batch and admit independent reads |
| Steering arrives | “Check the exit code too” queued for the next request | Keep the active batch intact |
| Follow-up arrives | One separate task queued | Wait for the current turn to finish |
| Search 2 finishes first | Its result is immediately inspectable | Record slot 2. Wait for slot 1 |
| Search 1 finishes | Steering marked applied when request 2 is reserved | Project both results in call order, then the steering message |
| Request 2 answers | Cited answer and a new turn for the suggestion | Close this turn and promote one follow-up |

If the developer presses stop after search 2, keep its result, request cancellation of search 1 and hold both queues. Show any work still settling. If they only close the terminal, detach the renderer. A local process that exits needs journal recovery on its next start.

## Vocabulary and ownership

- A **turn** starts with a prompt or promoted follow-up. It includes all inference and tool cycles needed to answer that request, including steering. An assistant answer with pending steering can end one cycle while the turn continues.
- An **attempt** is one provider invocation. A retry gets a new attempt ID. Its events carry session, branch, turn, writer epoch and attempt identity.
- A **batch** is the ordered call list of one accepted assistant response. A slot has an internal call ID, provider correlation ID, pinned descriptor, arguments and effect class. A tool execution has its own operation ID.
- A **command** has a caller-scoped ID, intended session and expected interaction mode. The journal records acceptance separately from delivery. Retrying a submission returns its existing decision.

Pi's `turn_end` is closer to a Kaji cycle boundary. Preserve that distinction when comparing traces. Count user turns, model attempts and tool invocations separately in evaluations.

## One reducer and a small async shell

Keep the state transition function synchronous. Give the owner a durable state projection plus a volatile table of live attempts, stream assemblers, cancellation handles and child tasks. Store no futures or process handles in the journal.

```rust
enum Input {
    Command(Command),
    Prepared(PlanKey, PromptPlan),
    ModelFinished(AttemptId, Completion),
    ModelFailed(AttemptId, Failure),
    ToolFinished(OperationId, Outcome),
    Deadline(TimerId),
    Decision(DecisionId, Resolution),
}

struct Transition {
    expected: Revision,
    facts: Vec<Fact>,
    after_commit: Vec<Effect>,
}

trait Reduce {
    fn decide(&self, state: &State, input: Input) -> Result<Transition, Rejection>;
}
```

The type sketch omits payload definitions. Use the following order for each input.

1. Verify its identity and legal phase. Compare a completion with the active operation, even if unrelated queue events have advanced the journal. Build the transition against the **current** journal revision.
2. Append facts, update pending operations, consume queue items and advance the cursor in one transaction. A conflict reloads state and re-evaluates the input. A failed commit starts no effects.
3. Apply committed facts to the in-memory view. Publish the new cursor. Start only the effects owned by this successful commit after checking the stop latch and live authorization again.
4. If launch fails, feed a typed failure back through the owner. A restarted owner reconstructs pending work from facts. Never replay the original list of launch instructions.

Separate the journal revision used for compare-and-append from the plan key used to detect stale preparation. Include branch head, steering revision, selected route, catalog generation and policy revision in the plan key. A new follow-up need not invalidate preparation. A steering edit must. Rechecking the journal revision alone would discard useful completions every time someone queued a message.

### Wiring Tokio

| Path | Proposed mechanism | What happens under load |
|---|---|---|
| Commands | Bounded `mpsc` plus `oneshot` receipt | Return busy before accepting excess input. Retain the editor draft until acknowledged |
| Stop | Dedicated wake signal and a turn-scoped cancellation token | Close the launch gate immediately. Acknowledge durable stop only after commit |
| Provider and tool completion | Supervised tasks with `JoinSet` or a bounded completion channel | Reserve capacity per admitted task. Observe every exit, including panic and join failure |
| Draft preview | Coalesced snapshots keyed by attempt and block | Drop intermediate renders. A new subscriber gets the current snapshot |
| Committed events | Cursor notification and journal catch-up | A slow terminal rereads missed facts without blocking settlement |

Use `tokio::select!` over cancellation-safe receives, timer deadlines and supervised joins. Keep ownership of an in-progress stream decoder in its task across wakeups. Avoid rebuilding a read future that loses partial frames. Acknowledge each stop signal once and disable the ready branch while draining so it cannot starve completions. Cap work per poll and share service between ordinary commands and completions. A separate storage worker can serialize short SQLite operations. Never hold a database transaction across an await for inference, permission or a child process.

## Streaming and tool admission

The [provider adapter](providers.md#streaming-without-premature-execution) decodes transport framing and maps vendor events into indexed blocks. Keep partial argument data keyed by attempt and block index until provider call IDs are known. A text delta can reach the preview immediately. Tool arguments stay provisional and subject to redaction. Count bytes before allocating, bound open blocks, cap argument depth and enforce first-event, idle and absolute deadlines independently.

For example, block 0 may receive `{"path":"src/`, block 1 may then receive `{"path":"tests/cli.rs"}` and block 0 may finish with `main.rs"}`. Block 1 has parseable JSON first. It still has no permission to run.

| Provider outcome | Accepted behavior |
|---|---|
| Valid terminal answer | Commit the authoritative text and usage. Clear previews. Check steering before ending the turn |
| Valid terminal batch | Verify complete blocks, unique correlation IDs and supported finish semantics. Commit assistant message and ordered intents together |
| Length limit, unexpected EOF or corrupt framing | Dispatch zero calls. A confirmed length stop may admit bounded repair. An uncertain send requires reconciliation before any new submission |
| Complete envelope with a well-identified invalid tool argument | In [release A](read-path.md), reject the batch and dispatch zero siblings. When the protocol requires a result per slot, return a bounded validation failure and explicit skipped results |
| Duplicate or late terminal | Keep the first accepted outcome. Attach late usage evidence once by attempt identity. Never admit another batch |

The [inspect journal](../../packages/kaji-runtime/src/journal/usage.rs)
accepts an operator report for a prepared, uncertain attempt with no usage.
[Loopback tests](../../packages/kaji-runtime/src/model/deepseek/tests/replacement.rs)
hold the replacement open while the original report arrives twice.
They check that only the replacement can supply the answer. Automatic
collection of late provider records remains open.

Validate every descriptor and classify dependencies before launching anything. Start sequentially by default. Allow bounded parallel reads only when they are independent and share a stable snapshot. Treat writes, unknown effect classes and explicitly sequential actions as barriers. For `read A, read B, edit A, read A` the first two can overlap. The last read observes the verified post-edit revision. If the edit is denied, report the dependency failure or explicitly label a read of the original revision.

Use `ready → awaiting approval → started → settled` for an authorized effect, skipping approval where allowed. Persist the start record before dispatch. A receipt settles one operation. Identical duplicates are harmless. Conflicting receipts require investigation. A started operation with uncertain outcome enters reconciliation. Insert model results in declared slot order only when the batch has a complete, provider-valid representation.

For [Fabric-style programs](code-mode.md), track the outer call and its nested actions separately. An outer timeout cannot erase an accepted inner write. Keep a per-turn repeat counter over normalized operation, payload and relevant state. Warn on repeated unchanged requests, then block at a configured threshold. New evidence or a changed snapshot can justify another read. Keep hard cost, duration and call limits independent of this heuristic.

If the host cannot start the coordinator for paired reads, report
`workspace_unavailable` and keep the turn held. The pending reads and
their committed costs survive reopening. Explicit resume retries the
pair. The [worker admission test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
checks this case across two processes.

## Steering and follow-ups

[The local owner](../../packages/kaji-runtime/src/journal/mod.rs) keeps both
queues on the single active turn. [Withdrawal tests](../../packages/kaji-runtime/src/journal/tests.rs)
cover stale revisions, delivery winning the race, original receipts and
order after removing a middle item. The [CLI](../releases/inspect.md#inspect-and-withdraw-queued-input)
shows IDs and withdraws held input. Both the Rust handle and the
[local daemon](../releases/daemon.md#steer-a-running-turn) accept steering
and follow-ups. Checked follow-ups bind the running turn and revision at
admission. The CLI follows each promotion from the committed answer cursor,
even if the owner already finished a later turn. Concurrent active branches
remain open.

For guidance admitted during preparation, the [owner](../../packages/kaji-runtime/src/driver/effects.rs)
can rebuild the unsent request once. It reserves the request and consumes
the oldest instruction together. [Blocked preparation tests](../../packages/kaji-runtime/src/driver/hosting_tests.rs)
cover a second instruction, a follow-up and withdrawal during the rebuild.
The [replay test](../../packages/kaji-runtime/src/journal/writer.rs) reopens
that reservation at a checkpoint. Existing batch, answer and resume
boundaries can still apply guidance earlier. Queue age reporting remains open.

Use two persistent FIFO queues per session branch. Default to one steering item per request and one follow-up per new turn. Keep IDs visible in the [terminal](tui.md). Support withdrawal until consumption, with a compare-and-append check against concurrent delivery.

| Input arrives during | Steering | Follow-up |
|---|---|---|
| Prompt preparation or compaction | Invalidate the unsent plan and rebuild with the oldest pending steer | Preserve current plan |
| Live inference | Queue until the next request boundary | Wait for idle |
| Tool execution | Finish or reconcile the committed batch first | Wait for idle |
| Approval | Show the steer to the user. Require a separate deny or stop to prevent a pending action | Keep queued |
| Successful answer | If already accepted, continue this turn. A stale submission after closure returns a mode conflict | Promote only after all steering is consumed |
| Stop or unresolved failure | Hold pending entries for explicit resume, edit or discard | Suppress automatic promotion |

**Steering is guidance.** Typing “don't write that file” cannot reliably prevent an already admitted edit. Expose Stop and Deny as explicit controls. Likewise, natural-language steering cannot grant approval.

Peek at steering during preparation. Atomically append its user message, mark it consumed and reserve the attempt with its context manifest. A crash before commit leaves it queued. A crash after commit leaves it in history. Rebuilding the request must include that history exactly once. Promote a follow-up by creating its turn and consuming its queue item in the same transaction. Never remove either item simply because a renderer displayed it.

If new steering repeatedly invalidates slow preparation, coalesce wakeups, reuse still-valid evidence and bound automatic rebuilds. On exhaustion return control with the queue intact. Report queue age so a sustained stream of steering cannot hide a waiting follow-up.

## Stop and recovery

Stop targets a specific turn. A delayed stop for an old turn cannot cancel a promoted follow-up. Separate three user-visible stages.

1. **Stopping.** Close admissions, cancel retry timers and wake the owner. Persist the request and hold queued work. If persistence fails, keep admissions closed and surface that the stop is unconfirmed.
2. **Settling.** Cancel model transport and cooperative tools. Mark undispatched slots cancelled. Collect started operations through their own supervisors. For processes, request termination, wait a bounded grace period, escalate within the owned process group and reap descendants. Dropping a Rust future provides no proof that a subprocess exited.
3. **Stopped or needs reconciliation.** Preserve completed effects and partial usage. If any effect remains uncertain, show its operation ID and block unsafe continuation. Resume requires a deliberate command and a fresh cancellation scope.

A stop racing a model terminal is decided by the journal. Stop first prevents new calls. If the terminal commits first, the stop latch can still prevent dispatch. If an operation already started, a late verified receipt remains useful even after cancellation. Distinguish that receipt from late model text, which cannot revive a turn.

The [local owner](../../packages/kaji-runtime/src/driver/effects.rs)
checks the queued Stops before launching more work. This includes
the interval while SQLite commits a reservation. Each check processes
up to eight requests, the capacity of the Stop queue, in arrival order.
A stale Stop can fail without masking a valid Stop behind it. A Stop arriving after the
check can still race dispatch. The
[restart tests](../../packages/kaji-runtime/src/driver/restart_tests.rs)
put Stop and a finished preparation in the same poll, then separately
queue Stop at the reservation commit. Only the second case spends an
attempt. The live owner records that it never sent that attempt.

### Restart decisions

| Durable state | On reopening |
|---|---|
| Preparation with no reservation | Keep committed recheck costs and rebuild from the branch and pending input |
| Attempt reserved with no terminal | Check provider status where supported. Otherwise mark interrupted and require a retry decision if acceptance or cost is uncertain |
| Batch committed, slot ready | Recheck the descriptor, grant, snapshot and stop state before admission |
| Tool started, no receipt | Identify the original operation. Retry only a proven repeatable read on the same snapshot. Reconcile any uncertain mutation |
| Receipt stored, siblings outstanding | Reuse the receipt. Never dispatch its slot again |
| All results stored | Project in call order, then consider steering |
| Stop recorded | Restore the hold and complete cleanup before accepting resume |
| Answer stored, follow-up pending | Deliver the answer by cursor. Promote once if this was a clean close and execution is enabled |

For a recoverable transport failure, persist the failure class, retry count, earliest retry time and remaining turn budget. Use capped backoff with jitter and respect provider guidance. Stop invalidates the timer. A stale timer carries the wrong attempt ID and cannot launch work. A retry uses a fresh attempt and assembler. Never retry an entire model cycle to repair a missing tool receipt. See the [provider policy](providers.md) and [interrupted edit example](harness.md#sessions-and-interrupted-effects).

## Reuse from Pi and Fabric

| Pinned source | Reuse in Kaji | Rust-specific decision |
|---|---|---|
| Pi [agent](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/src/agent.ts) | Separate steering and follow-up queues with one-at-a-time defaults | Make acceptance, withdrawal and consumption durable |
| Pi [agent loop](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/src/agent-loop.ts) | Recheck steering after preparation, settle calls before continuing, reject truncated calls and check follow-ups at idle | Represent nested loops as explicit resumable phases. Pi can serialize a whole batch for a sequential tool. Start there before optimizing independent groups |
| Pi [event types](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/src/types.ts) | Model message updates, tool progress and lifecycle boundaries | Keep lossy presentation separate from durable outcomes |
| Fabric [async settlement](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/async-settlement.ts) | Bound the wait for outstanding operations and continue observing their eventual completion | A supervisor retains ownership after the caller stops waiting |
| Fabric [repeat guard](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/repeat-guard.ts) | Fingerprint code and payload values, warn and block consecutive repeats | Preserve counters across recovery and distinguish changed evidence from cosmetic changes |
| Fabric [action registry](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/core/action-registry.ts) | Validate prepared arguments and manage scoped resources | Recheck at dispatch, supervise disposal and persist the accepted operation identity |

Port behavior through trace comparisons first. The example contains original Rust. Follow the [upstream process](upstream.md) for any imported implementation or test material.

## Run the scheduling tests

From the repository root, run the [six scheduling tests](examples/harness/tests/agent_loop.rs) alongside the [provider stream tests](examples/providers/src/lib.rs).

```sh
forge test --no-llvm-fallback --locked --manifest-path docs/planning/examples/harness/Cargo.toml --target-dir target/harness --test agent_loop
forge test --no-llvm-fallback --locked --manifest-path docs/planning/examples/providers/Cargo.toml --target-dir target/providers
```

The scheduling model uses explicit event order and JSON round trips. It exercises stale preparation, complete-looking partial arguments, reversed receipt order, steering before follow-up, four stop boundaries and uncertain effects after restart. It assumes validated commands and trusted receipts. The provider fixture separately tests block assembly. Neither fixture runs Tokio, contacts a provider or simulates real process failure.

### Gates for the runtime implementation

- Combine the two fixtures behind one driver. Split transport frames at every byte boundary, interleave blocks and truncate before the terminal. Require zero dispatch on incomplete responses.
- Use a paused Tokio clock to race stop with backoff, a full preview channel, a blocked tool and an approval. Require no new admissions after stop and no unobserved task exits.
- Replay permutations of two completions, steering, follow-up and stop. Compare accepted operations, queue consumption and the final prompt across terminal and headless runs.
- Kill a process after each queue mutation, reservation, tool start, receipt and answer commit. Reopen SQLite and compare the legal next action with an uninterrupted run. Uncertain writes must pause.
- Measure time to first preview, steering acceptance to application, stop to closed admissions, stop to final settlement, oldest queue age and duplicate dispatches. Report settlement separately so fast UI acknowledgment cannot hide a surviving process.
