# Resuming the first local coding session

[Planning index](README.md) · [Harness trace](harness.md#the-integration-trace) · [Agent loop](agent-loop.md#restart-decisions) · [Journal](storage.md) · [Rust experiment](examples/harness/src/recovery.rs)

**Resume from the next decision the journal can justify.** A developer asks where Kaji rejects extra CLI arguments and which test covers it. The terminal disappears just after Kaji finds the exit code. On reopening, Kaji should show the first citation, look up the test once and finish the answer. If the connection disappeared while the model was responding, Kaji may need to ask before spending money again.

This proposal covers release A, a read-only local session. The [current CLI](../../apps/cli/src/main.rs) runs a scripted text program against a supplied input. The experiment below runs separately and uses no model account, daemon or remote worker.

## What the developer sees

Assume that the foreground owner exited along with the terminal. A new client first checks for a surviving owner. In A, another process may inspect a read-only snapshot but must reject a competing writer. An in-process client with a handle can subscribe after its last processed cursor. Cross-process attachment comes later with the daemon. If no owner survives, acquire exclusive ownership, open the journal, validate the selected branch and show the recovered state before starting new work. Follow the [admission contract](session-admission.md) when a reply was lost.

```text
Session 42    Inspect CLI arguments    Recovered at revision 4
✓ Found the rejection in src/main.rs
  Remaining read    Find the covering test in tests/cli.rs
```

The user can inspect the first result, stop, or continue. A view-only attachment never starts execution. A resume request carries the selected turn and expected revision. If another client already continued, refresh the view. The terminal and headless clients consume the same committed events. Each keeps its own display cursor.

If the last record is a provider reservation, show a different decision.

```text
Session 42    Waiting for confirmation of model attempt 2
Both reads are saved. The provider may have billed this request.
Check status    Stop here    Review a new attempt
```

Offer status lookup only when the original adapter supports it. Reviewing a new attempt shows the proposed route, possible duplicate charge and remaining budget. Require a deliberate decision before issuing it. Stopping leaves the unresolved usage visible. A reconnect, a model switch or a prompt cache hit never authorizes a resend.

## Choose where recovery lives

| Design | What restart requires | Consequence |
|---|---|---|
| Serialize the running loop and its provider conversation | Rebuild decoder state, pending futures, adapter-specific messages and tool ownership | A plausible transcript can still hide whether a call started or a receipt committed |
| Store accepted facts and derive the next action | Validate the log, fold it through the same reducer and reconcile external outcomes by identity | One recovery rule for terminal and library callers. Longer histories eventually need verified snapshots |

Choose the second design. Keep the [existing offline replay](../../packages/kaji-runtime/src/agent.rs) stable. Add the session driver inside `kaji-runtime`. The CLI owns argument parsing, presentation and exit codes. A single runtime owner chooses when to prepare a prompt, contact a provider or dispatch an action. Neither client writes rows directly.

For the first turn, a validated event prefix is small enough to replay in full. Keep the Rust interface narrow.

```rust
// Proposed types. The effective owner and branch are bound when opening the journal.
trait TurnJournal {
    fn load(&self) -> Result<(Revision, SessionView), StoreError>;
    fn append(&mut self, expected: Revision, facts: Commit)
        -> Result<Revision, StoreError>;
}
```

The reducer decides which transitions are legal. The journal checks the current head and owner inside the write transaction and commits the whole transition or none of it. A stale writer must reload before deciding again. The [command receipt layer](storage.md#commit-one-result) handles a lost client acknowledgment by looking up the caller, command ID and request digest. A stale revision by itself cannot identify a duplicate request.

Preserve Pi's branch and context reconstruction and Fabric's checked action descriptors as described in the [upstream comparison](harness.md#what-to-reuse-from-pi-and-fabric). Keep provider-specific continuation data behind the adapter. A guest and a direct call share the same tool dispatcher and settlement ledger.

## The seven restart decisions

Each row describes the last durable fact. An exit before a commit leaves the previous row in force. Before the initial user message commits, only the caller can supply the missing question.

| Revision | Durable fact | What the owner can do after resume |
|---|---|---|
| 1 | User question | Rebuild a bounded prompt and reserve attempt 1 |
| 2 | Attempt 1 reserved | Reconcile this attempt. No tool batch has been accepted |
| 3 | Assistant requested two searches | Check current access and the pinned source, then run slot 0 |
| 4 | Slot 0 returned the CLI rejection | Retain the citation. Dispatch only slot 1. Keep the partial batch out of the next prompt |
| 5 | Slot 1 returned the test | Project the complete exchange in slot order and reserve attempt 2 |
| 6 | Attempt 2 reserved | Reconcile this attempt. Keep both tool receipts even if the answer was lost |
| 7 | Answer committed | Render the saved answer. Repeated attachment adds no events |

### Resolving an uncertain model request

The [outstanding request report](../releases/inspect.md#check-an-outstanding-request)
reads one verified journal snapshot. It can locate the reservation after
queued input pushes it out of recent history. The [checkpoint test](../../packages/kaji-runtime/src/journal/writer.rs)
distinguishes missing counts from a zero report. The [restart test](../../packages/kaji-runtime/src/driver/restart_tests.rs)
checks that the second attempt never inherits usage from the first.

If the live owner sees shutdown after reserving an attempt but before
dispatch, it can still record that it never started the model. The
[cancellation tests](../../packages/kaji-runtime/src/driver/restart_tests.rs)
count dispatches for both reservation paths. They require zero through
reopen and duplicate delivery. Only an explicit resume starts a new attempt.
A crash before the `not_sent` and `stopped` commit leaves the original
reservation unresolved, as in revisions 2 and 6 above.

Plain resume leaves an uncertain attempt on hold. The operator can
[review and approve a replacement](../releases/inspect.md#review-a-replacement)
on the original binding. The [owner](../../packages/kaji-runtime/src/driver/mod.rs)
checks the next reservation against the session limit and enforces a
[recorded provider delay](providers.md#retry-and-fallback-policy). The
[journal](../../packages/kaji-runtime/src/journal/mod.rs) requires the
uncertain turn, attempt and current revision. The original reservation
continues to count against the budget. The usage report still flags it
for reconciliation after a successful replacement.

The [restart matrix](../../packages/kaji-runtime/src/driver/restart_tests.rs)
counts dispatches before and after a separate replacement decision at
both reservation cuts. The [CLI test](../../apps/cli/tests/inspect.rs) loses a
second reply in both modes and checks that an old decision cannot start
a third attempt. These tests use recorded replies.

Provider lookup, validated settlement and late cost reports remain open.
The following rules describe the target.

Pin the attempt ID, route and account scope, request digest, catalog revision and usage reservation before sending. Keep secrets out of the journal. Run inference outside the transaction. The owner accepts one validated terminal event for the current attempt. Preview text and partial tool arguments can never settle it.

On restart, look up the original request under the [original binding](provider-routing.md) where possible. A validated terminal reply can settle it once. If it is still running, wait or cancel through the same adapter. If the outcome is unknown, hold the reservation and ask for a decision. A replacement must close scheduling for the old attempt, allocate a fresh ID and pass current policy, context and budget checks. A late response can update cost evidence without dispatching tools or replacing a committed answer.

### Resolving a missing read

Recheck the grant, pinned descriptor and workspace identity before dispatch. A completed receipt is evidence for the snapshot it names. On source drift, mark affected citations stale and request fresh evidence under a new call ID. Never silently mix two revisions in the answer. Rebuild the prompt from complete eligible exchanges and revalidate [cache eligibility](prompt-cache.md) after any change.

A read may have run just before the process died. Repeating a proven immutable read can cost extra work. The invariant is one accepted settlement per slot. Writes, shell commands and external effects require their own [reconciliation policy](harness.md#sessions-and-interrupted-effects).

## Run the restart experiment

From the repository root, with the locked dependencies cached, run

```sh
forge test --no-llvm-fallback --offline --locked --manifest-path docs/planning/examples/harness/Cargo.toml \
  --target-dir target/harness recovery::
```

The [memory driver](examples/harness/src/main.rs) supplies the uninterrupted trace. The [SQLite test](examples/harness/src/recovery.rs) uses the same scheduling function. Each child exits without running Rust destructors immediately before or after one transaction commits. The parent opens the file, checks the exact event prefix and resumes from that state. At invocation the mock provider exclusively creates a file for the attempt and records its reply there. A second send for the same ID fails even if the driver discards the response. The file belongs to the test provider and stands in for a status lookup.

| Cases | Expected result |
|---|---|
| 10 ordinary exits | Match the full baseline after any necessary caller resubmission. Two accepted read receipts and one answer |
| 2 exits before committing the batch or answer | Block normal scheduling. Accept the original scripted reply and match the baseline |
| 2 exits immediately after reservation | No reply is available. Scheduling stays blocked until the test explicitly stops the turn |

A second test rejects a stale writer, a duplicate slot settlement and a missing journal row. These checks cover abrupt process exit with a single trusted turn, two compile-time source files and SQLite WAL. They do not simulate power loss, a real provider's status protocol, mutable worktrees or concurrent supervisors.

## What unlocks the next milestone

1. **Runtime parity.** Move the same cases to the library with typed session, branch and attempt IDs. Compare terminal and headless projections, including a second attachment at revision 7. Keep the existing `kaji run` output and exit codes covered.
2. **Real workspace.** Replace the two fixed searches with bounded grep and read. Change one file after revision 4, revoke access in a separate case and include an unrelated private sentinel. Require fresh citations on drift, zero dispatch after denial and zero sentinel bytes in model input.
3. **Storage parity.** Use separate databases for the SQLite reference and [embedded Turso candidate](turso.md#rust-implementation). Compare accepted prefixes and next decisions at the same interruptions. Add a lost command acknowledgment, a stale owner epoch and restore on a clean machine.
4. **Live qualification.** Test one opt-in [provider profile](provider-runtime.md) with streamed calls. Disconnect after the request leaves the process. Verify status recovery when supported and a visible decision otherwise. Count sends, usage and repeated reads separately. Keep edits and shell disabled until this gate passes.
