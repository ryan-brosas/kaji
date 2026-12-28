# From syn to resumable kaji-rust/1 bytecode

[Language](kaji-rust-1.md) · [Interpreter](syn-interpreter.md) · [Agent loop](agent-loop.md) · [Run the experiment](#run-the-experiment) · [Loop bytecode](loop-bytecode.md) · [Unified guest VM](unified-vm.md) · [General Rust frontend](guest-frontend.md)

**Compile the whole Rust block before admitting a tool.** Use a typed register plan with explicit branches, ownership transfers and suspension points. Verify the encoded instructions independently. A single VM step runs pure instructions until it needs a host result, reaches a scheduling limit or terminates.

The [compiler experiment](examples/native-guest/tests/bytecode.rs) implements this for a small read-only profile. The production design extends the same model to loops and joins. It belongs in the local Rust harness. Neither a live provider nor a remote worker is needed to test the compiler.

## One block, two execution paths

The [guest](examples/native-guest/bytecode-guest.rs) runs against the [recorded CLI fixture](../../tests/fixtures/inspect/repo/tests/cli.rs), where line 28 starts `rejects_extra_arguments`. Here `read` returns a single owned line and `exists` searches for a literal. These simplified test signatures stand in for the versioned catalog.

```rust
{
    let fallback = kaji.read(1).await?;
    let found = kaji.exists("fn rejects_extra_arguments").await?;
    let page = if found {
        kaji.read(28).await?
    } else {
        fallback
    };
    Ok(page)
}
```

The first read is unconditional. It can fail and it costs a tool call, so the compiler cannot move it into the false branch as an optimization. The third call only runs on the true branch. If the last line changes to `Ok(fallback)`, the compiler must reject the program before the first read. The false branch already transferred ownership of that value.

## Pass boundaries

| Pass | Owned output | Required checks |
|---|---|---|
| Parse | Temporary `syn::Block` with source locations | Bounded source, complete parse and one block |
| Resolve | Local IDs, host action IDs and source spans | Lexical scope, reserved names, allowed syntax and action generation |
| Type and effect check | Typed expressions, result types and effect classes | Check all arms, signatures, result propagation, output contract and resource bounds |
| Lower | Basic blocks with typed registers and terminators | Explicit evaluation order, merge destinations and suspension edges |
| Analyze | Availability and live-register sets per edge | Move safety, definite initialization, branch convergence and checkpoint shape |
| Assemble | Constant pool, register types, fixed-width instructions and source map | Relocate branch targets and reject overflow |
| Verify | Privately constructed `VerifiedProgram` | Decode independently, repeat structural and ownership checks, bind the expected profile |
| Execute | Durable frame transitions and typed requests | Charge work, check cancellation, authorize effects and reconcile receipts |

In the fixture `Builder` combines resolution, type checking and lowering. Ownership is enforced in the final verifier. In production, run the analysis on typed IR first for better source diagnostics and repeat it on loaded bytecode. Keep syntax trees and compiler spans out of runtime state.

## Lowering the Rust syntax

Use [syn statements](https://docs.rs/syn/2.0.119/syn/enum.Stmt.html) and [expressions](https://docs.rs/syn/2.0.119/syn/enum.Expr.html) as input. Match allowed forms explicitly. The guest supplies a block. The harness supplies the implicit function signature and tool namespace.

- **Local binding.** Resolve the initializer before introducing the name. Allocate an owned `LocalId` with a declaration span. Emit a copy for a copyable value or a move for an owned one. Reject unsupported binding modifiers and aliasing.
- **Call.** Peel `Expr::Try → Expr::Await → Expr::MethodCall`. Resolve the receiver and method against the catalog, then check arguments in source order. Lower `await` to a suspend point. Lower `?` to a success continuation and an error exit. The fixture fuses both into the read opcodes.
- **Conditional.** Require a boolean condition. Emit a conditional edge, lower each arm and require equal result types. Each predecessor transfers its result into one merge register. Patch the jump over the alternate arm. Bind the result only after the merge.
- **Return.** Check the declared output type and move it into a terminal value. Any unwinding releases local handles and preserves the host's receipts.

A production IR can use block parameters to express merges. The following is equivalent to the example, with the two initial assignments folded for readability.

```text
entry:
    fallback: Page = await_try read(1)
    found: Bool = await_try exists(pool[0])
    branch found, hit, miss
hit:
    selected: Page = await_try read(28)
    jump finish(move selected)
miss:
    jump finish(move fallback)
finish(value: Page):
    return move value
```

Each `await_try` above has an implicit terminal error edge. For the general compiler split at suspension and add a typed resume block whose only external input is a verified receipt. A normal jump cannot enter it. When lowering block arguments to edge moves, split critical edges and schedule parallel assignments with a temporary for cycles. Do not let one predecessor overwrite another source before it is read.

## The actual instruction image

The fixture emits four bytes per instruction, `[opcode, A, B, 0]`. The program counter counts instructions. A separate type table uses 0 for `Bool` and 1 for `Page`. Constant 0 holds the search string. The following trace is for the checked-in source.

| PC | Decimal bytes | Meaning |
|---|---|---|
| 0 | 1 0 1 0 | Suspend for line 1 into r0 |
| 1 | 3 1 0 0 | Move r0 into r1, the fallback |
| 2 | 2 2 0 0 | Suspend for existence of constant 0 into r2 |
| 3 | 4 3 2 0 | Copy r2 into r3 |
| 4 | 5 3 8 0 | Jump to 8 if r3 is false |
| 5 | 1 4 28 0 | Suspend for line 28 into r4 |
| 6 | 3 5 4 0 | Move r4 into merge register r5 |
| 7 | 6 9 0 0 | Jump to 9 |
| 8 | 3 5 1 0 | Move r1 into merge register r5 |
| 9 | 3 6 5 0 | Move r5 into r6, the page |
| 10 | 7 6 0 0 | Return r6 |

This is 44 instruction bytes plus the type table and constant pool. The true path requests tools at PCs 0, 2 and 5. The false path requests only 0 and 2. A source map should associate each PC with the original expression span and each generated edge with its enclosing construct. Expose this trace in diagnostics without exposing raw private tool values.

Keep this encoding experimental. Before storing shared artifacts define a versioned header, profile, compiler revision, catalog and source digests, section lengths, resource requirements and an explicit integer encoding. Bound lengths before allocation. Reject unknown required features. Never persist Rust enum memory layouts. Treat cached bytecode as untrusted input.

## Ownership as data flow

The fixture tracks two bitsets per instruction. `available` contains registers initialized and still owned on **every** incoming path. `defined` contains registers assigned on **any** incoming path. At a merge intersect availability and union definitions. A destination must be fresh on every path. Sources must be available with the right type.

| Operation | Transfer |
|---|---|
| `COPY d, s` | Require a copyable source. Define d and retain s |
| `MOVE d, s` | Require an owned source. Clear s and define d |
| Tool success | Define the destination only on the success edge |
| Tool failure | Exit via `?` or transfer a typed error into a handler |
| `RETURN s` | Require a live owned page and terminate |

At PC 9 both paths have defined r5. Register r1 still exists on the true path but was moved on the false path. Its use after the merge is invalid. Conversely, moving r1 in both mutually exclusive arms is legal because each path consumes it once. Report the original binding, consuming arm and invalid later use together.

Availability differs from liveness. Compute backward liveness as `uses ∪ (live_out − definitions)`, with successor requirements translated through block arguments. At suspension persist only values needed after resumption, plus pending operation metadata and mandatory cleanup state. For example, r1 must survive the existence check but can be dropped on entry to the true arm. No reference into a temporary VM buffer may cross a suspension.

The fixture allows only forward edges, so instruction order is a topological order. Reject backward jumps in this format. General loops need a worklist that revisits successors until their incoming states stabilize. Reinitialize iteration-local registers on the loop-entry edge. Do not reset outer ownership or fuel. Treat loop-carried values as explicit block parameters. A move of an outer value is legal only if every continuing path supplies an appropriate replacement or exits before the back edge.

## Extending the control-flow graph

The [collection and join example](kaji-rust-1.md) now has a [specialized loop VM](loop-bytecode.md). The shared compiler should use the following general constructs.

| Source | IR strategy | Check at verification |
|---|---|---|
| `for x in xs` | Consume xs once. Header receives cursor and accumulator. `Next` branches to body with x or exit with finished state | Finite input bound, cursor advances, fresh iteration locals, charged back edge |
| `continue` and `break` | Exit scopes down to the nearest loop and jump to its latch or exit | No dangling handles or references to dropped locals |
| `match result` | Switch on the outer tag. Extract payload only in a matching successor. Repeat for nested tags | Exhaustive alternatives and compatible merge types |
| `out.push(hit)?` | Consume hit and thread the updated collector through the next block | Exclusive owner, element type, count and byte budget |
| `join2(a,b).await?` | One group reservation, two child tickets and an ordered resume tuple | Both reads independently authorized, no dependent arguments, one settlement per lane |

Use a bounded checked sum for sequential effects, maximum for conditional arms and multiplication by the iteration bound for loops. Reject overflow. Charge variable-cost instructions such as copying strings separately from dispatch fuel. Never optimize a second identical effect away solely because its arguments match. A guest may intentionally observe a later workspace state.

## Async suspension and recovery

Keep VM execution synchronous between yields. A host task owns async I/O. The VM retains a serializable continuation. A tool opcode charges fuel once, records a pending ticket and returns control **before** dispatch. The pending destination is unavailable. A successful receipt fills it and advances to the successor without executing the opcode again.

For the sample, execution reaches PC 2 after consuming two instructions. With the fixture's 128 initial units, suspension at PC 2 leaves 125. The frame contains r1, an empty r2 and ticket `(run 91, ordinal 1, PC 2)`. A true receipt stores a boolean in r2 and resumes at PC 3. A second receipt for the same ticket cannot advance the frame. A wrong result type leaves the ticket pending for investigation.

### Production protocol

1. **Reserve.** Persist the invocation, immutable image identity, call ordinal, operation ID, normalized arguments, expected result type, resume point, live registers, remaining budget and deadline. Save loop cursors and join slots when present. Do not serialize futures, sockets or native stack frames.
2. **Admit.** The [host dispatcher](core-tools.md) checks the pinned descriptor, current grant, approval and workspace revision. Fence competing drivers using the current session epoch. Record start before running the tool. A waiting guest cannot authorize its own request.
3. **Settle.** Validate the operation ID, ordinal, invocation, result schema and expected destination. Atomically persist the receipt and next frame under a revision check. An identical duplicate delivery can be acknowledged without applying it. Conflicting evidence pauses the invocation.
4. **Resume.** Only a verified runnable frame can step. For known failure, follow the error edge. For uncertain effects, stay suspended. Stop closes admissions, preserves late receipts and prevents a new launch. A guest deadline cannot erase work already performed.
5. **Recover.** Check the stored program identity and current policy. Look up the pending operation before doing anything else. Reuse a receipt if present. Reconcile an unknown write or shell operation. A repeatable read may be retried only on the same authorized snapshot. A completed result is delivered by cursor.

Keep the ticket ordinal distinct from PC. In a loop the same PC issues many calls. A join needs a group ordinal plus a lane number. If the second lane finishes first, persist it independently. Resume the success block only when the ordered tuple is complete. A crash must never refund fuel or append a collector item twice.

## Loader and isolation

The production loader must validate **both** the program and the frame before execution. For each resumable point record a stack map describing required live registers, expected types, pending destinations and legal successor. Validate register counts and values, source and catalog identity, ticket binding, instruction boundary, allowable state, size limits and remaining budget against the authoritative journal. Reject a frame that claims a result before its receipt exists.

Keep the compiler and VM inside the [sandbox boundaries](syn-interpreter.md#sandbox-boundaries). A bytecode verifier cannot grant a file read or constrain a native subprocess. Use host-side quotas, a deadline independent of VM progress and a restricted effects channel. A malformed worker message must never become a host operation through a guessed register or descriptor index.

## Run the experiment

From the repository root, fetch once and run the isolated integration tests.

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge test --no-llvm-fallback --locked --offline --manifest-path "$manifest" --target-dir target/native-guest --test bytecode
```

The eight tests compare the true path with the same reviewed source compiled by Rust, check the false path's tool trace, exercise ownership and types, reject malformed images, check stale and mistyped receipts, enforce image identity and fuel, handle tool failure and validate the published byte sequence against the emitted image.

**Limits of this exercise.** The compiler accepts immutable bindings, local references, two fixed async tool signatures, expression-only conditional arms and a final `Ok(Page)`. It caps source at 2,048 bytes, registers at 32 and instructions at 128. It rejects backward edges. It runs trusted test data in process, uses a fixed run ID and JSON round-trips the entire frame and image between host completion and VM resume. It checks image equality but assumes trusted frame contents. It does not survive process exit. The reference `include!` compiles only the reviewed fixture.

### Next integration gates

1. Run one shared transfer function over typed blocks for source diagnostics and an independent verifier over decoded bytes. Generate negative tests for every operand, edge, tag, truncation and register type.
2. Lower the existing collection guest into the same IR. Compare evidence order and host traces against the trusted SDK under both completion orders. Require convergence on loop-carried ownership tests.
3. Persist frames and receipts in the [session journal](storage.md). Restart a subprocess before and after intent, dispatch, completion, frame commit and terminal delivery. Require no duplicated effect or silent loss of uncertainty.
4. Measure compile and verification time, image size, live bytes per checkpoint and host calls per successful task. Optimize register reuse and checkpoint size only after equivalent behavior is demonstrated.
