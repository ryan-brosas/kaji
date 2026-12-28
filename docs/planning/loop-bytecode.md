# Loop bytecode and resumable joins in kaji-rust/1

[Language semantics](kaji-rust-1.md) · [Register bytecode](rust-bytecode.md) · [Guest source](examples/native-guest/collection-guest.rs) · [VM tests](#run-the-experiment) · [Unified guest VM](unified-vm.md) · [General Rust frontend](guest-frontend.md)

**Give each iteration a fresh set of temporary values, carry the collector across iterations and identify each join independently of its instruction address.** The same instruction can request two lookups hundreds of times in a longer program. Its program counter alone cannot identify a result.

The [Rust experiment](examples/native-guest/tests/collections/loop_vm.rs) lowers the existing collection guest into ten four-byte instructions. It shares the [restricted syn frontend](examples/native-guest/tests/collections.rs) and the compiled Rust reference. Its implicit registers and fixed control-flow shape are a separate experimental format. The forward-only verifier remains unchanged.

## From source to typed blocks

The guest searches two pairs of strings. For each pair it awaits two independent lookups, then matches each result in source order. A hit enters the collector, a miss skips one result and an error exits. The [source program](examples/native-guest/collection-guest.rs) makes four calls and returns three matching lines from [tests/cli.rs](../../apps/cli/tests/cli.rs).

Lower an owned `for` input once, before the loop header. Give the header explicit arguments for every value that must survive the back edge. The following production IR sketch uses `!` for a fallible operation with a terminal failure edge.

```text
entry:
    out = collector!(4)
    jump outer(cursor(pairs), move out)

outer(pairs_left, out):
    next pairs_left
        empty       -> return move out
        pair(a,b),p -> submit(p, move out, a, b)

submit(p, out, a, b):
    ticket = reserve_pair!(lookup(a), lookup(b))
    suspend ticket -> consume(p, move out, cursor(ordered_results))

consume(p, out, results):
    next results
        empty       -> outer(p, move out)
        item, rest  -> classify(p, move out, rest, move item)

classify(p, out, rest, item):
    match move item
        Ok(Some(hit)) -> consume(p, push!(move out, move hit), rest)
        Ok(None)      -> consume(p, move out, rest)
        Err(error)    -> fail move error
```

The outer loop carries a query cursor and the collector. The inner loop additionally carries a results cursor. At the source level `out.push(hit)?` mutates one collector. In the IR it consumes the old owner and produces a new owner on success. A unique-owner implementation can reuse the allocation. An existing checkpoint must still refer to its original contents until the new state commits.

### Lowering rules

| Source construct | Compiler action |
|---|---|
| Pair array and tuple pattern | Check the element type and maximum length. Materialize a constant pool. Destructure the next pair exactly once |
| `for` | Create header, body, cleanup and exit blocks. Record the nearest continue and break targets with their scope depth |
| `join2(...).await?` | Check both calls as independent reads. Reserve one group with two ordered lanes. Split the block at suspension |
| `match` | Check exhaustiveness and payload types before any admission. Lower discriminant tests to typed successor edges |
| `continue` | Release arm locals and advance the nearest cursor. Never issue a new join from an inner continue |
| `break` | Drop unconsumed inner results and branch to the outer header. Preserve the already settled receipts |
| `return Err(e)` | Move the error to terminal state. Release live temporaries and retain the evidence trail |
| `Ok(out)` | Consume the collector once and commit its final projection |

A general compiler can lower nested `Result<Option<Hit>, ToolError>` through two switches. Fuse them into one three-way instruction only after verifying that all tags are covered and no guard changes evaluation order. Ordinary guest errors can be matched. Policy revocation and uncertain tool outcomes stay under the supervisor's control.

## Actual instruction image

Each word is `[opcode, A, B, C]`. Operands are unsigned bytes. Targets are instruction indices. The query strings live in a separate pool. The specialized compiler derives the collector capacity and miss target from the parsed program.

| PC | Word | Execution |
|---|---|---|
| 0 | `16 4 0 0` | INIT creates the bounded output once |
| 1 | `17 9 0 0` | PAIR exits to 9 if exhausted. Otherwise select a pair and advance the outer cursor |
| 2 | `18 0 0 0` | SUBMIT reserves two credits and yields a new group. The saved PC is already 3 |
| 3 | `19 0 0 0` | WAIT yields pending until both lanes settle. Once complete, reset the inner cursor |
| 4 | `20 8 0 0` | NEXT takes one lane and advances. If exhausted, go to 8 |
| 5 | `21 6 4 7` | MATCH consumes the item. Route hit to 6, miss to 4, error to 7 |
| 6 | `22 4 0 0` | PUSH consumes the hit and appends once, then goes to 4 |
| 7 | `23 0 0 0` | FAIL terminates with the stored error |
| 8 | `24 1 0 0` | DROP releases the results and returns to 1 |
| 9 | `25 0 0 0` | RETURN completes with the collector |

Changing the miss arm to `break` changes PC 5 to `21 6 8 7`. Neither loop is unrolled. The instruction section remains 40 bytes for one through four query pairs. This excludes constants, type metadata, receipts and the checkpoint.

## Ownership at back edges

The experiment assigns each implicit register one ownership bit. Walk successor edges with a worklist seeded at entry. A second visit must agree with the previously recorded live set. The verifier also checks the exact allowed targets because ownership alone could accept a jump that skips the remaining items.

| Boundary | Required owners | Forbidden carryover |
|---|---|---|
| Outer header | Collector | Old pair, ticket, lanes, extracted hit |
| Submission | Collector and selected queries | Earlier ticket |
| Suspended wait | Collector and ticket | A ready result cursor |
| Inner header | Collector and lanes | Previous item, hit or error |
| Hit arm | Collector, lanes and one hit | Original tagged item |
| Error arm | Collector, lanes and one error | Hit payload |
| Return | Collector | Any outstanding work |

For example, routing PUSH directly to the outer header leaks the lane owner. Routing a miss to PUSH reads a hit that was never produced. Routing NEXT's exhausted edge to itself has the correct ownership shape but makes no progress. Reject all three before starting a tool.

### General register verifier

The [forward-only design](rust-bytecode.md#ownership-as-data-flow) used one ordered pass. Extend it with a fixed point over typed block parameters.

1. Build the control-flow graph, validate target boundaries and identify loop headers and their back edges. Require every cycle to pass through a checked cursor advance or a separately verified bounded counter. Reject arbitrary backward jumps.
2. On each edge consume moved arguments, copy only declared copyable values and release exited scopes. Remap outgoing values into the successor's parameter slots **before** merging. Represent iteration-local definitions by their lexical scope and current logical generation.
3. Intersect definitely available bindings and union possibly moved bindings across predecessors. Require identical types and ownership for live block parameters. Requeue successors when the incoming abstract state changes. Check all reachable uses against the stable result.
4. Clear only slots proven dead at the scope boundary. A fresh body-local hit is legal on each trip. Moving an outer page on a path back to the header without replacing it is invalid. A path that returns immediately need not supply that page to the header.
5. Use finite abstract facts for convergence. Runtime iteration numbers belong in the frame, never in the analysis lattice. Bound compiler work and reject a plan that exceeds the analysis limit.

A result slot has separate states for pending, ready and consumed. Keep `Ready(Ok(None))` distinct from a pending slot. The fixture represents the distinction with nested options and the current PC. WAIT is the only point at which an absent slot means pending. After NEXT, an absent earlier slot means consumed. The production loader should validate this against the cursor and receipt ledger.

## Suspending and resuming a join

Make admission and waiting different instructions. SUBMIT is the only instruction that can create host work. WAIT reads existing state and never spends another call credit. Pending waits park on a supervisor notification rather than polling. Expiry and cancellation remain live while parked.

The fixture uses the pair index as the dynamic group ordinal because there is exactly one join per outer iteration. A general implementation must allocate an ordinal per execution of a join, including multiple joins within one iteration. Store `(invocation, group ordinal, lane)` as the stable logical identity. Bind the host operation to the normalized arguments, tool version and authorized snapshot. Keep the active writer epoch separate so a replacement driver can reconcile earlier receipts while fencing the old owner.

### Durable protocol for the harness

1. **Reserve.** Validate both descriptors and the snapshot, reserve the combined budget and persist two intents, the group ID, remaining credits and the WAIT continuation in one local transaction. No tool may start before commit.
2. **Launch.** A supervised dispatcher claims each intent once, rechecks permission and records start. Parallel admission cannot guarantee both physical launches. If a sibling becomes ineligible, preserve the started lane and account for the other explicitly.
3. **Settle.** Persist each typed receipt by operation ID. Validate the binding, lane and result size. A repeated identical receipt has no effect. Quarantine conflicting results. A stale group cannot fill a newer slot. Never append a hit in a completion callback.
4. **Resume.** Once both slots are settled, install the ordered result cursor and advance to NEXT exactly once by comparing the expected frame revision. A worker restart reads the ledger even if a wake notification was lost.
5. **Consume.** Commit the collector root, extracted payload state and next PC together. If a crash precedes this commit, rebuild from the previous frame and replay pure instructions. After commit, skip the already applied append. Store large collections as bounded immutable chunks referenced by the frame.
6. **Retire.** DROP releases the remaining guest values. Keep the host receipts for audit and deduplication. A terminal error or stop prevents another SUBMIT. For unresolved outcomes use the [agent loop's recovery rules](agent-loop.md).

### One exact restart

In the [fresh-process test](examples/native-guest/tests/collections/loop_vm.rs), group 0 has added two hits. The outer cursor is 2 because PAIR already selected group 1. The VM is at PC 3 with four call credits remaining from eight. Lane 1 contains the third hit. Lane 0 has no receipt.

| Event | PC after transition | Collector length | Call credits |
|---|---|---|---|
| Reopen and observe the pending group | 3 | 2 | 4 |
| Receive the missing lane 0 as a confirmed miss | 3 | 2 | 4 |
| WAIT makes both results iterable | 4 | 2 | 4 |
| NEXT and MATCH consume the miss | 4 | 2 | 4 |
| NEXT and MATCH extract the hit | 6 | 2 | 4 |
| PUSH appends and consumes the hit | 4 | 3 | 4 |
| NEXT reaches the end, DROP returns to the outer header | 1 | 3 | 4 |
| PAIR reaches the end and RETURN completes | 9, terminal | 3 | 4 |

If the host crashed as well, recover any recorded receipt first. An unstarted intent can be claimed under current policy. A started read with no receipt needs operation reconciliation and a repeatable snapshot before retry. A changed snapshot requires a new plan. Do not generalize this recovery policy to writes. Joins in this profile admit only independent reads.

## Run the experiment

From the repository root, use the isolated native guest manifest.

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge test --no-llvm-fallback --offline --locked --manifest-path "$manifest" --target-dir target/native-guest --test collections loop_vm
```

The seven tests exercise both completion orders against compiled Rust, invalid ownership and progress edges, inner-loop break, stale and duplicate lanes, tool and capacity errors, exhausted budgets and restart in a fresh process. The async driver forces completion order with a one-shot gate and restores a JSON frame after every nonterminal instruction and the first receipt. The separate process test drops the parent frame and passes a trusted synthetic snapshot to a new test process. The child supplies the missing receipt and rejects any redispatch.

**Limits.** This is a specialized bytecode backend for the checked collection shape. It uses implicit register types, in-memory fixture data, a fixed instruction layout and a simulated host. The fixture rejects duplicate lane submissions, while the durable protocol calls for idempotent acknowledgment of identical receipts. The process test exercises continuation portability. It does not test crash-safe SQLite transactions, malicious checkpoint loading, arbitrary nested loop lowering or recovery of a real external operation.

## Integration gates

- Lower both the branch guest and collection guest through one typed IR. Generate stack maps at headers, suspension points and cleanup edges. Verify a moved outer value rejected on the second iteration and a fresh local accepted on every iteration.
- Exercise empty inputs, nested loops, early exits, reordered replies, duplicate acknowledgments and cancellation between lane launches. Compare accepted calls, evidence order, fuel and collector contents against independent expected traces.
- Persist [session frames and receipts](storage.md) and interrupt the supervisor at each transaction boundary. Require either one consistent continuation or an explicit reconciliation state. Never restore call credits or expose a hit twice.
- Measure checkpoint size and latency at increasing collection bounds. Retain only live values and compact evidence references. Keep permission and retention checks on artifact resolution.
