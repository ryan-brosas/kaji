# One typed IR, bytecode VM and SQLite checkpoint protocol

[Language](kaji-rust-1.md) · [Branch compiler](rust-bytecode.md) · [Loop VM](loop-bytecode.md) · [Session storage](storage.md) · [Run the crash matrix](#run-the-crash-matrix) · [General Rust frontend](guest-frontend.md) · [Guest type system](guest-types.md) · [Compiler diagnostics](guest-diagnostics.md) · [Resources and effects](guest-resources.md) · [Async guest runtime](guest-async.md)

**Use one register machine for every interactive Rust block.** A conditional read, a bounded loop and a suspended join should all resume through the same instruction pointer, ownership rules and operation ledger. The local Rust harness owns the journal. Each guest invocation belongs to one outer tool call in the [agent loop](agent-loop.md).

The [runnable experiment](examples/native-guest/tests/bytecode/unified.rs) takes the existing branch compiler and [collection parser](examples/native-guest/tests/support/collection_frontend.rs) through one typed plan, assembler, verifier, interpreter and SQLite implementation. The original machines remain test oracles. A mixed test appends a conditional tool call to the loop at the IR level. The [recursive frontend](guest-frontend.md) also compiles mixed source directly and supplies the crash matrix image.

## Where the designs meet

| Previous design | Keep | Change |
|---|---|---|
| Forward branches | Typed registers, ownership transfers and four-byte words | Replace instruction-order analysis with a control-flow worklist |
| Collection loop | Bounded cursor, tag dispatch, ordered lanes and unique collector ownership | Give temporary values explicit register types and represent cleanup with ordinary instructions |
| Async interpreter | Suspend before dispatch, correlate receipts and retain fuel | Store the pending operation and checkpoint in the same transaction |
| Host session | One writer, immutable operation identity, evidence and event cursors | Add guest invocation state below the outer call so a VM restart cannot trigger a model retry |

Do not concatenate old binary images. Opcode numbers and operand meanings differ. Recompile source for a new invocation under an explicit format version. A suspended old invocation needs its original compatible interpreter or a verified state migration. Otherwise stop and preserve the existing evidence.

## Typed IR

In production use a function containing typed basic blocks, block parameters, a constant pool, a source map and an effect signature. Give every value a register ID, type and ownership class. Use a single builder for `syn::Expr::If`, `Expr::ForLoop`, `Expr::Match` and `Expr::Await`. Resolve the entire module against one authorized catalog before dispatch.

1. **Resolve and type.** Bind locals, infer payload types, require exhaustive matches, check fallible calls and bound collection sizes. Track explicit control transfers separately from expression values.
2. **Build blocks.** Lower each branch to successors with typed arguments. Create loop headers with cursor and collector parameters. Give each await a success edge, a failure edge and a resumable operation descriptor.
3. **Normalize ownership.** Move owned arguments on edges. Insert drops for dead owners, including on early exits. Use fresh body locals after advancing the cursor. Normalize parallel edge assignments before register allocation.
4. **Compute effects and liveness.** Check maximum calls, output size and concurrency. Determine which registers survive each suspension. Retain pending operation identity and cleanup state even when no source name refers to them.
5. **Assemble and verify.** Resolve labels, check operand widths and emit a versioned image. Recompute types and ownership from decoded words. Execution accepts only a verified image and a compatible frame.

An illustrative composition uses both paths. A conditional chooses whether to inspect the queries. A successful iteration carries the updated collector back to the header. A miss advances only the inner cursor.

```text
entry:    out = new(4)
          enabled = await exists(query)
          choose enabled, outer(queries, move out), done(move out)
outer:    pair_at queries -> submit(pair), done(move out)
submit:   lanes = await join2(move pair)
inner:    next lanes -> classify(item), cleanup
classify: match move item -> hit(value), inner, fail(error)
hit:      push out, move value
          jump inner
cleanup:  drop lanes
          jump outer
done:     return move out
```

This sketch elides carried parameters on internal edges. The mixed executable test places its condition **after** the loop to check that the next single call gets group 2 after groups 0 and 1. Two two-lane groups and one single call produce five operation rows.

## One encoding and one dispatch loop

The fixture's `Plan` pairs an instruction sequence with a register-type table, a constant pool and an output type. The assembler emits `[opcode, A, B, C]`. The image owns the types, so decoding a call can recover its expected result. A production call should carry an explicit descriptor index because many real tools return the same type.

| Opcode | Operands | Transfer on success |
|---|---|---|
| 1 Call | destination, line or query index | Suspend for one result and define a Page or Bool |
| 2 Choose / 3 Jump | condition and false target / unconditional target | Check Bool or transfer directly |
| 4 Assign | destination, source | Copy Bool. Move the other owned types |
| 5 Return | result | Consume the declared output and commit terminal state |
| 6 New | destination, capacity | Own an empty collector |
| 7 PairAt | pair destination, exhausted target | Advance the outer cursor and define a pair only on the body edge |
| 8 Join | lanes destination, pair | Suspend for two results. Consume the pair and install ordered lanes on resume |
| 9 Next | item destination, lanes, exhausted target | Consume one slot or branch without defining an item |
| 10 Match | hit destination, item, miss target | Consume the item on both edges. Define a hit only on success |
| 11 Push | collector, hit | Consume the hit and update the unique collector |
| 12 Drop | source | Release the owner before a back edge |
| 13 ClearBool | Boolean slot | Clear an iteration temporary even if a branch skipped its definition |

The test image has a separate query range and frame cursor per pair register and a deque for the result cursor. A missing match is an empty option in a settled lane. A missing receipt is a SQL NULL. Preserve that distinction across serialization. The experiment models successful reads and misses. General lowering needs separate tagged tool errors, cancellation and uncertain-effect states.

## Ownership verification at a fixed point

Keep two bitsets at every reachable instruction. `must` means available on every incoming path. `may` means available on at least one. Both are empty at entry. Unvisited PCs have no state yet.

```text
merge(existing, incoming) = (existing.must & incoming.must,
                             existing.may  | incoming.may)
transfer(mask, taken, given) = (mask & !taken) | given
```

For each changed input state, check reads against `must`, reject definitions that overlap `may` and verify register kinds. Apply transfer to both masks separately for each successor. Queue changed successors until stable. Once reached, a must bit can only disappear and a may bit can only appear at a merge. The finite register set bounds convergence. Cap the total compiler workload as well.

This differs from tracking whether a register was **ever** assigned. A consumed hit can be redefined on the next iteration. A hit that survived on even one back edge cannot be overwritten. Moving the collector on only one continuing path removes its must bit and invalidates a later push or return. Moving it on an edge that terminates has no such effect.

| Collection PC | Required live registers at entry | Reason |
|---|---|---|
| 1 PairAt | r0 collector | Previous lanes have been dropped |
| 2 Join | r0 collector, r1 pair | The pair stays live while the instruction is suspended |
| 3 Next | r0 collector, r2 lanes | No item or hit may leak across the inner back edge |
| 4 Match | r0 collector, r2 lanes, r3 item | Both successors consume r3 |
| 5 Push | r0 collector, r2 lanes, r4 hit | Only the matched edge owns r4 |
| 7 Drop | r0 collector, r2 lanes | Both exhaustion and inner break release the lane container |
| 9 Return | r0 collector | The terminal frame owns the result after the move |

The loader checks that `must ⊆ live ⊆ may` and that actual values match declared kinds before stepping. These bounds alone lose correlations between paths. Production must also validate edge provenance, cursor ranges, payload sizes, pending destinations, lane masks and the authoritative receipt set. For untrusted images require a progress proof for each cycle. The example restricts backward targets to cursor instructions and meters fuel. It does not prove general termination.

## SQLite checkpoints

A **VM checkpoint** is a committed continuation that answers what the interpreter can legally do next. A **SQLite WAL checkpoint** copies committed pages from the write-ahead log into the database file. The VM can recover committed transactions before those pages are copied. Never copy an open database file alone as a session backup.

Use the existing local storage owner and [SQLite WAL](https://www.sqlite.org/wal.html) with [synchronous FULL](https://www.sqlite.org/pragma.html#pragma_synchronous) on each writer connection. Use a local filesystem with working locks and flush semantics. Keep transactions short. Run the VM and tools outside the database lock. Send bounded batches of proposed changes to the writer and publish events only after commit.

### Record layout

The experiment uses one database per invocation. The following production keys allow many invocations to share one session store.

| Record | Key | Required contents |
|---|---|---|
| Program image | image digest | Profile, ABI, compiler, source and descriptor digests, verified bytes and maps |
| Invocation | session, outer call, invocation ID | Image ID, writer epoch, frame revision, phase, PC, registers, cursors, fuel, deadlines, next group and pending group |
| Operation | invocation, group, lane | Stable operation ID, descriptor, original request and snapshot references, approval, status, receipt and usage |
| Transition | invocation, revision | Event kind, previous revision, effect references and corresponding session cursor |
| Output | invocation | Terminal value or error and delivery identity for the outer call |

Enforce uniqueness on operation ID and terminal delivery identity. Persist large immutable evidence before a frame points to it. Garbage-collect abandoned chunks only after checking all retained roots. Do not serialize process handles, futures, open files, credentials or a complete mutable heap.

### Transition protocol

The experiment uses [rusqlite](https://docs.rs/rusqlite/0.37.0/rusqlite/) with bundled SQLite. It stores one JSON frame, the image, a revision, a transition log and operation rows. It commits every instruction to make every cut observable. The following pseudocode shows the production transaction pattern.

```sql
BEGIN IMMEDIATE;
UPDATE invocation
   SET frame = :next_frame, revision = revision + 1
 WHERE id = :invocation AND revision = :expected AND writer_epoch = :owner;
-- The Rust writer checks that exactly one row changed, otherwise it rolls back.
-- Insert intents, conditionally settle receipts or publish a terminal result here.
INSERT INTO transition(invocation_id, revision, kind)
VALUES (:invocation, :expected + 1, :kind);
COMMIT;
```

Reject stale revisions and stale owners. A failed insert, receipt mismatch or commit error must prevent publication. If commit confirmation is lost, reopen and query the transition and operation identity before deciding what remains. A lock timeout permits a bounded retry of the database transaction. It never justifies repeating a host mutation.

1. **Reserve.** Keep the PC on Call or Join. Charge the instruction once, assign an ordinal, record the pending width and insert every lane intent atomically. A pending frame cannot admit the same instruction again.
2. **Execute.** The production supervisor claims each intent and records start under the current epoch. Recheck authority and dispatch outside the transaction. The experimental host computes only repeatable reads over an embedded file.
3. **Settle independently.** Record each lane receipt with a conditional update, advance the revision and append the event. Do not advance the program counter. An out-of-order lane remains attached to its original ordinal. Reconcile conflicts before resume.
4. **Resume once.** When all receipts exist, consume them in lane order, install the typed destination, consume the pair if present, clear pending and advance the PC in one commit. A pending wait consumes no additional fuel.
5. **Advance pure work.** The fixture commits every cursor move and append separately. Production can group pure instructions up to the next effect, yield or bounded quantum. Preserve the collector root, cursor, fuel and PC together. Recomputing a pure interval after rollback must not repeat any host effect.
6. **Finish.** Persist terminal state and the outer delivery record atomically. Reattachment reads that result. No new tool dispatch or model turn is required to display it.

### Failure decisions

| Recovered state | Next action |
|---|---|
| Reservation rolled back | No committed intent exists. Reevaluate the instruction under current policy |
| Two intents, only lane 1 has a receipt | Preserve lane 1 and reconcile only lane 0. Never refill credits |
| All receipts present, PC still at Join | Resume from the ordered receipts without dispatch |
| Cursor advanced with a live item | Match the saved item. Do not consume another lane |
| Hit extracted, append rolled back | Replay the pure append from the saved register |
| Append committed, process lost the acknowledgment | The hit register is empty and execution proceeds to the next instruction |
| Started mutation with no confirmed outcome | Pause and reconcile the original operation. Do not infer failure from a missing receipt |
| Stale epoch or incompatible image | Withhold execution and require ownership recovery or an explicit migration |

SQLite can make a frame and its receipts atomic. It cannot atomically commit a remote service call, shell command or filesystem rename with the local transaction. An operation may have occurred even when its receipt did not commit. Require target-supported idempotency or explicit reconciliation. A repeated pure lookup in the experiment is safe because the source is immutable.

## Run the crash matrix

From the repository root, use stable Rust and a C compiler for the bundled SQLite dependency. The dependency is scoped to the planning fixture.

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge test --no-llvm-fallback --locked --offline --manifest-path "$manifest" --target-dir target/native-guest --test bytecode unified -- --nocapture
```

The unified tests cover [source diagnostics and repair](guest-diagnostics.md#run-the-experiment), both existing source shapes, a mixed IR program, ownership failures at merges, invalid loop targets and query pairs, stale database revisions and a subprocess crash matrix.

The uninterrupted collection run takes **44 transactions** after initialization. For every transition, a fresh child exits without running Rust destructors immediately before or after commit. The parent opens the same database, checks the exact committed revision, runs the remaining instructions and compares the transition suffix and final value with the baseline. It also checks for four settled operation rows, the complete event count and a successful SQLite integrity check. All **88 abrupt exits** recovered in the local exercise.

These are process-exit tests around commits. They do not interrupt SQLite inside a commit, simulate power loss, test faulty storage or demonstrate exactly-once execution of external actions. The crash matrix delivers reads sequentially in reverse lane order. The [Tokio supervisor experiment](guest-async.md#run-the-experiment) runs concurrent reads through the same VM commit path. The [loop VM](loop-bytecode.md) remains a separate reference. Trusted fixtures use assertions for invalid frames and host failures. The production loader must reject bad inputs without panicking.

## Integration order

1. Keep the two reference VMs until the shared compiler matches their accepted outputs and rejected inputs. Extend the [recursive compiler](guest-frontend.md) with generated mixed programs and compare effect traces.
2. Move the register verifier and frame loader behind one private verified-program API. Add negative tests for corrupted PCs, lane bindings, impossible register combinations, malformed constants and incompatible versions.
3. Extend the [async prototype](guest-async.md) with durable dispatch claims and a dedicated writer. Race independent writers, cancellation and lost replies. Test both lane orders, failures and revocation between admissions.
4. Exercise disk-full and lock contention, interrupted migration and crash recovery of a reviewed edit. Require a visible unresolved state whenever the target cannot prove its outcome.
5. Measure transaction count, WAL bytes, checkpoint size and resume latency. Batch pure instructions only after differential tests preserve results, budgets and admitted effects.
