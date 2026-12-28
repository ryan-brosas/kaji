# The syn interpreter for interactive Rust programs

[Language comparison](native-code-mode.md) · [Agent loop](agent-loop.md) · [Core tools](core-tools.md) · [Run the tests](#run-the-tests) · [Loops and parallel reads](kaji-rust-1.md) · [Rust bytecode](rust-bytecode.md) · [Loop bytecode](loop-bytecode.md) · [Unified guest VM](unified-vm.md) · [General Rust frontend](guest-frontend.md) · [Guest type system](guest-types.md)

**Give agents a small, versioned Rust block with explicit suspension points.** Parse it with `syn`, check every expression against the current catalog and interpret an owned plan. Tool execution belongs to the harness. A normal interactive turn needs no generated crate, Cargo invocation or native code loading.

The earlier [two-call comparison](examples/native-guest/guest.rs) used synchronous method syntax for all backends. This proposal gives the interactive profile its own identifier, `kaji-rust/1`. It uses `.await?` to make fallible effects visible in source. Pin the profile in prompts, saved programs, cache keys and sessions. Keep the synchronous experiment separate. Reject a mismatched profile before any effects.

## What the model writes

This [exact block](examples/native-guest/async-guest.rs) locates the argument test and extracts the assertion independently. The exercise binds one immutable file, [tests/cli.rs](../../apps/cli/tests/cli.rs).

```rust
{
    let start = kaji.grep("fn rejects_extra_arguments").await?;
    let body = kaji.read(start, 3).await?;
    let check = kaji.grep("Some(2)").await?;
    let assertion = kaji.read(check, 1).await?;
    Ok((body, assertion))
}
```

The caller supplies an implicit async function returning `Result<(Page, Page), ToolError>`. Only the interior block comes from the model. Show the applicable signatures, permitted output type, resource limits and one short example in the prompt. Return a failed search through `?`. Do not silently substitute line one. In the production SDK represent a hit with an opaque file reference, snapshot revision and line number. A read uses exactly that revision or reports drift.

## Language contract

The first column distinguishes the straight-line fixture from the [A6 release contract](guest-release-a.md). A [separate language experiment](kaji-rust-1.md) exercises bounded loops, matching, a local collector and two concurrent lookups. The rows marked **tested** refer to the straight-line fixture only.

| Stage | Admit | Semantics |
|---|---|---|
| **Tested** | Immutable `let name = kaji.method(args).await?;` | One effect per statement, no shadowing, no stored future. Evaluate in order |
| **Tested** | String literal, positive integer literal, earlier local | `grep` takes a nonempty query up to 128 UTF-8 bytes. `read` takes a line register and a literal limit from 1 to 8 |
| **Tested** | Tail `Ok((a, b))` | Two distinct page locals. The SDK returns owned pages. A page cannot move twice |
| First release | Typed records, field selection, scalar equality, `if/else`, `match` on `Option` and `Result` | Both branches checked, exhaustive patterns and one common output type. Model missing data explicitly |
| First release | `for hit in hits`, `break`, `continue`, a bounded collector | Iterate an owned bounded list. Charge each iteration and limit accumulated results. No iterator callbacks |
| First release | `kaji.join2(...)` for independent reads | One special form accepting two immediate read requests. Preserve tuple order and record each effect separately |
| Defer | Mutation of local variables, references, generic functions, closures, recursion, arbitrary futures and traits | Require an ownership model and recovery semantics before expanding the profile |
| Reject | User items, attributes, macros, imports, external paths, casts, unsafe blocks, raw pointers, arbitrary method dispatch, open-ended loops and dynamic compilation | No implicit language fallback. Suggest an available tool or a supported construct |

Treat the profile as a Rust subset with its own static guarantees. The strongest compatibility check is to compile **reviewed fixtures** against a minimal Rust SDK in CI and compare results. The production worker never evaluates model code via `include!`. The fixture uses it only to compile a checked-in reference block.

## Frontend and type checking

Use [syn::Block](https://docs.rs/syn/2.0.119/syn/struct.Block.html) with the `full` and `parsing` features. Keep syntax trees local to the compiler. The typed plan should own its data and be safe to send across tasks.

1. **Limit and parse.** Check raw bytes before tokenization. Parse exactly one block with full input consumption. Bound tokens, AST nodes, nesting, literals and diagnostics. Put parsing under its own resource limits because node counting happens after parsing.
2. **Recognize shapes.** Require `Stmt::Local → LocalInit → Expr::Try → Expr::Await → Expr::MethodCall`. Check the receiver, method name, arity, attributes, qualified paths, generic arguments, binding pattern and absence of `let … else`. Match the tail expression separately. Reject unhandled nodes by default.
3. **Resolve names.** Reserve the host namespace, constructors and special forms. Maintain lexical scopes mapping identifiers to register, type, declaration span and ownership state. Resolve initializers before extending scope. Disallow ambiguous raw names and duplicates.
4. **Check signatures.** Project only permitted descriptors into a closed table. Infer literal types from the expected parameter, range-check constants and validate every local reference. Check a call as `Future<Result<T, ToolError>>`. Await consumes the future and `?` yields `T` or exits with the original tool failure. Reject a future crossing an ordinary binding.
5. **Track moves.** Distinguish copyable scalars from owned collections. A hit ID can be copied, subject to authorization on use. Moving a page into the output consumes it. At branch merge, a value remains usable only if initialized and available on every incoming path. Reject a loop that can move an outer value twice.
6. **Check effects.** Annotate each call with action ID, descriptor generation, effect class and maximum output. Compute sequential cost by addition, branch cost by maximum and bounded loop cost by multiplication with checked arithmetic. Reject a plan outside its budget. Retain runtime metering for data-dependent costs.
7. **Verify before dispatch.** Resolve output types and all branches, including unreachable ones. Verify register definitions, control flow, operand types, destinations and suspension points on loading a plan. Never run the first call while checking the last.

For `kaji.read(body, 1).await?` report the argument span, expected `LineRef`, actual `Page` and the declaration of `body`. Suggest the in-scope hit `start`. Keep diagnostics structured and bounded. A correction receives a new plan identity. No automatic repair may reuse a prior approval.

### Example registers

| PC | Operation | Input | On success |
|---|---|---|---|
| 0 | Grep | Query constant 0 | `r0: LineRef` |
| 1 | Read | `r0`, limit 3 | `r1: Page` |
| 2 | Grep | Query constant 1 | `r2: LineRef` |
| 3 | Read | `r2`, limit 1 | `r3: Page` |
| 4 | Return | Move `r1` and `r3` | One projected pair |

The fixture stores instructions as a Rust enum and derives the next slot from the count of completed values. That works for straight-line code. With branches or loops use an explicit block and instruction pointer, live registers, iterator state and monotonically assigned invocation ordinal. A repeated instruction in a loop needs a fresh operation identity.

## Async tools without serializing futures

Keep `step(frame, plan)` synchronous. Run pure instructions until a bounded quantum expires or the VM yields `Call`, `Complete` or `Fail`. A Rust task in the supervisor owns real async work. The guest frame holds typed values and a pending ticket. Persist neither a Tokio task nor a channel receiver.

1. The owner checks the active attempt, plan, cancellation latch and available budget. Reserve cost and atomically record the ticket and suspended frame.
2. Resolve the action in the host, validate arguments and recheck the live grant. Obtain approval where required. Persist the start before invoking the operation. A denial settles the ticket with a typed refusal.
3. Submit via a bounded queue. Use a supervised Tokio task for each admitted call. Route results by run, ordinal and operation ID. A closed channel or panic triggers reconciliation for started work.
4. Validate the receipt against the descriptor and pending destination. Commit its outcome, charged usage and next frame together. Repeated identical receipts return the original acknowledgment. A conflicting receipt pauses the run. A stale receipt cannot wake another continuation.
5. On success install the value and advance. On a known tool error unwind `?` with a scoped failure. Preserve prior effects. If the outcome is unknown, wait for reconciliation before making any assertion about success or failure.

Keep sequential awaits sequential. An explicit join can reserve two read slots on the same immutable snapshot. Even if the second completes first, return results by source order. On failure stop new admissions and account for the sibling. Disallow writes and shell commands in a join. Avoid speculative parallelism because the first `?` can prevent all later effects.

[Steering](agent-loop.md) is applied at the next model request boundary. A guest suspension is a place to check cancellation and revocation. It does not insert new model instructions into a running program. Stop closes admissions, signals supervisors and continues collecting late evidence. Resume requires a fresh decision when prior effects are uncertain.

## Sandbox boundaries

Assume source, tool arguments, workspace content and worker messages are untrusted. Parsing and type checking reduce mistakes. Authorization and isolation remain independent requirements under the [security plan](security.md).

| Boundary | Minimum policy | On failure |
|---|---|---|
| Compiler | Unprivileged worker, no checkout or credentials, fixed input channel, bounded source, memory, stack and CPU | Stop compilation with zero admissions |
| Interpreter | Fresh state per invocation, no ambient filesystem, network, process creation or host pointers. Count instructions, heap, nesting and emitted bytes | Trap, preserve already admitted operations and reconcile |
| Host bridge | Private framed channel, bounded frames and outstanding calls. Bind run identity from the connection. Validate action and data against the live catalog | Deny malformed requests and close a misbehaving worker |
| Tool service | Independently enforce file handles, worktree policy, command consent and process isolation | Reject unsupported effects before starting them |
| Supervisor | Independent wall deadline, cancellation, process cleanup and receipt storage | Report incomplete cleanup or unknown effects explicitly |

For initial Linux deployment evaluate a dedicated process with isolated mounts, denied networking, restricted descriptors, resource limits and a minimal syscall policy. Require an isolation probe before enabling untrusted programs. If the OS cannot supply the selected policy, leave guest execution disabled. A worker cannot grant itself permission by presenting valid bytecode. Direct tools still use their own grants.

**Proposed starting limits for evaluation** are 8 KiB of source, 512 syntax nodes, depth 32, 16 host calls, two in-flight reads, 64 KiB aggregate guest-visible tool data and 8 KiB final output. Test these against the [evaluation corpus](evals.md). Charge variable work by bytes and items, including formatting, collection growth and IPC. Use separate limits for compiler and interpreter processes. Keep human approval time distinct from computation while respecting the absolute assignment expiry. These limits are planning assumptions. The small exercise enforces a narrower subset.

## Recovery journal

Reuse [session storage](storage.md). Keep a checkpoint version, language and compiler versions, source and plan digests, catalog generation, branch and attempt, workspace identity, writer epoch, next instruction, typed live values or evidence references, remaining fuel, deadline, stop state and pending operation IDs. Keep secrets and OS resources out of the record.

Use a unique key over invocation and ordinal for each intent. Store its normalized argument digest, original binding and status. Keep the host's operation ID stable across recovery. Fence competing owners with a writer epoch, while allowing the current owner to reconcile a receipt for the original operation under explicit checks. Revalidate any loaded frame before indexing registers or dispatching. A stale, corrupt or incompatible checkpoint yields a visible recovery decision.

| Last durable fact | Restart action |
|---|---|
| Checked plan, no pending call | Verify plan and authority, then continue within remaining budget |
| Suspended with reserved ticket, no start | Recheck target and approval. A single owner may claim dispatch if the log proves no start occurred |
| Started read without receipt | Check the host operation store first. Retry only an explicitly repeatable read on the original authorized snapshot |
| Started write or shell command without receipt | Mark outcome unknown. Inspect the original operation and workspace. Never rerun solely because the worker vanished |
| Outcome at host, frame still waiting | Import the matching receipt and advance once under a revision check |
| Advanced frame, duplicate outcome | Compare against stored receipt. Preserve fuel and register state |
| Failure or stop | Keep the terminal or held state. Capture late receipts separately without launching new work |
| Final value committed | Deliver by cursor. Never reexecute the block to recreate display text |

For example, after the first grep completes and the first read starts, the saved state contains `r0`, a pending slot 1 and six remaining call credits in the exercise. Reopening it must wait for slot 1. A valid page receipt fills `r1` and enables the second grep. A stale slot 0 response cannot fill `r1`. A changed file revision requires a new plan. The design guarantees one accepted outcome per operation. External effects can remain uncertain after a crash.

## Run the tests

From the repository root with stable Rust, fetch locked dependencies once and run the [interpreter fixture](examples/native-guest/tests/interpreter.rs).

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge test --no-llvm-fallback --locked --offline --manifest-path "$manifest" --target-dir target/native-guest --test interpreter
```

The fixture compiles the reviewed guest with Rust as a reference and checks the same block with `syn`. The interpreter uses a single-threaded Tokio runtime, spawned host tasks and one-shot replies. It serializes a frame to JSON and restores it while each request is outstanding. Eight tests cover SDK parity, whole-block rejection, stale and mistyped receipts, cancellation, budget and source identity, revocation, duplicate dispatch and error propagation.

The fixture supports at most 2,048 source bytes, eight sequential calls and two specific tool signatures. It stores source text and small pages directly. The run ID is fixed. The simulated restart retains the host and receiver in memory. It does not implement a durable store, multi-writer fencing, untrusted frame loading, real file permissions, process isolation, parallel joins or mutations.

## Implementation gates

1. Generate descriptors and prompt signatures from one registry. Keep a corpus of accepted and rejected blocks. Compare reviewed successes against a real Rust SDK, including error paths and effect order.
2. Add branch, ownership and bounded iteration tests. Require zero dispatch on every invalid path. Benchmark compile latency, generated token count, correction turns and task success against direct tools.
3. Move host work behind the sandboxed bridge. Test stale catalogs, forged tickets, worker shutdown, receiver loss, revoked grants, tool panics and output exhaustion.
4. Persist frames and intents in SQLite. Kill a subprocess on each side of every commit and receipt. Require identical visible results or an explicit unresolved state after restart.
5. Introduce approved edits only after proving the above on reads. Test a crash after publishing a file and before recording success. Add shell execution last, with independent descendant cleanup.
