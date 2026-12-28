# kaji-rust/1 • collections, control flow and parallel reads

[Interpreter foundations](syn-interpreter.md) · [Tool contracts](core-tools.md) · [Agent loop](agent-loop.md) · [Run the experiment](#run-the-experiment) · [Rust bytecode](rust-bytecode.md) · [Loop bytecode](loop-bytecode.md) · [General Rust frontend](guest-frontend.md) · [Guest type system](guest-types.md) · [Resources and effects](guest-resources.md) · [Async guest runtime](guest-async.md)

**Make iteration sequential and concurrency explicit.** A model should be able to search several files, keep the useful matches and explain a partial failure in one program. Keep the maximum work predictable before admitting the first call. Expose the enabled language features and tool signatures in the current catalog. A saved program declares the profile and features it requires.

## The program an agent writes

For release A use the [minimum guest contract](guest-release-a.md) and its mixed acceptance program. This guide covers additional language features and a standalone fixture. Each enabled feature must appear in the session's pinned profile.

The [tested guest block](examples/native-guest/collection-guest.rs) searches one immutable copy of [the CLI tests](../../apps/cli/tests/cli.rs). The fixture's `lookup` returns the first matching line or a confirmed miss. In a real workspace use a scoped hit containing a path, revision and line, with evidence retrieved through the host.

```rust
{
    let mut out = kaji.collector(4)?;
    for (left, right) in [
        ("shows_usage_by_default", "reports_runtime_version"),
        ("missing_case", "rejects_extra_arguments"),
    ] {
        let results = kaji.join2(kaji.lookup(left), kaji.lookup(right)).await?;
        for result in results {
            match result {
                Ok(Some(hit)) => out.push(hit)?,
                Ok(None) => continue,
                Err(error) => return Err(error),
            }
        }
    }
    Ok(out)
}
```

The agent submits one program. The host records four tool operations in two groups. The second lookup in each group finishes first in the exercise. The agent receives three hits in query order. The missing case contributes no entry. A failed search would end this program with an error and preserve the completed receipts.

### Minimal contract shown to the model

| Expression | Type and behavior |
|---|---|
| `kaji.lookup(query)` | A pending read description for the bound snapshot. Constructing it performs no I/O |
| `kaji.join2(a, b).await?` | Await admission and settlement. On success obtain `[Result<Option<Hit>, ToolError>; 2]`, in input order |
| `kaji.collector(4)?` | Create an invocation-local collector with space for at most four items. Infer its element type from usage |
| `out.push(hit)?` | Transfer ownership into the collector and return unit on success. Capacity failure leaves the previous contents intact |
| `Ok(out)` | Move the collector into the final projection. Serialization and evidence access still obey host limits |

The two levels of `Result` matter. A group may fail admission before either lookup starts. An admitted lookup may independently fail while its sibling succeeds. The outer `?` handles the first case. The inner `match` handles the second. In particular, `None` means that a completed search found no match. An incomplete scan, denied access or a timeout must never appear as a miss.

## Syntax and lowering

Extend the [straight-line grammar](syn-interpreter.md#language-contract) with the following forms. These are proposed rules for the general compiler. The example recognizes one constrained shape.

| Form | Static rule | Lowering |
|---|---|---|
| `[a, b]`, `(a, b)` | Array elements unify. Tuples retain positional types. Empty arrays require an expected type | Allocate bounded values in source order |
| `let mut out = kaji.collector(N)?;` | Permit mutation only on a local collector with a checked capacity | Allocate once and track length and bytes |
| `for pattern in values { … }` | Consume an owned finite collection. Require an irrefutable element pattern and a known maximum length | Evaluate input once, enter a cursor loop and bind new locals per iteration |
| `match value { … }` | Closed sum type, exhaustive coverage and compatible arm results | Inspect tags once, bind payloads only in the selected arm and merge live registers |
| `break` and `continue` | Nearest loop only. Require unit, no labels or break values | Release iteration locals and jump to loop exit or next element |
| `expr?` and `return Err(e)` | Error type must match the enclosing result or an explicit SDK conversion | Preserve the cause and terminate the program after accounting for outstanding work |
| `kaji.join2(a, b).await` | Two immediate independent reads with the same result type and snapshot | Allocate a group, reserve two tickets and yield until both settle |

Use [syn expressions](https://docs.rs/syn/2.0.119/syn/enum.Expr.html) and [patterns](https://docs.rs/syn/2.0.119/syn/enum.Pat.html) as input. Lower to owned typed blocks with explicit jumps, source spans and effect metadata. Never generate and compile a crate from an agent submission. A compiler pass should return an error for every unrecognized syntax variant.

### Collections and ownership

Start with homogeneous arrays, owned bounded lists, tuples and the collector. Carry element type and maximum length in the checked plan. Cap nesting, aggregate live bytes, per-element size and serialized output independently. A list of four large pages may exceed the byte budget. Prefer lightweight evidence handles.

- An immutable local can be copied only when its SDK type is copyable. A `for` loop consumes its list. Track moves through patterns, exits and all paths to the loop back edge.
- A collector has one local owner. Allow `push` and read-only `len` first. Reject aliasing, indexing assignments, storing a pending request, growing the collection being iterated and sharing a mutable collector across lanes.
- Use [IndexedV1](guest-release-a.md#indexedv1) for optional owned selection and copied scalar reads. [BorrowedV1](guest-release-a.md#borrowedv1) supports immediate matching on numbers, booleans, hits and strings. Avoid panicking accessors, arbitrary iterators, recursive types and user-defined implementations of `IntoIterator`.
- Defer maps and sets until there is a concrete grouping task. Require deterministic ordering, maximum entries, key-byte limits and explicit duplicate-key behavior. Avoid implicit overwrites.

A later profile can add bounded ranges and `if let` as sugar over the same loop and match instructions. Keep `while`, unbounded `loop`, recursion, arbitrary closures, user-defined futures and spawning outside this profile.

### Pattern coverage and error handling

Check patterns against the scrutinee type recursively. The example has three leaves, `Ok(Some(_))`, `Ok(None)` and `Err(_)`. For each arm subtract the covered cases from the remaining set. Reject a duplicate or unreachable arm, then report any uncovered case. Limit expansion for nested products. Initially reject guards, or-patterns, ref bindings and a catch-all that could swallow an error. A `for` tuple pattern must match every possible element.

Check every arm before executing any call. Mark `continue`, `break` and `return` as diverging edges. For other arms unify the result type. At a merge retain only definitely initialized, available values. Branch-local names cannot escape. In the example `push(hit)?` yields unit and neither other arm reaches the merge.

| Outcome | Guest response | Host responsibility |
|---|---|---|
| Confirmed absence | `Ok(None)` can skip an item | Retain complete-scan provenance |
| Known recoverable tool failure | Match `Err(e)`, propagate or collect a typed warning | Preserve the failed receipt and bounded diagnostic |
| Collector full | Explicit capacity error. No silent truncation | Preserve the completed tool history |
| Invalid source or plan | No guest execution | Return a diagnostic with the failing span and expected type |
| Policy revocation, cancellation or exhausted global budget | Supervisor stops admissions. Guest code cannot override the decision | Account for accepted operations and record the stop |
| Uncertain external outcome | Suspend for reconciliation | Do not expose an ordinary retryable error until the outcome is known |

A partial-success program must explicitly return a structure such as `Report { hits, issues, complete }` once records are supported. Even when `break` skips an already settled sibling, the host retains its status. Never present an early exit as exhaustive coverage. The checked-in fixture returns only the selected lines.

## Loop budgets

Track distinct limits for total work and concurrent work. Use checked arithmetic and reject overflow. Define bounds using tool descriptors and the sizes of the actual inputs.

- Sequential statements add maximum call counts. Branches take the maximum over possible arms plus the cost of their scrutinee. A loop adds the cost of evaluating its input once and multiplies body cost by the input bound.
- A join of two lookups costs two calls and two in-flight slots. A sequential outer loop multiplies total calls but keeps peak concurrency at two. Disallow nested joins initially.
- The example has two query pairs. Its maximum is four lookups, two in flight, four inner iterations and four pushes. Three actual hits do not justify admitting the program with only three call credits.
- Reject impossible global budgets before launch and reserve the whole group again against live capacity at admission. A local collector may be deliberately smaller than the possible number of hits. Keep its failure visible through `?`.
- Charge fuel for traversal, branch evaluation, pattern checks and back edges, including empty bodies and `continue`. Track bytes before copying strings or growing buffers. Enforce deadlines independently of instruction counts.

## Parallel async protocol

Use a fixed-width join first. Arbitrary `spawn` would let a child outlive the submitted block. A structured join gives cancellation and recovery a clear owner. Sequential `.await?` statements keep their original ordering.

1. Evaluate the two request descriptions left to right as pure data. Reject a dependent request, a write, an unrestricted shell, a live workspace without a shared snapshot or an MCP operation with unknown effects.
2. Check both permissions, cost and output reservations. Atomically store the group and both intents. If either fails admission, launch neither. This is an admission guarantee. A crash or revocation can still occur between actual launches.
3. Give each lane an operation ID from the supervisor. Bind it to invocation, dynamic group ordinal, lane number, descriptor generation and input digest. The same instruction in a second loop iteration receives a fresh ordinal.
4. Dispatch with a bounded [Tokio JoinSet](https://docs.rs/tokio/latest/tokio/task/struct.JoinSet.html) or equivalent supervisor. Recheck authority at each launch. Associate every task with its lane before polling. Persist receipts as they arrive. Never use completion order to assign slots.
5. Expose the ordered pair after both slots are accounted for. The first propagated guest error follows source order. A supervisor fault blocks guest continuation even if the other lane succeeded. A dropped task or panic requires an explicit settlement decision.
6. On stop, close admissions and request cancellation. Drain completed receipts and bound the wait for remaining work. Keep late results attached to their original operations. A guest error cannot roll back a completed host action.

The first profile allows only independent read tools. Approval, edits and shell commands remain sequential barriers. Expand to a bounded `map` only after measuring whether explicit pairs cause unnecessary provider turns. A larger join needs per-lane output quotas, fairness across invocations and deterministic output ordering.

## Recovery inside a loop

Extend the [interpreter frame](syn-interpreter.md#recovery-journal) with a stack of loop cursors, owned collection references, collector contents or immutable chunk references, next group ordinal, ordered pending slots and consumed-result index. Store snapshot identity, remaining credits and original deadlines. Keep Rust futures, task handles and open files out of persisted state.

For the example, suppose group 0 has settled and its two hits are already in the collector. Group 1 has started. Lane 1 returns the line for `rejects_extra_arguments` before lane 0 reports the missing case.

| Saved state | Legal next step |
|---|---|
| Outer cursor 1, group 1, slots `[Pending, Hit]` | Reconcile lane 0. Lane 1 already has a receipt. Leave the collector at two hits |
| Slots `[Miss, Hit]`, inner cursor 0 | Match the miss, release its binding and advance the inner cursor |
| Inner cursor 1, collector length 2 | Append the third hit and advance the cursor in one durable transition |
| Inner cursor 2, collector length 3 | Close the group, advance the outer cursor and return the result |
| Result committed, terminal detached | Redeliver the result by cursor without running the block |

If the process dies during a pure transition, restore the previous complete frame and recompute only that transition. Persist the new collector root and cursor together. A pending host operation must go through receipt reconciliation before retry. For a changed snapshot, stop and request a new plan. An identical duplicate receipt is a no-op in production. A conflicting receipt requires investigation. Never charge a lane twice on replay.

## Run the experiment

The [Rust test module](examples/native-guest/tests/collections.rs) checks a closed AST shape with `syn` and compares a lowered execution with the same reviewed block compiled against a trusted SDK. Both use the same simulated host. Each join starts two Tokio tasks on one thread. A one-shot channel forces the second lane to finish first. The fixture serializes the half-complete join to JSON and restores it before releasing the first lane.

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge test --no-llvm-fallback --locked --offline --manifest-path "$manifest" --target-dir target/native-guest --test collections
```

The nine tests cover ordered output against compiled Rust, invalid arms and calls, inner-loop break, sibling settlement on failure, collector overflow, denied or insufficient admission, stale and duplicate receipts, a later group exhausting credits and an all-miss result.

**Scope.** The experiment accepts fixed local names, one to four literal query pairs and a specific nested loop and match structure. It checks the arms and varies the capacity, queries and miss action. It uses a specialized executor, a local counter for each group and a fixed file. It rejects a second lane receipt even if identical. It exercises async concurrency on one thread. It does not implement a general Rust compiler, an isolated worker, persistent loop recovery or real filesystem searches.

### Implementation gates

1. Replace the AST skeleton comparison with typed lowering shared with the straight-line interpreter. Add nested-scope, move and match-coverage tests, including diagnostics for duplicate patterns and missing arms.
2. Compare reviewed Rust programs against independent expected outputs. Run both completion orders, simultaneous errors and cancellation between lane admissions. Require identical ordering, exact accounting and no new admissions after stop.
3. Persist frames in the local journal. Restart a subprocess after every row of the recovery table. Require no duplicate hit, skipped item, reused ticket or refunded budget.
4. Evaluate direct calls, sequential guest code and explicit joins on identical snapshots. Measure wall time, peak active reads, model-visible bytes, repair turns, incomplete-result reporting and total admitted operations.
