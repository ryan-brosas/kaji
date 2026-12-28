# A general source compiler for kaji-rust/1

[Planning index](README.md) · [Language profile](kaji-rust-1.md) · [Unified VM](unified-vm.md) · [Recursive compiler and tests](examples/native-guest/tests/bytecode/unified/frontend.rs) · [Guest type system](guest-types.md) · [Compiler diagnostics](guest-diagnostics.md) · [Resources and effects](guest-resources.md)

**Choose the lowering rule by AST node and expected type.** A program can combine any supported nodes that satisfy scope, type, ownership, control-flow and resource constraints. Adding a second loop or putting a join inside a branch should never require a new frontend. Keep one entry point for Kaji's code-mode tool, one verified image format and one continuation protocol.

The runnable Rust experiment implements a slice of this design. It compiles both [conditional reads](examples/native-guest/bytecode-guest.rs) and [collection searches](examples/native-guest/collection-guest.rs) from source. The old compilers remain comparison fixtures. The new path never calls them. It accepts this composition directly.

```rust
{
    let mut hits = kaji.collector(4)?;
    let enabled = kaji.exists("fn ").await?;
    if enabled {
        for (a, b) in [("missing", "reports_runtime_version")] {
            for row in kaji.join2(kaji.lookup(a), kaji.lookup(b)).await? {
                match row {
                    Err(e) => return Err(e),
                    Ok(None) => continue,
                    Ok(Some(n)) => { let k = n; hits.push(k)?; }
                }
            }
        }
    }
    Ok(hits)
}
```

The condition has its own constant. The pair spans pool indices 1 through 2. The first lane misses and the second contributes one line. Change `continue` to `break` and the collector stays empty even though the host settled both lanes. A false condition skips the entire join. The compiler still checks the skipped body.

## Replace the two entry paths

The [branch adapter](examples/native-guest/tests/bytecode/unified.rs) converts a smaller IR. The [collection adapter](examples/native-guest/tests/support/collection_frontend.rs) recognizes a whole block, extracts parameters and instantiates a fixed instruction sequence. Keep their accepted examples as compatibility tests. Remove source-shape dispatch from the harness entirely. A failed compilation returns diagnostics to the agent. Never retry under a more permissive engine.

| Boundary | Proposed Rust interface | Invariant |
|---|---|---|
| Parse | `parse(Source, Limits) -> Result<syn::Block, Diagnostics>` | One complete block. Preserve byte offsets and reject trailing tokens |
| Resolve | `resolve(&Block, &Profile, &Catalog) -> Result<ResolvedBody, Diagnostics>` | Each use names a local, constructor or authorized SDK member by stable ID |
| Check | `check(ResolvedBody, Expected) -> Result<TypedBody, Diagnostics>` | Each node has a concrete type, source range, potential effects and exit behavior |
| Lower | `lower(&TypedBody) -> Result<Function, Diagnostics>` | Every reachable block ends in one terminator with typed successor arguments |
| Admit | `admit(Function, Limits) -> Result<Plan, Diagnostics>` | Prove ownership and cost bounds, normalize edge moves and allocate registers |
| Load | `verify(assemble(plan)) -> Result<Verified, Diagnostics>` | Independently reconstruct operand validity and path ownership before any tool request |

These are production boundaries. The experiment fuses resolution, checking and lowering into a recursive `Builder` that emits the existing typed `Plan`. A failed pass discards the builder. Its `compile` returns only a verified image. Keep the resolved and typed bodies as compiler data structures with no interpreter, storage format or separate execution semantics.

## What the experiment accepts

| Source position | Implemented recursive rules | Current restriction |
|---|---|---|
| Entry and blocks | Sequential initialized `let` bindings, statement blocks, value blocks, parentheses, shadowing, final `Ok(value)` | Page or collector output. No annotations, assignment or user functions |
| Branches | Boolean conditions, nested `if` expressions, `else if`, unit branches with optional else | Value branches need both arms with identical register kind |
| SDK | `read(n).await?`, `exists(s).await?`, `collector(n)?` on reserved `kaji`, mutable collector `push(value)?` | Literal parameters. The fixed host reads the CLI fixture |
| Iteration | Pair destructuring over 1–4 literal string pairs, lane iteration over a binding or join expression | Each pair supplies one ordered left/right lookup group. No arbitrary iterators |
| Concurrency | `kaji.join2(kaji.lookup(a), kaji.lookup(b)).await?` | Arguments must project the same pair in order. No escaping future |
| Pattern dispatch | Three disjoint arms in any order, renamed bindings and a recursively lowered success body | Miss must break or continue the innermost lane loop. Error must propagate unchanged. The fixture host only yields hits and misses |

Reject attributes, method type arguments, unsupported paths, guards, macros, items and unknown nodes. The parser accepts more Rust syntax than the guest language. `syn` supplies syntax only. The harness never invokes rustc, expands a macro or loads a guest dependency during compilation.

The fixture caps source at 4096 bytes, queries at 128 bytes, collectors at 8 hits, registers at 32 and words at 128. It relies on trusted inputs for parser depth, host line bounds, collector overflow and fuel. A verified test image can still exceed these runtime limits. Keep untrusted programs out of the fixture.

## Lowering arbitrary supported trees

Use a closed match over `syn::Expr`, `Stmt` and `Pat` with an explicit unsupported diagnostic for each catch-all. A visitor can enforce global syntactic exclusions. It cannot choose evaluation order, decide which arm owns a value or install a loop destination. Use direct recursive calls for those choices.

1. Enter a lexical scope. Resolve each initializer before introducing its binding, so `let x = x;` sees the previous definition. Give every binding a fresh ID. Keep mutability on the binding and ownership on the value. Restore the previous name map at scope exit. Never restore the previous ownership state.
2. Check each expression against a contextual expectation such as value, unit, condition or pattern scrutinee. Separate `Flow::Value(Reg)`, `Flow::Unit` and `Flow::Diverges`. A semicolon discards a permitted value. A diverging branch supplies no argument to the merge. Report unreachable statements before encoding.
3. Resolve a call by receiver type, member ID, arity and parameter types. Evaluate receiver and arguments once in source order. Represent lookup specifications as inert values until join submission. Bind the catalog version and result schema to the call site. Recheck live grants at dispatch.
4. For an expression `if`, allocate then, else and merge labels. Lower each reachable tail into an edge argument of the same type. The fixture uses one destination and an `Assign` on each edge. Patch forward targets after emitting each region. Nested branches can grow without disturbing earlier offsets.
5. For a loop, evaluate the iterable once. Push a context containing header, continue cleanup, break cleanup and scope depth. Introduce pattern bindings only on the successful cursor edge. A nested loop gets its own context. Emit cleanup before every transfer, including early returns. Pop the context before compiling the next statement.
6. Decompose patterns by typed constructor. Check coverage and overlap before lowering bodies. Bind payloads only on matching edges. Generalize the current three tags with a decision tree over finite constructors. Forbid guards until their failure path can preserve a still-owned scrutinee.
7. Lower `await?` to submit, resume and error successors. A pending call stores invocation, group, lane, destination and resume PC. On recovery load the pinned image and [SQLite frame](unified-vm.md) directly. Never re-evaluate an argument expression to rediscover a pending operation.

### Worked control flow

```text
entry    out = New(4), flag = Call(exists, pool[0])
         Choose(flag, false -> done)
pairs    PairAt(pair, range=[1,3), exhausted -> done)
         Join(lanes, move pair)      // suspension
rows     Next(row, lanes, exhausted -> leave)
         Match(move row, hit, miss -> advance)
         Push(out, move hit)
advance  Jump(rows)
leave    Drop(lanes)
         Jump(pairs)
done     Return(move out)
```

This listing folds local moves. The executable version gives aliases fresh registers. `break` patches the miss edge to `leave`. Each `PairAt` destination identifies a validated half-open range and a frame cursor. Exhaustion resets that cursor for re-entry. The range belongs to the image and the offset belongs to the frame. Persist both identities when migrating an invocation. Changing the cursor layout requires a new image and frame version in production.

### Ownership and resource checks

At a merge, intersect definitely owned registers and union possibly owned registers. Reads require definite ownership. Definitions require absence on every incoming path. A move kills its source and a Boolean copy preserves it. Repeat to a fixed point across back edges. If one arm moves `fallback` into `page`, reading `fallback` after the merge fails even when the fixture condition usually selects the other arm.

The fixture clears iteration-local Boolean scratch slots at the continue target, including slots skipped by a branch. It requires owned temporaries to be consumed on repeated paths.

The production [verifier](../../packages/kaji-runtime/src/guest/ir/verify.rs)
records reads, definitions and reachable predecessors during the ownership
check. It propagates live inputs backwards through loops until stable. Each
destination clears registers that could arrive from a predecessor and have
no further use before redefinition. Clearing a vacant register is harmless,
so both incoming paths can share the cleanup without rewriting jumps.
The [frame tests](../../packages/kaji-runtime/src/guest/vm/tests.rs) check
both sides of a branch, a wait after the merge and historical replay.
General parallel move scheduling with typed scratch slots remains planned.

Compute upper bounds on the typed graph before allocation. Add sequential costs, take the maximum of exclusive paths per resource and multiply body cost by the proven trip bound. Include the final exhaustion check and count each join lane as a host operation. In the example the maximum is three requests, two simultaneously pending lanes and two pushes. Two sequential copies of the loop allow four pushes. A third needs a larger collector or explicit overflow handling. Use checked arithmetic and reject unknown bounds. Runtime quotas still apply after admission.

## Diagnostics and rollout

Keep an origin table from byte ranges to node IDs, IR operations, emitted PC ranges and suspended call sites. Return stable diagnostic codes with the primary span, related definition or move, expected and actual types and a short repair. For a moved value, point at both the use and the consuming edge. For an unsupported method, list only authorized signatures. The [diagnostics experiment](guest-diagnostics.md) records expression ranges per emitted word and reports selected structured errors. Full causal chains and durable maps remain planned.

1. Run both original programs through the recursive compiler and compare outputs against the adapters. Exercise mixed source, renamed bindings, independent ranges, nested branches, reordered arms, misses and invalid moves. Run the crash matrix using the recursively compiled collection image.
2. Add a bounded generator for well-typed trees and a separate mutation suite for invalid trees. Compare ordered requests, effects, failures and output against a reference evaluator. Require alpha-renaming and harmless parentheses to preserve behavior. Require rejected trees to create zero operation rows.
3. Introduce typed errors, cost admission, source maps, parser isolation and independent image and frame validation. Exercise crashes on mixed branches and nested cursor re-entry. Require identical remaining effects after every restart.
4. Route the harness through the verified API once those gates pass. Retain old image readers for pinned sessions or explicitly require a fresh invocation. Remove the restricted adapters from active compilation and keep their golden traces.

## Run the experiment

From the repository root after [fetching dependencies](native-code-mode.md#run-the-comparison), run the trusted fixture suite.

```sh
cd docs/planning/examples/native-guest
forge test --no-llvm-fallback --locked --offline --test bytecode unified -- --nocapture
```

The [planning regression runner](examples/regressions.sh) also includes these tests.
