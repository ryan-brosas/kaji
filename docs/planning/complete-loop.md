# The first complete Rust harness loop

[Planning index](README.md) · [Core harness](harness.md) · [Restart protocol](local-recovery.md) · [Run the experiment](#run-the-experiment) · [Delivery gates](delivery.md)

**A developer should be able to ask a repository question, watch Kaji inspect the code, interrupt it, and resume with the same evidence.** The first release needs one local session owner, one streaming provider and three read-only actions. A Rust application and the CLI should be able to run that same session.

The [production CLI](../../apps/cli/src/main.rs) already runs a bounded JSON text program offline. Keep `kaji run` and its [compatibility tests](../../apps/cli/tests/cli.rs) intact. The [integration experiment](examples/harness/src/inspect.rs) below runs in the planning workspace. It connects a scripted stream, a file on disk, a checked Rust block, context projection and a SQLite journal. Live inference and the general guest VM still need qualification together.

## A question that exposes the difference

After finding the [CLI test](../../apps/cli/tests/cli.rs), ask **“Does `rejects_extra_arguments` check stderr or only the exit code?”** The answer depends on the whole test body. A search hit on the function name alone cannot settle it.

The workspace for this exercise binds one file, `tests/cli.rs`. The first action locates the function. Its result supplies the starting line for the next action. Direct mode sends the hit to the model so it can request the body. In code mode the model can express the dependency in one `fabric_exec` call.

```rust
{
    let line = kaji.grep("fn rejects_extra_arguments").await?;
    let page = kaji.read(line, 3).await?;
    Ok(page)
}
```

The host returns the three lines beginning at the match. The test asserts that `--help extra` exits with code 2. It makes no assertion about stderr. The answer should link to that test, without inferring what the CLI actually prints from an assertion it never makes. If the closing brace falls outside the page, fetch more evidence before claiming an assertion is absent.

### The same question through both routes

| Step | Direct tools | Checked Rust |
|---|---|---|
| First model request | Ask for a literal search | Submit the block above |
| Search receipt | Settle the first outer call with the matching line | Save the line in the guest continuation. Keep the outer call open |
| Next decision | Send the completed exchange to the model. It asks for a page | Resume at the dependent read using the saved line |
| Page receipt | Settle the second outer call | Finish the guest and settle its single outer call with the page |
| Last model request | Include both completed exchanges | Include the guest request and its one result |
| Answer | Cite the test and explain the assertion | Cite the same evidence |

Use direct tools for a single lookup or a decision that benefits from model judgment. Use a program for bounded data dependencies the agent can state up front. If two independent searches fit in one direct batch, both routes may take the same number of model requests. Evaluate them on the same tasks before choosing a default.

## Who owns the turn

Two designs fit the current repository.

| Design | Implementation | Cost of recovery |
|---|---|---|
| Extend `Provider::next` into a provider-owned loop | Each adapter streams, executes callbacks and reconstructs its own message list | Switching providers or reattaching the CLI requires recovering scheduler state from protocol-specific messages |
| Put a durable turn driver in `kaji-runtime` | Adapters stream typed proposals. The driver admits actions and reduces recorded outcomes. Clients observe the journal | One ordered writer and an explicit recovery decision for each external effect |

Choose the second design. Preserve the [existing replay provider](../../packages/kaji-runtime/src/agent.rs) for offline programs. Its two-call limit counts provider calls. In the interactive driver, a **turn** starts with user input and can include several model attempts, outer calls and nested operations. Account for those quantities separately.

```mermaid
flowchart TD
    Client[Terminal or Rust caller] -->|command and expected revision| Owner[Turn owner]
    Owner <-->|load and compare-and-append| Store[(Local journal)]
    Store -->|committed events after cursor| Client
    Owner -->|selected branch and grants| Context[Context projection]
    Context -->|bounded request| Owner
    Owner -->|reserved attempt| Provider[Provider adapter]
    Provider -->|draft deltas| Client
    Provider -->|normalized terminal| Owner
    Owner -->|admitted direct call| Dispatch[Action dispatcher]
    Owner -->|checked program| Guest[Guest interpreter]
    Guest -->|suspend on action| Dispatch
    Dispatch -->|typed outcome and evidence| Owner
    Owner -->|committed settlement| Guest
```

Start with modules in one library. Keep the owner in the foreground process for local use. A daemon can host the same owner later. The CLI should have no dependency on a Hub, remote worker, external agent or cloud database.

### Rust interfaces and ownership

This sketch expresses the lifecycle for both clients. The [release A public interface](rust-architecture.md#public-rust-interface) makes the sendable futures, feed types and snapshot recovery explicit. The [implementation sequence](release-a.md) assigns each boundary to a change and a verification step.

```rust
enum Command {
    Ask { text: String },
    Steer { turn: TurnId, text: String },
    FollowUp { text: String },
    Stop { turn: TurnId },
    Resume { turn: TurnId, expected: Revision },
}

trait SessionHandle {
    async fn submit(&self, id: CommandId, command: Command)
        -> Result<CommandReceipt, SubmitError>;
    fn subscribe(&self, after: Cursor) -> EventStream;
    fn previews(&self) -> PreviewStream;
}
```

These signatures sketch the contract. A command receipt confirms admission. The final turn outcome arrives through the committed stream. Subscribing twice must have zero execution effects. A client that loses a submission response retries the same command ID and payload. Reuse with a different payload fails.

| Module | Owns | Does not decide |
|---|---|---|
| `session` | Branch ancestry, command receipts, ordered facts, owner epoch and compare-and-append | Whether to call a model |
| `driver` | Admission, attempt and operation identities, queues, deadlines, stop and the next decision | Provider wire format |
| `context` | Visible exchanges, memory selection, evidence validity, omissions and token fit | Whether a tool may run |
| `model` | Protocol conversion, stream decoding, terminal validation and normalized usage | Tool authority or a second attempt |
| `guest` | Source checking, verified instructions, remaining fuel and suspended frames | Filesystem or network access |
| `actions` | Descriptor validation, current grants, scoped workspace operations and typed receipts | Whether a receipt starts another model request |

Use a bounded Tokio command channel, a separate stop signal, supervised tasks and a reliable completion path. The owner serializes decisions. Provider I/O, guest evaluation and filesystem work happen outside the journal transaction. A slow renderer can miss draft deltas and catch up on durable events by cursor. Reserve completion capacity before launching work so a full preview queue cannot prevent settlement.

## From input to a cited answer

### 1. Freeze a legal request

Resolve session, branch, turn and actor. Acquire the local writer lease or attach to the existing owner. Snapshot the workspace identity, catalog revision, route, policy revision and pending steering. The resulting preparation key protects work done outside the writer. If a user steers while a prompt is being prepared, discard the obsolete unsent view. A queued follow-up can wait without invalidating the current question.

Build a [context projection](context.md#building-one-model-request) from the selected branch. Include stable system instructions and authorized schemas, the user question, complete assistant exchanges, and only the excerpts needed for the next decision. Record why each item was included or omitted. Keep raw artifact bytes, approval records, hidden provider fields and unrelated workspace text out of shared memory.

Calculate the input allowance from the model window after reserving output, protocol overhead and a safety margin. Count the rendered request with the selected adapter. If it exceeds the allowance, remove optional retrieval, shorten excerpts with explicit continuations, then [compact complete exchanges](cache-compaction.md). Preserve pending operations and the newest user instruction. If the mandatory content still cannot fit, stop before creating an attempt. A [cache hit](prompt-cache.md) affects accounting and latency. It cannot expand the window or authorize reuse of revoked evidence.

### 2. Reserve, stream and admit

Start with a scripted adapter for repeatable tests and an opt-in [native DeepSeek profile](deepseek-provider.md) for live qualification. Resolve the selected route and account through the [provider registry](provider-runtime.md). Bind the approved endpoint, model revision and credential reference. Keep credentials inside the broker.

Commit the reservation with the preparation key, request digest, budget hold and attempt ID. Only its successful owner may send. On the live route decode transport bytes, UTF-8, SSE records and provider deltas in order. Tag every normalized event with the attempt ID. Treat previews as provisional. The [stream assembler](examples/providers/src/lib.rs) keeps a call provisional until the response finishes.

```text
Start(slot 0, wire-1) → Delta("{") → Delta(rest of JSON) → End(0)
    The argument buffer is complete. Zero actions are eligible.
Finish
    The adapter yields a candidate. Check every call and commit the decision.
```

For a real adapter, require a supported terminal reason, consistent final blocks and all required call identities. Preserve usage-only frames and represent missing usage as unknown. A valid call next to an invalid sibling cannot run. Reject duplicate keys, unknown fields, invalid bounds and out-of-catalog tools. A known rejected terminal can return a bounded diagnostic to a permitted repair attempt. A truncated stream with uncertain acceptance needs reconciliation. Keep the two outcomes distinct.

A switch to another model requires a fresh binding and context projection. Check residency, account, tool support, budget and provider-specific continuation rules again. Never resend an uncertain request merely because a fallback route is healthy. See [routing and fallback](provider-routing.md).

### 3. Dispatch the same operations from either route

Freeze the public tool descriptors and render direct JSON schemas and Rust declarations from that catalog. The model supplies arguments. The owner supplies scope, grants, budget, deadline and workspace identity. Start with [find, grep and read](core-tools.md#read-find-and-grep).

| Operation | Stable input | Evidence for the next step |
|---|---|---|
| `find` | Authorized root, bounded glob, cursor | Ordered candidate paths and a completeness flag |
| `grep` | Authorized path set, literal pattern, result cap | Scoped hits with source revision, line and byte range |
| `read` | A validated hit or scoped path, base revision, offset and limit | Bounded text, exact span, revision and continuation |

Recheck authorization when dispatching and before sharing stored evidence. Use a confined workspace and handle-relative access under the [filesystem policy](core-tools.md#filesystem-boundary). Distinguish a confirmed miss from incomplete scanning, denied access, cancellation and source drift. For this example a stale line number can silently read the wrong function. On drift, invalidate affected citations and schedule a fresh search under a new operation ID.

The experiment has a single file and uses a one-based line number. The runtime should bind that number to a host-issued hit with the workspace identity and revision. Keep the guest unable to forge a hit for another path. A call's model-visible excerpt, display preview and privileged evidence reference have different audiences and limits.

### 4. Suspend a checked program

Register `fabric_exec` as one outer tool with an explicit `kaji-rust/1` profile. Give the model the enabled signatures, result types, allowed control flow and resource limits. The source is data. The host parses it with `syn`, checks the entire block, verifies capabilities and lowers it into a resumable plan. The experiment's [two-operation checker](examples/native-guest/src/lib.rs) requires both `.await?` expressions, checks binding flow and permits a literal page limit from 1 to 8. It rejects the synchronous comparison profile.

For the full language, use the [recursive frontend](guest-frontend.md), [resource checks](guest-resources.md) and [unified VM](unified-vm.md). Keep the small checker as a conformance example. The production host should have one active compiler and no path for arbitrary Rust compilation, macros, native plugins or direct guest I/O.

1. Assign a stable outer call ID. Preserve the provider wire ID for the eventual result. Bind the guest source digest, compiler profile, verified image, catalog and starting credits.
2. At the first suspension, commit the typed frame and grep intent together. Assign a child operation ID from the outer call and dynamic invocation ordinal. A loop may revisit the same source location. A source span alone cannot identify an operation.
3. Dispatch grep through the same action module as a direct request. Commit its receipt, remaining credits and the next frame together. Only then make the dependent read runnable.
4. Revalidate the saved hit and grants. Settle the read and project the page into a single outer result. Keep the grep receipt available to the inspector. The provider receives one tool result matching the original wire ID.

Bound attempts, admitted outer calls, nested operations, guest fuel, heap, scanned bytes and model-visible bytes independently. Charge each real operation once, including a nested read. A rejected program costs validation work and zero dispatched tools. A failed guest keeps earlier receipts. Returning diagnostics for a repair attempt must preserve the original operation history.

### 5. Rebuild context and finish

For a direct call, append a matching result to each accepted call in declaration order. For a guest, wait for the outer settlement. An incomplete batch stays out of the next request even if one result is already available to the terminal. Apply steering at this boundary, recheck evidence visibility and prepare the next model attempt.

The final model message cites the test. Require a reference to the current authorized span before treating the citation as verified. A matching line alone cannot establish a semantic claim. Preserve the model answer, its evidence links and measured usage. Promote follow-ups only after this turn is idle. Reattaching a client at the final cursor must produce no model sends or tool calls.

## Restart, cancellation and ownership

The [reference journal](examples/harness/src/journal.rs) uses a single SQLite file per test turn. It checks ordered sequence numbers, validates proposed transitions against the locked prefix and compares the expected revision inside a short immediate transaction. The [runtime storage design](storage.md) adds command deduplication, branch ancestry, owner fencing, artifacts and an outbox. Run the same tests against [embedded Turso](turso.md) before changing the reference engine.

### What survives a restart after grep

The following revisions are specific to the integration experiment. They differ from the [earlier two-search trace](harness.md#the-integration-trace), where both searches were independent.

| Revision | Direct route | Guest route |
|---|---|---|
| 1–3 | Question, attempt 1, accepted grep call | Question, attempt 1, accepted checked program |
| 4 | Saved hit completes the outer exchange | Saved hit supplies the suspended read |
| 5 | Reserve attempt 2 with the hit | Commit the page and derive the complete outer result |
| 6 | Accept the requested read | Reserve attempt 2 with the page |
| 7 | Commit the page | Commit the answer |
| 8–9 | Reserve attempt 3 and commit the answer | Already terminal |

If the process exits at revision 4, both routes can reuse the same hit. The direct driver must ask for the next call. The guest already knows what to do. The experiment reconstructs this continuation from the checked plan and the saved hit. A production frame additionally needs live values, the program counter, pending operation IDs and remaining budgets.

| Failure or command | Durable decision | Safe continuation |
|---|---|---|
| Stream ends after valid-looking JSON without a terminal | Keep the attempt unresolved | Check the original provider or ask for a decision. Never dispatch the draft |
| Terminal contains a bad program | Record rejection and bounded diagnostic | Allow a budgeted correction with fresh identity |
| Process dies after starting a read but before receipt | Reconcile the operation | Repeat only a proven safe read on the same authorized snapshot |
| User revokes read permission after the page is saved | Withhold the excerpt from subsequent requests | Rebuild an eligible view or pause with the reason |
| User presses stop during a guest await | Close admissions, persist the stop, cancel scoped work | Preserve late verified receipts. Prevent new dispatch and hold follow-ups |
| Terminal disconnects | Advance no execution state on disconnect alone | Reattach to a surviving owner or recover locally if it exited |
| Old owner submits a completion | Reject the obsolete epoch and retain useful audit evidence | Let only the active owner schedule new work |

The [agent-loop rules](agent-loop.md#stop-and-recovery) govern races. A cancelled future cannot prove that an external effect stopped. Use [the local recovery protocol](local-recovery.md) for uncertain sends. Release B adds approved edits and test commands with separate effect receipts, workspace preconditions and reconciliation.

## Run the experiment

Run from the repository root with the locked dependencies cached.

```sh
manifest=docs/planning/examples/harness/Cargo.toml
forge test --no-llvm-fallback --offline --locked --manifest-path "$manifest" --target-dir target/harness inspect:: -- --nocapture
forge test --no-llvm-fallback --offline --locked --manifest-path "$manifest" --target-dir target/harness
```

The [integrated tests](examples/harness/src/inspect.rs) create a private test workspace containing a copy of [the CLI test file](../../apps/cli/tests/cli.rs) and an unrelated sentinel. The script sees only serialized prompt data and its fixed response program. The fixture reads a real file for grep and read, rejects drift, limits page bytes and checks that the sentinel never appears in a provider request. It reopens SQLite on each tick. A separate child exits immediately after committing revision 4, and the parent finishes from disk for each route.

The checked-in question and source formatting produced these measurements.

| Route | Scripted provider sends | Logical tool actions | Total serialized prompt bytes | After reopening at revision 4 |
|---|---:|---:|---:|---|
| Direct | 3 | 2 | 679 | Two sends and one read |
| Checked Rust | 2 | 2 | 521 | One send and one read |

The measured bytes sum the fixture's JSON prompts. They exclude real protocol framing, schemas and provider-specific tokens. File checks for drift add I/O outside the two logical actions. The one fewer send comes from encoding a known dependency. This single case cannot predict live cost, latency or accuracy.

The eight integration tests cover parity, process exit, incomplete streams, invalid guest flow, wrong syntax profile, drift or revocation before read, revocation after read and a context budget too small for the next request. The separate [restart matrix](local-recovery.md#run-the-restart-experiment) exercises both sides of seven commits on the original fixed-batch reducer. The integrated test exercises a single process interruption point on each route.

## From the experiment to release A

| Change to ship | Evidence required |
|---|---|
| Move the command handler, reducer and action records into `kaji-runtime` | [Compare terminal and embedded sessions](harness.md#compare-terminal-and-embedded-sessions) across a complete run and a stop and resume. The current offline replay tests still pass |
| Connect the real workspace dispatcher | Start from an unknown repository layout. Find both the CLI branch and its test, detect a distractor and handle a changed source without leaking private bytes |
| Host the full guest interpreter | Run this dependent read through the shared VM, then a bounded loop and a parallel pair. Reject invalid programs before I/O. Restore frames and budget counters after every suspension |
| Extend the durable matrix | Interrupt the integrated paths around every commit. Inject a stale epoch, duplicate completion, denied read and interrupted model send. Verify one accepted settlement per operation |
| Qualify one live streaming route | Use an opt-in, approved test project. Verify [the binding's terminal and usage shape](read-path.md#stream-boundary), split frames, stop, reconnect, failed authentication and recovery. Record actual sends, tokens, first useful output and evidence quality |
| Decide the default tool surface | Run [paired evaluations](evals.md) across independent searches, dependent reads and ambiguous tasks. Require equivalent correctness and permissions before rewarding fewer round trips |

Reuse Pi's session projection, streaming lifecycle and steering behavior. Reuse Fabric's prepared action catalog, checked program boundary and bounded result projection. The [pinned upstream map](harness.md#what-to-reuse-from-pi-and-fabric) lists the reference code and regression cases. Keep ownership of authority, durable decisions and execution in Rust.
