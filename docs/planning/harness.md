# The local Rust harness

[Planning index](README.md) · [Delivery order](delivery.md#local-harness-priorities) · [Run the example](#run-the-example) · [Agent loop](agent-loop.md) · [Core tools](core-tools.md) · [Rust code mode port](rust-code-mode.md)

A developer asks **“Where does Kaji reject extra arguments and which test covers it?”** The agent finds the exit code, gets interrupted, resumes the missing search and answers with both locations. This is the first integration target. It exercises the same decisions needed for an edit and test cycle without giving the model write access.

The [session owner](../../packages/kaji-runtime/src/driver/mod.rs) in [kaji-runtime](../../packages/kaji-runtime/src/lib.rs) drives the opt-in [inspect CLI](../releases/inspect.md) and embedded clients. The CLI handles input, rendering and exit status. The default `kaji run` executes one program and input through [in-memory replay](../../packages/kaji-runtime/src/agent.rs). The [standalone experiment](examples/harness/src/main.rs) demonstrates the control flow separately.

## Compare terminal and embedded sessions

The [CLI tests](../../apps/cli/tests/inspect.rs) ask the opening question
through JSON output and a [controlling terminal](../../apps/cli/tests/inspect/compose.py).
The [Rust client](../../apps/cli/tests/inspect/embedded.rs) uses the same
recording and file grants in a separate session. Each client finishes
once uninterrupted and once after stopping at the first settled operation,
closing the owner and explicitly resuming. Both direct and guest modes run.

The [comparison](../../apps/cli/tests/inspect/parity.rs) verifies each
journal and all its cursors. Within each mode it compares ordered commits,
turns, usage, evidence IDs, source revisions and ranges, citations and the
answer. Command IDs are compared by admission order. Either sibling of
the guest's final joined read may settle first. Both must settle together.

The first prepared request matches by digest. Later requests contain
fresh handles, so the test compares byte counts and rebuilds the full
unfolded final input. It renames issued handles and their references before
comparing the bytes. This covers all the fixture's exchanges, without
establishing the exact wire bytes of every intermediate request. The
[recovery tests](local-recovery.md#the-seven-restart-decisions) cover
abrupt owner loss separately.

## Four responsibilities

| Part | Owns | Receives and returns |
|---|---|---|
| Session | Ordered facts, active branch, pending work and receipts | Append a validated batch against an expected revision. Return the new cursor |
| Context | What one provider request may see | Project an immutable branch view, evidence and tool catalog into a bounded request plus a selection manifest |
| Agent loop | Scheduling and cancellation | Reduce committed facts and incoming commands to one next decision. Run the permitted effect and commit its outcome |
| Tools | Access to the outside world | Resolve a pinned action, validate arguments, authorize the effect and return evidence linked to its call |

The session can answer what happened without contacting a model. The context builder can explain why a line appeared in a prompt without changing history. A provider proposes work. Only the driver can advance a turn, and only the dispatcher can run a tool.

```text
CLI / headless client
    │ submit, steer, stop, resume                    ▲ events after cursor
    ▼                                               │
single session owner ─── compare and append ───► local journal
    │                                               │
    ◄────────────── branch view and pending work ────┘
    │
    ├─ prepare ─► context builder ─► provider adapter ─► streamed draft
    │                                                    │
    ◄────────────────── validated terminal response ───────┘
    │
    └─ settle ──► direct call or checked program
                       └─► dispatcher ─► tool ─► evidence and receipt
```

## The integration trace

The example reads the repository at compile time. These locations are from the current checkout. The next build recalculates them.

| Record | Committed fact | Next legal work |
|---|---|---|
| 1 | User asks the question | Prepare a request with the allowed read catalog |
| 2 | Attempt 1 reserved | Only its matching terminal response may settle it. An interrupted send requires reconciliation |
| 3 | Assistant requests two reads in one batch | Recheck permission and start slot 0 |
| 4 | Slot 0 found `src/main.rs:86` with `ExitCode::from(2)` | Resume at slot 1. A partial batch cannot become the next prompt |
| 5 | Slot 1 found `tests/cli.rs:28` with `rejects_extra_arguments` | Construct a second request with the question, assistant calls and matching results |
| 6 | Attempt 2 reserved | Stream the explanation to the user |
| 7 | Final answer cites both locations | Stop scheduling. Reattaching a renderer reads the answer again |

The fixture's two read variants encode the searches directly. A real provider must discover the search terms. A useful follow-up is “Does the test assert the error message too?” Keep the two references and inspect the test body. The [complete loop experiment](complete-loop.md) isolates that follow-up as a fresh question, compares direct tools with checked Rust and restarts after the search.

## Rust ownership and interfaces

Start with modules in one library. Extract crates only when an implementation needs independent compilation or a separate process. Use [component assembly](components.md) once at startup. Inject a clock, store, provider and dispatcher for deterministic tests.

| Proposed module | Main types and boundary |
|---|---|
| `session` | `SessionId`, `EntryId`, `BranchHead`, `Journal`, `SessionView`. Load a snapshot and fold later entries with a pure reducer |
| `driver` | `Command`, `RunState`, `Next`, `Driver`. Serialize mutations per active session and supervise scoped tasks |
| `context` | `PromptPlan`, `EvidenceRef`, `Budget`. Select complete exchanges and report included, omitted and stale material |
| `model` | `ModelRequest`, `StreamEvent`, `Completion`. Translate the provider-neutral plan, validate stream termination and account for usage |
| `actions` | `CatalogSnapshot`, `CallId`, `ActionIntent`, `Receipt`. Use a single dispatcher for direct and guest calls |
| `events` | `CommittedEvent` and `Preview`. Durable facts have cursors. Draft deltas have an attempt ID and can be dropped |

Illustrative internal contracts, with concrete types omitted for clarity.

```rust
enum Next {
    Idle,
    Prepare(TurnId),
    ReconcileAttempt(AttemptId),
    Settle(Vec<CallId>),
    AwaitDecision(DecisionId),
    ReconcileEffect(CallId),
}

trait Journal {
    fn load(&self, session: SessionId) -> Result<SessionView, StoreError>;
    fn append(&mut self, expected: Revision, batch: Commit)
        -> Result<Revision, StoreError>;
}

trait Planner {
    fn decide(view: &SessionView) -> Next;
    fn project(view: &SessionView, catalog: &CatalogSnapshot, budget: Budget)
        -> Result<PromptPlan, ContextError>;
}
```

Use typed IDs so a provider's string call ID cannot serve as a local operation ID. A session contains branches. A branch contains turns. A turn may require several provider attempts. An accepted assistant batch owns ordered call slots. Each slot has a stable internal ID and at most one accepted settlement. Preserve the provider's correlation ID separately for formatting its result.

The driver owns the mutable state. A Tokio task can receive commands and tagged completions through bounded channels. Pass immutable request data into spawned tasks. Keep SQLite transactions on a short-lived blocking path. Never hold a transaction or mutable session lock across model streaming, user approval or tool execution. Give stop a separate cancellation signal so a full preview queue cannot delay it. A cancellation signal interrupts work, while the journal resolves whether stop or completion won.

## From a prompt to the next request

1. **Accept input.** Deduplicate the command ID and append a user entry with its parent. Pin the selected branch, workspace revision and model route. Start one turn. Queue ordinary follow-ups behind it.
2. **Prepare.** Resolve current permissions and capture the catalog generation. Build the [context plan](context.md) outside the write transaction. Before dispatch compare the head, steering revision and catalog again. Discard an unsent plan if any input changed.
3. **Reserve and stream.** Record the attempt, request manifest and usage reservation before network I/O. Send provisional text and argument fragments to subscribers. Only a validated final message can introduce calls. A truncated stream with parseable JSON still cannot dispatch.
4. **Commit one response.** Validate the complete envelope and call identities. Atomically store the accepted response, usage and all ordered intents or the terminal answer. A stale completion can contribute diagnostic accounting but cannot advance the branch.
5. **Settle the batch.** Recheck each operation at dispatch. Parallelize independent reads against the same snapshot within a fixed limit. Serialize conflicting effects. Store outcomes by call ID as they arrive. Present them to the model in declaration order.
6. **Continue or yield.** Once the batch is settled, consume pending steering before preparing the next request. Check follow-ups when idle. A model switch applies at a safe boundary after validating the target provider can represent the settled history. Bound attempts, elapsed time, spend, repeated calls and total output per turn.

An attempt reservation is a recovery boundary. The live driver that successfully reserved it owns the initial send. A driver that discovers it by replay cannot assume the request was never sent. This distinction also applies to a tool that might have changed the workspace.

### Context is a projection

Build the active branch by following parents from its leaf. Resolve compaction records, then select the system contract, task, current instructions, latest steering and complete unresolved dependencies. A settled tool exchange enters the request as one unit. Exclude draft text, progress events, obsolete branches and private diagnostics. Treat repository content as attributed data.

For example, from a 16,384-token window reserve 4,096 for output and 1,024 for estimation error. If instructions, schemas and the current question cost 3,072, the remaining history and evidence budget is 8,192. Charge the final provider encoding too. Trim optional history first, then shorten excerpts with retrievable references. If mandatory material still exceeds the window, return a budget decision before reserving inference.

Keep a manifest of entry IDs, artifact digests, line ranges, source revision, selection reason and estimated cost. Persist a summary as a new entry with coverage and source references. A changed file invalidates a claim about the current checkout. Preserve the old citation as historical evidence and request a fresh read. Branching from an old answer never restores old filesystem bytes or permissions.

### Direct tools and Fabric-style programs

A direct `search` call and a search inside `fabric_exec` share the same action descriptor, validated arguments, policy check and result limits. Direct mode is the simplest baseline for the first test. A checked program can combine search, line selection and filtering into one outer model call. Compare both paths on the same snapshot and expected citations.

Keep two levels of identity. The provider sees one outer program call and one result. The host records each nested action under that call with an invocation ordinal, normalized arguments and binding generation. Repeated identical searches may be intentional. Argument equality alone cannot deduplicate them. Bound nested concurrency and charge every action to the turn. If a guest stops after an edit, reconcile the recorded edit before any new execution. Do not replay an arbitrary program to find its previous instruction pointer.

For a tool result retain the bounded model excerpt, user-facing display, artifact reference and effect status separately. Store large approved artifacts before committing references to them. Policies govern retrieval even if a reference appears in history. A denied action produces a typed result. An unknown write outcome blocks further conflicting work.

## Sessions and interrupted effects

Use the [local SQLite design](storage.md) for production. In one transaction check the expected revision and writer epoch, insert facts, update the branch head and pending work, and advance the event cursor. Publish after commit. Rebuild disposable indexes from the journal. A slow subscriber can catch up by cursor. A lagging display must never stall receipt storage.

| Last known state | Resume behavior |
|---|---|
| User entry committed, no attempt | Rebuild the request with current policy |
| Attempt reserved, no authoritative final | Reconcile provider status or ask for a retry decision. Keep the draft out of context |
| Validated batch, one receipt missing | Reuse settled receipts. Start an undispatched read only if its source and grant still match |
| Read started, result missing | Retry only if repeatable against the same authorized snapshot. Otherwise request a fresh plan |
| Waiting for approval | Revalidate target, inputs, expiry and permissions before consuming the decision |
| Write started, result missing | Inspect the operation record and workspace. Pause dependent calls until resolved |
| Answer committed, client closed | Replay the answer to the client. No new model request |

For release B, consider a patch against file digest A with expected result B. Persist the patch, target, precondition, approved effect and operation ID before applying it. If the process dies after replacement, compare the observed file with A and B and inspect any workspace receipt. B proves the requested bytes are present. It cannot prove who wrote them or whether other effects ran. Record verified state with explicit attribution uncertainty. A may mean another editor reverted the change. A third digest is a conflict. Never infer permission to rerun a command from a file digest. Run tests as a separate approved operation with its own receipt.

## What to reuse from Pi and Fabric

These are pinned implementation references. The Rust example is original. Follow the [upstream import process](upstream.md) before bringing upstream code or fixtures into the repository.

| Upstream source | Kaji decision | Regression to carry over |
|---|---|---|
| Pi [agent loop](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/src/agent-loop.ts) | Preserve the distinction between steering during work and follow-ups at idle. Keep context transformation before provider conversion | Steer during slow preparation and prove the obsolete unsent request is discarded |
| Pi [session manager](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/session-manager.ts) | Port parent-linked history, branch selection and context reconstruction. Add transactional work receipts in Kaji | Fork before a tool exchange and verify its results never leak into the sibling branch |
| Pi [agent types](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/src/types.ts) | Map typed lifecycle events and tool updates into separate Rust preview and commit channels | Drop a preview subscriber mid-call without losing the terminal result |
| Fabric [action registry](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/core/action-registry.ts) | Snapshot prepared arguments, validate against the bound descriptor and authorize the exact operation. Use scoped resource cleanup | Replace a descriptor or revoke a grant after planning and reject stale dispatch |
| Fabric [type checker](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/type-checker.ts) and [QuickJS tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/quickjs-runtime.test.ts) | Evaluate a pinned checker behind the [guest boundary](code-mode.md). Keep Rust responsible for authority, time and settlement | A type failure invokes zero actions. A guest timeout cannot erase a completed effect |
| Fabric [output budget](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/output-budget.ts) | Reserve room for truncation metadata and cap error output separately. Account for the provider's final token budget | Oversized failures retain a useful diagnostic and a valid artifact handle |

## Run the example

From the repository root, use stable Rust with the locked dependencies.

```sh
manifest=docs/planning/examples/harness/Cargo.toml
forge run --no-llvm-fallback --locked --manifest-path "$manifest" --target-dir target/harness
forge test --no-llvm-fallback --locked --manifest-path "$manifest" --target-dir target/harness
```

The [driver](examples/harness/src/main.rs) serializes the event list to JSON bytes and reconstructs state on every step. Six tests cover resume after one read, duplicate receipts, revoked access, context overflow, unresolved inference and stop racing completion. Change the second request budget or the read permission in the tests to observe which transition is refused.

The example models one question, a fixed two-call batch and a scripted provider. It measures bytes and searches two compile-time files. The executable keeps serialized bytes in memory. The [restart tests](local-recovery.md#run-the-restart-experiment) drive the same decisions through SQLite and reopen a journal after process exit. The separate [storage fixture](examples/storage_test.py) covers the wider persistence contract. Live inference, general filesystem access, guest execution and production sandboxing remain separate milestones.

## Implementation order

1. Move the turn contract into `kaji-runtime` behind an in-memory store. Adapt the [provider stream cases](examples/providers/src/lib.rs) and [context cases](examples/context.rs) to the same typed records. Require identical committed traces for CLI and headless subscribers.
2. Port the [seven-record restart cases](local-recovery.md#the-seven-restart-decisions) to the local runtime journal. Require exactly two accepted reads and one answer on successful recovery. At uncertain sends require a visible reconciliation decision.
3. Replace fixed searches with bounded workspace search and read actions. Add a distractor file, a private sentinel and a changed checkout. Require accurate citations, zero private bytes and a fresh read on drift.
4. Compare direct calls with one checked program using the same [evaluation protocol](evals.md). Measure successful answers, provider round trips, model-visible bytes, action count and wall time. Qualify one real streaming provider separately.
5. Add the reviewed edit and test cycle only after recovery is reliable. A rejected patch must leave the workspace unchanged. An interrupted test command must retain an explicit outcome or a visible unresolved state.
