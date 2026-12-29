# The kaji-rust/1 type system

[Planning index](README.md) · [Language profile](kaji-rust-1.md) · [Source compiler](guest-frontend.md) · [Unified VM](unified-vm.md) · [Runnable constraints](examples/guest_types.rs) · [Compiler diagnostics](guest-diagnostics.md) · [Resources and effects](guest-resources.md)

**Infer local values, require explicit function boundaries and allow borrows only during synchronous work.** An agent should be able to transform typed tool results with ordinary Rust expressions. At each suspension Kaji must know exactly which values it owns, how large they can get and how to restore them on a different worker.

This is a proposed contract for the full profile. The [current frontend](examples/native-guest/tests/bytecode/unified/frontend.rs) emits seven register kinds and checks a smaller grammar. It cannot yet compile the program below. The [experiment](#run-the-experiment) tests individual checker decisions independently. Keep the existing subset available while introducing features through the profile manifest. Advertise only the features actually implemented by the selected worker.

## One program from source to checkpoint

Suppose an agent wants to look up two symbols and attach the current revision to each hit. It should pay for two lookups even when there are no matches. The helper and callback run locally.

```rust
{
    struct Tagged<T> { revision: u64, value: T }
    enum Decision<T> { Keep(T), Skip }

    fn tag<T>(revision: u64, value: T) -> Tagged<T> {
        Tagged { revision, value }
    }

    fn classify(hit: Hit) -> Decision<Hit> {
        if hit.line > 0 { Decision::Keep(hit) } else { Decision::Skip }
    }

    let revision: u64 = 42;
    let stamp = |hit: Hit| tag(revision, hit); // rejected here, move below the join
    let rows = kaji.join2(kaji.lookup("open"), kaji.lookup("close")).await?;
    let mut out = kaji.collector(2)?;
    for row in rows {
        match row {
            Ok(Some(hit)) => match classify(hit) {
                Decision::Keep(h) => out.push(stamp(h))?,
                Decision::Skip => continue,
            },
            Ok(None) => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}
```

**The first draft fails.** The ordinary closure captures `revision` by shared borrow. Its last use comes after the join. Even though `revision` is a copyable integer, this capture leaves a live loan at suspension. More importantly, v1 excludes closure environments from checkpoints. Moving the definition of `stamp` immediately **after** the join fixes both problems. Adding `move` alone would still leave an opaque closure in the frame. The number 42 is a display label. Only the host can establish the actual snapshot identity of a hit.

| Step in the repaired program | Checker decision | Runtime consequence |
|---|---|---|
| Collect items | Define distinct IDs for `Tagged`, `Decision`, `tag` and `classify` | No instructions for declarations |
| Check the join | Each lookup is an inert read descriptor. The outer result unwraps to `[Result<Option<Hit>, ToolError>; 2]` | Persist the revision, group and lane descriptors. Reserve the result slot without initializing it |
| Check `stamp` | Create one closure identity with environment `(&u64,)`. Instantiate `tag` with `T = Hit` | Read the borrowed integer by copy and consume each argument once |
| Allocate `out` | Infer `Collector<?a>` with capacity fact 2. `push` adds `?a = Tagged<Hit>` | Allocate one bounded owner, even on the all-miss path |
| Check the match | Every reachable nondiverging arm has type `()`. Errors propagate out of the invocation | Preserve lane order and end local loans on each exit |
| Project result | Require `Tagged<Hit>` to have a bounded, authorized output representation | Freeze the collector and project zero to two records |

The second match checks both variants even if a particular host always issues positive line numbers. Treat an empty successful search separately from a failed lane. A compile-time unknown element type is also different from a collection whose **runtime length** happens to be zero.

## Compiler boundaries

Two implementation shapes fit the existing [typed plan](unified-vm.md#typed-ir). Extending `Kind` with recursive payloads and unification variables would keep a single pass for simple blocks. It also makes the assembler responsible for unresolved names, borrowed values and source diagnostics. Choose a separate inference arena and freeze its results before IR construction. Keep one executable IR.

```text
syn::Block
  -> resolve(items, scopes, catalog)       -> ResolvedBody
  -> infer(signatures, expressions)        -> TypedBody
  -> specialize(reachable instances)      -> typed control-flow blocks
  -> check_moves_loans_effects_and_cost    -> CheckedFunction
  -> allocate_and_encode                  -> Image
  -> independently verify                 -> Verified
```

| Owner | Data it owns | What can leave it |
|---|---|---|
| Resolver | Declaration IDs, local IDs, separate type and value namespaces, constructor paths and spans | Resolved references or errors |
| Inference context per body | Fresh variables, equality constraints, expected types and their source origins | Fully solved types with rigid parameters allowed inside a generic definition |
| Program type table | Interned constructors, definition layouts, property summaries and concrete signatures | Stable image-local type indices |
| Flow checker | Initialized places, moves, loans, cleanup edges, capture modes and effects | Checked operations with explicit transfers and legal suspension points |
| VM and loader | Validated layouts, frame slots, operation receipts, limits and schema versions | Bounded values and authorized output projections |

Use Rust newtypes for `DefId`, `LocalId`, `TyId`, `InferId`, `LoanId` and `BlockId`. Keep inference substitutions in the compiler. A wire ID is meaningful only inside its pinned image. Source offsets, pointer addresses, host enum layout and map iteration order must never determine a persisted type identity.

## Type vocabulary

| Family | v1 decision |
|---|---|
| Scalars | `()`, `bool`, `i64`, `u64`. Checked integer arithmetic. Conditions require `bool`. Represent divergence with a control-flow outcome |
| Text and bytes | Bounded owned `String` and `Bytes`, immutable literal views and short synchronous `&str` views. SDK calls materialize owned arguments before submission |
| Products | Fixed tuples, homogeneous `[T; N]` and nominal named-field structs |
| Sums | `Option<T>`, `Result<T, E>` and finite named enums with unit, tuple or record variants |
| Containers | Bounded owned `List<T>` and a unique mutable `Collector<T>`. Arrays retain exact length |
| SDK values | Opaque handles, owned page data, hits, error records and request descriptors defined by the pinned catalog |
| Callables | Named function items and unique closure types. Resolve every call target statically |
| References | Shared `&T` or exclusive `&mut T` with compiler-inferred local regions. No source lifetime parameters |
| Internal terms | Flexible inference variable, rigid generic parameter, diagnostic poison and uninhabited control-flow edge. None can be encoded as runtime data |

Track **type**, **bounds**, **ownership** and **authority** separately. Two `List<Hit>` values can have different maximum lengths. Two equal handle types can refer to different workspaces. Unifying types cannot widen a grant. A host schema can declare a handle copyable while requiring reauthorization on every use.

Derive a small set of properties from the constructor and its arguments. Use a closed property table instead of a guest trait solver.

| Property | Example rule | Consumer |
|---|---|---|
| `Copy` | Scalars and declared copyable IDs. Tuples and arrays require all elements to qualify. User structs and enums move by default | Place reads |
| `Storable` | Bounded owned data with no loans, pending operations, closures or mutable collectors inside | Aggregate construction |
| `Checkpoint` | Stable, bounded representation. A unique collector may use a dedicated frame codec if its elements are storable and checkpointable | Suspension maps |
| `Project` | Explicit output schema and recursively projectable fields. Apply field redaction and grant checks at projection | Outer return |
| `LaneSafe` | Owned immutable request data with approved read effects and sufficient budget | Parallel submission |

A shared reference can be duplicated within its region, with the same underlying loan obligation. An exclusive reference cannot. Copyability alone never proves storage, projection or suspension safety. For example, an owned error record can be checkpointable while its private provider details remain unprojectable.

## Inference and constraints

Use bidirectional checking. `infer(expr)` synthesizes a type from a known value or signature. `check(expr, expected)` pushes information down into literals, closure parameters, empty collections, constructors and branch tails. Both record constraints with an origin span and a reason.

1. Collect item headers first. Resolve an initializer in the old scope before installing its pattern bindings. Give a shadowed name a fresh ID. Reject duplicate items, unbound paths and attempts to shadow reserved SDK names.
2. Create one inference context per function or entry body. Locals are monomorphic. All uses of a collector or a closure share the same variables. Freshen only declared generic parameters at each call or constructor use.
3. Resolve substitutions before each equality. Equal terms succeed. Bind a flexible variable only if the resolved right side does not contain it. Equal constructors require identical definition IDs, arity, array lengths and pairwise compatible arguments. Distinct rigid parameters cannot unify.
4. Propagate branch expectations to both sides. Merge normal tails by equality. `return`, `break` and `continue` supply no value. An `if` without `else` used as a statement must produce unit on its normal path.
5. Solve deferred member and numeric obligations after equalities stabilize. A bare integer defaults to `i64` only when unconstrained and representable. Array sizes, capacity literals and indices require nonnegative checked values. Reject mixed signedness and implicit narrowing. No truthiness or implicit string parsing.
6. Reject any remaining unknowns. Report the earliest useful cause and its constraining use. Discard a failed body or roll back its substitutions before testing an alternative. Never emit code from diagnostic poison.

```text
let x = None;                   x : Option<?0>
let y: Option<Hit> = x;         ?0 = Hit
let c = kaji.collector(2)?;     c : Collector<?1>, capacity <= 2
                                no use constrains ?1 -> annotation required
?2 = List<?3>, ?3 = ?2          occurs check fails after substitution
```

Allow `let mut c: Collector<Hit> = kaji.collector(2)?;` as an explicit repair. The expected result of `Ok` fixes the error side of the entry to the SDK's guest error type. `?` requires an enclosing compatible result. Use only identity or catalog-declared total error conversions, including lane errors. No user-defined `From` search. Preserve admission failure, tool failure and VM traps as separate outcomes.

For implementation, start with a substitution vector and a bounded worklist. Intern resolved types. Use path compression for variable chains and memoize pairs already compared within a solve step. Charge visited nodes, expansion depth and generated constraints, including failed candidates. An occurs check prevents cycles but does not prevent exponential expansion of repeated subtrees.

## Generics and nominal declarations

Support explicitly declared type parameters on functions, structs and enums. Function inputs and outputs are annotated. Type arguments can be inferred or specified with `::<T>`. Array sizes are literal constants in this profile. No higher-ranked types, user traits, specialization rules, const arithmetic or lifetime generics.

Check a generic body once under rigid parameters. A body `fn duplicate<T>(x: T) -> (T, T) { (x, x) }` fails because the second move requires `T: Copy`. Allow an explicit closed bound such as `T: Copy`. Propagate storage requirements from data layouts to the relevant concrete instantiation. A generic function cannot inspect unknown fields or call a method merely because all current callers happen to pass a matching struct.

Specialize reachable instances by `(DefId, concrete type arguments)`. Check the full call graph for cycles before expansion, including calls through callbacks. Reuse identical instances, sort emitted definitions deterministically and reject the next instance before exceeding the specialization or bytecode budget. Reject growing recursion such as `f::<List<T>>()` even if it appears under a branch. Recheck concrete sizes, effects and frame limits for each specialization.

For records, resolve fields by name, evaluate expressions in written order and encode fields in declaration order. Reject missing, duplicate or inaccessible fields and field-update sugar initially. Equal field sets do not imply the same type. Reserve SDK constructors so a guest cannot forge a `Hit`. Reject recursive value layouts, including mutual recursion through containers. Method resolution uses a finite SDK table, with no arbitrary `impl` blocks.

For enums, assign variant tags in declaration order within the versioned image. Check destructuring against the selected constructor and instantiate payload types before binding names. Use a constructor matrix for exhaustiveness. Specialize rows by tag, recurse into payload columns and report a missing witness, for example `Ok(Some(Decision::Skip))`. Bound the matrix and reject excess complexity. A wildcard cannot silently discard an unhandled tool error. Keep guards and overlapping or-patterns out of the first implementation.

## Collections and size facts

The runtime supports bounded [map and filter](guest-release-a.md#closuresv1)
and [fold](guest-release-a.md#foldsv1) over owned iterators. The callback
is inlined and synchronous. [IndexedV1](guest-release-a.md#indexedv1) supports
owned `nth` and `get(i).copied()` on scalars. [BorrowedV1](guest-release-a.md#borrowedv1)
supports immediate matching for scalars, hits and strings. Borrowing
arbitrary elements, general `FnMut` and generic specialization remain
design targets.

Use a side table of proven upper bounds for length, encoded bytes, live heap bytes and iterations. Track peak live bytes separately from total allocation work. All formulas use checked arithmetic. Overflow or missing catalog limits fail admission before the first call.

| Operation | Typing and transfer | Bound |
|---|---|---|
| `[a, b]` | Unify both operands with `T` and move them into `[T; 2]` | Exactly two elements |
| `for x in xs` | Move the collection once and move one element out per successful cursor step | At most the input length plus one exhaustion check |
| `xs.get(i)` | Return `Option<&T>` tied to a shared loan on the container. Restrict this transient option to immediate synchronous matching | No clone, no out-of-range trap |
| `xs.map(f)` | Consume `List<T>` and call a synchronous `FnMut(T) -> U` for each item | Output length equals input length. Charge the body once per item |
| `xs.filter(p)` | Inspect each item through `&T`, end that loan, then move accepted items | Output length at most input length |
| `xs.fold(seed, f)` | Move an accumulator `A` into each call and require a fresh `A` result | One live accumulator between steps. Prove a byte bound after every step |
| `out.push(x)?` | Briefly acquire exclusive access, consume `x` and restore the owner on success | One additional item. Check bytes and capacity before committing mutation |

An empty literal requires an expected element type. Indexing with `[]`, implicit collection cloning and general iterator implementations remain unavailable. A borrowed `get` result is an internal temporary, never a storable guest record. Use an owned projection before mutation or suspension. For grouping later, require ordered keys, entry and key-byte limits, and explicit collision semantics before enabling maps or sets.

At a branch take the larger bound for mutually exclusive results. Across sequential loops add their potential pushes. In the example there are two lanes and at most one push per lane, so a capacity of two suffices. A `join2` inside a four-element outer loop admits up to eight lookups. A successful count bound alone says nothing about total bytes. The SDK must also supply a maximum encoded size per hit. Reject a statically impossible size under the profile. Keep checked runtime capacity failure for data-dependent outcomes where the profile permits a fallible push.

## Functions and closures

Start with synchronous free functions at the top of the entry block. Collect signatures before bodies, allow forward calls and reject nested item definitions, recursive cycles and implicit access to entry locals. A named function must receive its inputs as parameters. Support `return` and a final expression. Require all normal exits to produce the declared output. A helper's `?` exits that helper, while a caller's `?` acts on the returned value.

For the first backend, inline concrete functions into typed blocks. Evaluate arguments once, left to right, before entering the callee. Give each invocation fresh local IDs, a return block and its own cleanup depth. Clear the caller's loop targets during lowering so a helper cannot break its caller's loop. Reject an expanded body over budget. Introduce explicit VM call frames only if measurements justify the extra checkpoint state.

A closure gets a unique identity, parameter tuple, result, capture list and callable mode. Infer unannotated parameters from a known combinator signature or the first constrained direct call. Every later use must agree. An unconstrained callback needs an annotation. A different closure at the same signature still has a distinct type. Reject branches returning unrelated closures.

| Strongest access in the body | Callable mode | Legal use |
|---|---|---|
| Inspect shared data or copy a scalar | `Fn` | Direct call or repeated callback |
| Update a captured local | `FnMut` | Repeated sequential calls with exclusive access to the closure |
| Move a captured noncopyable value out | `FnOnce` | One direct consuming call |

Capture **storage** and **call mode** are different. `move |x| compare(x, limit)` can own a copied limit and still implement `Fn`. A callback that moves an owned page out of its environment requires `FnOnce`. Reject it at `map` even when the current list happens to have one item. Consuming a parameter supplied afresh on each call does not consume a capture.

Walk free place uses after name resolution. Coalesce overlapping paths at their shortest necessary ancestor. Infer shared, exclusive or owned capture and emit a synthetic environment parameter with a direct call target. Bind borrowed captures from construction through last possible use, including all loop iterations. Enforce the callable mode at the call site. Reject escaping closures, storing them in aggregates, async closures, captures of the host context and callbacks that submit tools. No guest vtables, host function pointers or serialized closures.

## Ownership and borrowing

Represent a place by a local ID and a sequence of projections. Distinct struct fields and tuple slots are disjoint. Ancestors and descendants overlap. Conservatively treat all dynamic indices into the same collection as overlapping. A variant payload is accessible only on a proven tag edge. Start with direct local references and synchronous borrowed parameters. Reject returning a reference, storing one in a user type, reborrowing an exclusive reference into another live alias, or using a local after it leaves scope.

```rust
fn line(hit: &Hit) -> u64 { hit.line }

let n = line(&hit);    // loan ends at the call
out.push(hit)?;        // move is legal
```

A shared loan permits shared reads and forbids overlapping writes and moves. An exclusive loan requires initialized mutable storage and rules out every overlapping use except through that loan. A reference passed to a helper is valid only for the synchronous call. Enforce these checks on implicit receiver borrows too. Evaluate `out.push(stamp(h))` by resolving the simple receiver place, evaluating the argument and taking the short exclusive loan at the push. Reject argument expressions that access the same receiver until a two-phase borrow rule exists.

### Flow algorithm

1. Expand destructuring into a tree of move paths. For `let value = tagged.value;` mark only the field moved. Reading `tagged.revision` remains valid. A whole-value use requires every field. Reject partial moves out of indexed collections and SDK-opaque records.
2. Compute backward reference liveness on the control-flow graph. For each instruction, `live_in = uses ∪ (live_out − defs)`, with `live_out` the union over successors after edge arguments are mapped. Include references held by closure captures. End a loan after its final reachable use on each path. Keep the source loan alive while any alias remains.
3. Run a forward worklist over initialization and active loan sets. Intersect definitely initialized paths and union possibly live owners and loans at joins. A read requires definite initialization. A fresh destination must be absent on all paths. A move kills the source unless its type is copyable. A write to a previously moved field can restore the parent only when all siblings are initialized.
4. Revisit loop headers until no fact changes. A value moved every iteration must be replenished on **every** back edge, including `continue`. A loop may execute zero times. Cleanup on `break` drops the remaining cursor and transfers control to the exit. Return and error edges end loans before dropping their owners.
5. Before each suspension, require no live loan, callback environment, partially initialized aggregate or unsent descriptor in the saved frame. End dead loans and drop dead data first. For a surviving sibling of a moved field, extract an owned local or reject the source with that suggested repair.

A branch that moves a page on only one side leaves it possibly owned and unavailable for a later unconditional read. Insert an edge drop if the page is dead after the merge. Never fix such a conflict by implicitly copying the page. Use [the VM's must/may analysis](unified-vm.md) again after lowering. The bytecode verifier must independently reject ownership violations even when a compiler bug omits a move or drop.

## Tool effects and durable execution

Keep effect summaries alongside signatures. Separate pure computation, local mutation, descriptor construction and host submission. The entry block is the only suspension boundary in this profile. Helpers and callbacks can transform owned results and use short loans. Only the entry may submit authorized tools. Future async helpers would need explicit resumable frames and transitive effect summaries.

A tool call takes a typed parameter record generated from the pinned catalog. Resolve required fields, optional fields and enum alternatives before lowering. Distinguish missing from explicitly nullable fields when the schema supports both. Reject an unsupported schema during catalog construction instead of silently accepting untyped values. Validate returned payloads against that same schema and byte limits before writing a destination. A tool signature never grants permission.

| Point | State that may survive | Required check |
|---|---|---|
| Before submission | Owned values, normalized arguments, PC and lane ordering | End argument loans, validate all effects, freeze requests and reserve slots |
| Waiting for receipts | Frame version, image and catalog identities, group ID, lane states and fuel | Pending destinations remain uninitialized. Preserve settled successes and errors |
| Resume | Verified value tags, lengths, ownership bitmap and initialized outputs | Reject mismatched schemas or stale grants. Resume after the original await |
| Final projection | Bounded result and evidence references | Freeze the collector once. Enforce output policy and retain receipt provenance |

A synchronous borrow cannot cross a durable checkpoint merely because the VM normally writes a transaction per instruction. Lower loans to verified local operations within a bounded synchronous region. Persist a resumable frame only at its boundaries. If an interruption lands inside, replay from the prior committed boundary with no external effects in between. Account for the maximum region cost before entering. Reject oversized regions or split them where no loans remain. Version this protocol separately from the [current SQLite fixture](unified-vm.md#run-the-crash-matrix).

## Diagnostics and release gates

Return a diagnostic code, primary byte span, related spans, expected and actual types and one local repair. Do not expose unauthorized catalog entries. Sort by source order and suppress errors caused only by a poisoned subexpression.

| Proposed code | Failing case | Evidence and repair |
|---|---|---|
| `T001` | Unconstrained `None` or empty collector | Point at the binding and suggest a concrete type annotation |
| `T002` | One branch returns `Hit` and another `Page` | Show both tail spans and suggest a common projection or explicit enum |
| `T003` | Unhandled `Err` variant | Give the missing constructor witness and an explicit propagation arm |
| `T004` | Generic body moves `T` twice | Show both uses and suggest a borrow or a justified `Copy` bound |
| `T005` | Loan conflicts with push | Identify the last use of the borrowed element and end the read first |
| `T006` | Closure live across join | Show capture, await and later call. Move construction below the await |
| `T007` | Consuming callback passed to `map` | Identify the moved capture and suggest passing data as a per-item input |
| `T008` | Specialization or size limit exceeded | Report computed bound, limit and expression responsible |

Implement in dependency order. A phase ships only after its negative tests reject before the first tool operation.

1. **Types and signatures.** Replace fixed frontend kinds with interned types. Preserve the existing branch and collection traces. Test ambiguity, occurs checks, numeric overflow and shadowing.
2. **Data and functions.** Add nominal constructors, payload matching, generic checking and specialization. Test missing variants, equal layouts with distinct identities, recursive calls and expansion caps.
3. **Moves and loans.** Add projection-aware flow facts, helper borrows and edge cleanup. Test zero trips, early errors, sibling access, double moves and aliases surviving branches.
4. **Closures and collections.** Add capture inference and bounded combinators. Test a consuming capture, repeated mutation, ordered output and peak byte limits.
5. **Durability.** Compile the repaired example through the real frontend. Require the original to fail before submission. Interrupt before and after each legal checkpoint and compare operation IDs, final values and remaining effects with uninterrupted execution.

## Run the experiment

The [Rust fixture](examples/guest_types.rs) uses hand-built constraints. It checks substitution through constructors, fresh generic calls, context for `None`, indirect cycles, nominal identity, disjoint fields, overlapping loans, suspension and callback eligibility. It uses pre-resolved IDs and explicit loan endings. It does not parse source, infer loan endpoints, generate bytecode or prove recovery. The cases are included in the [planning regression suite](examples/regressions.sh).

From the repository root, run the tests with [pinned Prism Forge](verification.md#prism-forge).

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/fixtures/Cargo.toml --target-dir target/fixtures --test guest_types
```
