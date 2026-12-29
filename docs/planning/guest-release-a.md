# Release A guest contract

[Release A](release-a.md) · [Direct action contract](read-path.md) · [Full language](kaji-rust-1.md) · [Verified VM](unified-vm.md)

**A6 must execute a dependent read, a bounded loop and two independent reads in one general interpreter.** A host recognizing two fixed source shapes cannot pass. The model writes a Rust block. The profile ID is `kaji-rust/1`, with a versioned feature manifest for A. The larger type-system and compatibility guides describe later work.

## Implemented profile limits

The `guest` feature uses one checked register image for the dependent, collection and paired cases. Source is capped at 8 KiB, 1,024 tokens and depth 32. Integer literals are 1–65,535. An [element position](#indexedv1) or a direct operand of [an ordering comparison](#orderedv1) can also use zero. Arrays and collectors are bounded to 32 entries. Guest Find defaults to eight files, leaving room for a lookup and a read per file under the 32-child turn ceiling. An explicit [file limit](../releases/program.md#find-granted-files) can cover a complete 32-file page. Both forms reject incomplete lists. Paired operations split remaining physical bytes at admission. Unused bytes return after both workers complete. A resumed missing lane uses the original operation reservation and still pays for any new physical reads.

The [read catalog](../releases/program.md#discover-built-in-reads)
is available to saved programs and model-authored guest blocks.
`sdk_search` lowers to existing constant, array and option operations.
The [session test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
compares a later cited read with and without a preceding search. The
[VM test](../../packages/kaji-runtime/src/guest/vm/tests.rs) restores
the descriptions across a suspended file operation.

### Saved program evidence

[Program checks](../releases/program.md#require-a-reviewed-program) report
the verified image profile, operations, identity and static bounds.
[CLI tests](../../apps/cli/tests/program.rs) run the [async block](examples/native-guest/async-guest.rs)
and [collection block](examples/native-guest/collection-guest.rs) unchanged
against a copy of the CLI tests. Both use `ReleaseA`. The second checks a
complete miss and three ordered hits against the original byte ranges.
The [synchronous block](examples/native-guest/guest.rs) and
[single-line bytecode fixture](examples/native-guest/bytecode-guest.rs)
use prototype APIs. The CLI rejects them with `A001` and `S001` respectively.

The [named string cases](../../apps/cli/tests/program.rs) use the same checked
image in the saved-program CLI and the guest interpreter. They reject
duplicate keys, oversized inputs and a changed unused key. Passing Rust
source as a string makes zero tool calls. The input fixture can select a
path but cannot grant it.

## CollectionsV1

Guest programs can select a bounded subset of files and skip a complete
lookup miss. This [restart test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
reads up to two files in reverse Find order. It stops the process after
the first miss and checks that recovery never repeats the search.

```rust
{
    let mut pages = kaji.collector(2)?;
    for file in kaji.find("**/*.rs").await?.into_iter().rev().take(2) {
        let Some(hit) = kaji.lookup_in(file, "fn replay(").await? else { continue; };
        pages.push(kaji.read(hit, 3).await?)?;
    }
    Ok(pages)
}
```

- Use `if let` or `let … else` with `Some` or `None`. A `Some` payload can
  bind a name, a pair such as `(file, query)`, or `_`. The `else` block of
  a `let` statement must exit with `continue`, `break`, or an early error.
  Ambiguous and incomplete lookups still propagate errors through `?`.
- A `for` loop consumes its list, array or typed collector. In the loop
  head, start an adapter chain with `.into_iter()`. Apply `.rev()`,
  `.skip(n)` and `.take(n)` in source order. Counts must be unsuffixed
  integer literals from 1 through 32. Handle join results explicitly.
  The checker rejects slicing a collection of pending results.
- The outer `?` on `join2` handles admission. Handle each settled lane
  inside the loop with `?` or an exhaustive match. The [checker](../../packages/kaji-runtime/src/guest/check/tests.rs)
  follows pending results through pairs, options, lists and collectors.
  Discarding them, returning them inside a success value or using `break`
  to skip pending lanes gives `T003`. A propagated error can still exit
  the loop. The [session test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
  checks that a discarded join starts zero operations.
- The checker bounds each step by its input length and the loop by its
  remaining length. The example reserves at most five operations and two
  pushes. The VM charges fuel for each step and transforms the owned queue
  in place. No iterator or borrow crosses a suspension. File grants stay
  unchanged.

The compiler marks images that use these features with `CollectionsV1`.
Keep a compatible reader for their recovery. Programs using only Release A
features retain the previous image format and existing sessions can resume.

## NamedV1

Declare private records, enums and synchronous helpers at the start of
the guest block. Only the entry block can call tools. This example keeps
the hit and read length together until the read.

```rust
{
    struct Snippet { hit: Hit, lines: u64 }
    fn plan(hit: Hit) -> Snippet { Snippet { hit, lines: 3 } }
    let Some(hit) = kaji.lookup("fn load(").await? else { return Err("missing"); };
    let Snippet { hit, lines } = plan(hit);
    Ok(kaji.read(hit, lines).await?)
}
```

- Fields are named. Equal layouts with different type names stay distinct.
  Expressions run in written order, and records store fields in declaration
  order. A local record's fields have separate owners. After moving a field
  you can use its siblings. Whole-record access requires every field.
- Enums support unit variants and variants with one payload, such as
  `enum Decision<T> { Read(T), Skip }`. Use qualified constructors such as
  `Decision::Read(hit)` and an exhaustive `match`. Output uses a JSON object
  for a record or a variant with a payload, and a string for a unit variant.
- Annotate each helper parameter and return type. Use `bool`, `u64`,
  `String`, `File`, `Hit`, `Page`, `ToolError`, `()`, pairs, `Option<T>`,
  `Result<T, ToolError>` or named types. One inferred type parameter per
  declaration is supported. Handle results before putting them in records
  or enum payloads. Helpers may call later declarations. Both `return`
  and `?` exit only the current helper.
- The checker validates unused helpers too. It rejects captures, recursive
  calls, recursive layouts, and tool calls inside helpers before dispatch.
  It allows 16 declarations, 16 fields or variants per type, eight arguments
  per helper, eight nested calls and 64 inlined calls per checked body.
  Each expanded type must fit within 256 nodes. The final image still has
  the 1,024-register, 4,096-instruction and 100,000-fuel limits.

The compiler inlines helper calls into the existing register image. A
[restart test](../../packages/kaji-runtime/src/driver/guest_tests.rs) keeps
record data across an awaited lookup and checks the exact operation history
after a process exit. Programs with declarations require a NamedV1 reader.
The Release A and CollectionsV1 image formats are unchanged.

## SharedV1

A synchronous helper can inspect an owned local and leave it available for
the next operation. Here the helper reads the hit's starting line. The
caller still owns the handle needed to read the page.

```rust
{
    fn line(hit: &Hit) -> u64 { hit.line }
    let hit = kaji.grep("fn load(").await?;
    let start = line(&hit);
    Ok((start, kaji.read(hit, 3).await?))
}
```

- Pass `&local` or `&record.field` to a parameter named with an immutable
  binding, such as `hit: &Hit`. A helper can forward that parameter directly
  to another shared parameter. Only helper inputs may declare references.
- Read a hit's `line`, a record's direct `bool` or `u64` field, or a scalar
  through `*flag` or `*count`. Use `is_empty()` on `&String` and on `&[T]`
  for arrays and lists. A hit's line number is metadata. It cannot supply
  the bounded 1–64 count for `read`.
- Arguments run left to right. After a shared argument, later arguments
  can read the same place or move a disjoint field. A move of the borrowed
  place, a move of its containing record or an await must wait until the
  call returns. A whole-record borrow requires every field to be available,
  even if the helper uses just one.
- Mutable references, borrowed collectors, pending results, stored or
  returned references, and moves out of a shared input fail admission.
  Helpers retain the NamedV1 recursion, effect and expansion limits.

The compiler binds a shared parameter to the caller's existing registers.
The verifier checks ownership on every incoming path. Read instructions
produce owned scalar values. No reference or borrowed copy of a handle,
record or array enters a saved frame. Blocks declaring shared parameters
require a SharedV1 reader. Earlier images keep their wire format and
fingerprints.

## ClosuresV1

Use inline `filter` and `map` in an entry-block `for` loop. This example
keeps hits on a particular line, attaches a read count and reads each
selected hit once.

```rust
{
    let target = 23;
    let lines = 2;
    let hits = [kaji.grep("fn load(").await?, kaji.grep("fn save(").await?];
    let mut pages = kaji.collector(2)?;
    for (hit, count) in hits.into_iter()
        .filter(|h| h.line == target)
        .map(|h| (h, lines))
    {
        pages.push(kaji.read(hit, count).await?)?;
    }
    Ok(pages)
}
```

- `map` consumes an item and returns one owned value. `filter` takes a shared
  item and returns a Boolean. Use `*n` for a scalar, `h.line` for a hit or a
  direct scalar field for a record. A successful predicate forwards the
  original item. Handle pending results before either adapter.
- A closure can copy an outer scalar or pass `&local` to a shared helper.
  It cannot consume a captured owner, mutate a collector, submit requests,
  use `?`, return early, or leave the adapter. Use one unannotated parameter.
  Stored, `move`, nested and async closures are unsupported.
- Each adapter processes its entire bounded input in source order before
  the next adapter begins. Put `take` first to reduce callback work.
  Both adapters charge the body at the input bound, even for a filter
  that might reject every item. Private queues hold at most 32 items.
  Only explicit user pushes count against the user's collector capacity.
- Callbacks and helper calls share the 64-expansion limit. Admission checks
  repeated text and label allocations against the 1 MiB owned-byte budget.
  Actual receipts also consume that budget during execution.

The compiler inlines each callback into a bounded loop. The VM can
[resume a partially filled queue](../../packages/kaji-runtime/src/guest/vm/tests.rs)
using only owned values, the program counter and remaining credits.
Closure code and references never enter a frame. Programs with callbacks
require a ClosuresV1 reader. Earlier image formats and fingerprints are
unchanged.

## LengthsV1

Use `.len()` or `.is_empty()` on a local string, list, array or collector.
The receiver stays available. A string length counts UTF-8 bytes. A
collection length counts items currently present, including after a
[resume](../../packages/kaji-runtime/src/guest/vm/tests.rs). A direct record
field and a shared helper input support the same reads.

A length is a copyable `u64` and can be zero. Use `.is_empty()` for the
zero case. A length cannot stand in for a positive `read_at` line or a
bounded read count, even through a helper or branch. Counting pending
results still leaves each one to handle. The [CLI example](../releases/program.md#count-matches)
checks zero, one and two matches with the same two lookups.

The new instruction requires a LengthsV1 reader. Existing shared
`is_empty()` calls keep their original instruction. The image can include
pinned string payloads, and each measurement costs one instruction.

## MatchesV1

The [multi-match operations](../releases/program.md#read-several-matches)
return an owned list of zero to eight hits from one complete Grep.
`grep_all_in` consumes a granted file handle. The unscoped version searches
only the current grants. A ninth result fails the operation. Incomplete
coverage always fails, even if no hits appeared on the current page.
Existing unique searches still reject ambiguity.

The [CLI comparison](../../apps/cli/tests/program.rs) checks the paths, revisions,
line numbers, byte ranges and returned text against direct dispatch. The
[VM test](../../packages/kaji-runtime/src/guest/vm/tests.rs) restores each
read from a saved list without repeating the search. The checker budgets
the loop for eight hits even when a particular query returns fewer. The
[image verifier](../../packages/kaji-runtime/src/guest/ir.rs) requires
MatchesV1 for either new operation. Programs using only earlier operations
keep their existing profiles.

## What the agent sees

Expose `fabric_exec` with one source string. Bind the language, source size, feature manifest, descriptors, evidence scope and remaining budget in the host. The model may request narrower limits. Reject unknown options and profiles. Never retry source as TypeScript, shell, Cargo input or a more permissive Rust dialect.

| Feature | Required for A | Deferred or rejected |
|---|---|---|
| Source | One complete block, immutable locals, UTF-8 literals, positive bounded integer literals, tuples and bounded literal arrays | Items outside NamedV1, imports, attributes, macros, paths into host crates, raw pointers, unsafe blocks and arbitrary dispatch |
| Types | Local inference against concrete SDK signatures. Owned strings, booleans, integers, file and hit handles, pages, bounded lists, pairs, Option and Result | Traits, escaping closures and references across suspension |
| Control | Scalar equality, `if/else`, exhaustive non-guarded patterns over supported types, `?`, early error, final `Ok`, bounded `for`, `break` and `continue` | Unbounded loops, recursion, dynamic iterators, effectful callbacks and detached tasks |
| State | One mutable form for a capacity-checked local collector. Allow a synchronous push with one consumed item | General reassignment, aliasing a mutable value, retaining a borrow or serializing host objects |
| Async | Immediate awaited SDK reads and a special two-lane join over independent read-only requests | Stored futures, dynamic fan-out, nested arbitrary async blocks and simultaneous writes |

Emit signatures from the same immutable catalog as direct tools. The following signatures describe guest operations interpreted by Kaji.

| Call | Result and lowering |
|---|---|
| `find(glob).await?` or `find(glob, n).await?` | Ordered handles from one complete Find. Reject a partial page or more than the declared number of matches |
| `grep(query).await?` | One unique scoped hit from a complete Grep. A miss, ambiguity or incomplete search yields a typed error. Use an explicit file scope when narrowing is needed |
| `lookup(query).await?` | A Grep projection returning `Option<Hit>` with the same uniqueness rule. Only a complete miss produces `None` |
| `grep_in(file, query).await?`, `lookup_in(file, query).await?` | Consume one file handle yielded by Find. Apply the same Grep projection in that file alone, preserving the original grant, generation and completeness checks |
| `read(hit, lines).await?` | A Read bound to the saved hit and its source digest. A file handle instead starts at line one. Reject limits outside 1–64 |
| `read_next(page, lines).await?` | Consume a read page and continue from its issued byte offset. [ContinuationsV1](#continuationsv1) |
| `join2(a, b).await?` | Two immediate request expressions of one result type. Produce two ordered per-lane Results. Outer failure covers invalid admission or unusable continuation |
| `collector(n)?`, `out.push(item)?` | One local bounded collection, concrete item type fixed by all uses. Neither method performs I/O |

The [dependent example](complete-loop.md#a-question-that-exposes-the-difference) should work on its pinned test file. For repository-wide inspection first resolve an authorized scope. In the [collection exercise](examples/native-guest/collection-guest.rs) two literal pairs produce four searches. Production A must use real scoped evidence and the same dispatcher in both cases. A fixture's first-match lookup over a known unique file does not establish repository-wide uniqueness.

## One A6 acceptance case

The [owner tests](../../packages/kaji-runtime/src/driver/guest_tests.rs)
and [VM tests](../../packages/kaji-runtime/src/guest/vm/tests.rs) both use
this exact block as `MIXED`. On the two granted files,
`uninterrupted_guest_matches_direct_pages` compares the four operations,
pages and citation ranges with direct execution. `guest_restart_matrix`
exercises recovery with either read settling first.

```rust
{
    let branch = kaji.grep("fn replay(").await?;
    let test = kaji.grep("fn runs_example(").await?;
    let mut pages = kaji.collector(2)?;
    for lane in kaji.join2(kaji.read(branch, 3), kaji.read(test, 3)).await? {
        match lane {
            Ok(page) => pages.push(page)?,
            Err(error) => return Err(error),
        }
    }
    Ok(pages)
}
```

The static bound is four child operations, two simultaneous reads, two pushes and at most 16 KiB of page text under the [A4 limits](read-path.md#proposed-limits-for-the-acceptance-fixture). Account for provenance, handles, encoding and the collector itself separately. The loop processes **results**. It does not start two fresh reads per iteration. A denial before join admission cannot dispatch either lane. If a lane fails after launch, preserve the other receipt and charges. A protocol-valid error result can settle the outer call without creating a new paid attempt automatically.

## Implementation order and ownership

All production paths below are relative to `packages/kaji-runtime/src/`. Each new guest path stays behind `guest`. Add `syn` and span-enabled `proc-macro2` when step 1 first consumes them.

1. **Parse and check** in `guest/check.rs`. Apply source byte, token and nesting caps before recursive traversal. Initially test 8 KiB source, 1,024 tokens and depth 32. Map spans to original UTF-8 offsets. Resolve names only in the active catalog. Check every branch, including constant-false branches. Require explicit error propagation and unified result shapes. Return stable diagnostic code, range, expected type and a bounded hint. [Repair](guest-diagnostics.md) creates a fresh source identity. A rejected program starts zero operations.
2. **Lower and verify** in `guest/ir.rs`. Use recursive typed lowering with explicit successor arguments. At joins intersect definitely available owners and union possibly live ones. Consume moved values once, end synchronous loans before await and verify loop back edges to a fixed point. Reject unknown cost bounds and overflow. Sequential costs add, exclusive branches take a per-resource maximum, loops multiply by the input bound, and a join adds both lanes. Recheck allocated bytecode, constants and jump targets on load.
3. **Suspend** in `guest/vm.rs`. Execute deterministic fuel slices. Charge instructions, owned bytes, output, outstanding reads and call slots independently. Persist only owned values, program counter, live-register map, iterator offsets, dynamic ordinal, lane mask and remaining credits. The verified image binds immutable source, profile, catalog and compiler versions. No host future crosses a journal boundary.
4. **Integrate** in `driver/owner.rs`, `actions/mod.rs` and `journal/sqlite.rs`. Allocate IDs from the outer call and dynamic ordinals. Commit a waiting frame, both child intents and credit reservations in one compare-and-append. Store each accepted lane receipt under a unique child ID. Advance the frame and settle the outer result only when permitted by the committed lane state. Return one result under the provider's original wire ID.
5. **Prove recovery** in `guest/resume_tests.rs`. Force the right lane to finish first. Crash after each intent, each receipt and outer settlement. Reopen under a fresh epoch, verify the image and recheck grants. A completed right lane stays charged and only an eligible missing left lane may run. The output order stays left then right. Disallow reinterpreting an old frame using a changed compiler or new catalog.

| Fault injection | Expected observation |
|---|---|
| Use a moved hit twice, skip error handling, call an unknown method or exceed a statically known limit | Diagnostic with a source span and zero dispatched children |
| Put the same definition in two files | Repository grep returns ambiguity. Iterate Find results and call `lookup_in` on each file. Require two distinct path-bound hits. A handle from an earlier workspace generation fails |
| Return early after both children were admitted | Preserve actual charges and join or reconcile outstanding children |
| Stop with one missing receipt | Hold the frame and credit balance. Resume only after an explicit command and revalidation |
| Corrupt the image, change scope or lose the pinned source | Pause with a specific reason. No automatic recompilation of an active invocation |
| Duplicate a valid lane receipt or change its payload | Reuse the settled outcome once or report a conflict. Never inject the lane twice |

**Rollback.** Withdraw the guest declaration for new sessions, preserve existing frame versions and make suspended sessions inspectable. Direct mode is an explicit new selection. It cannot silently replace an in-flight guest.

### Frame compatibility

New invocations use [frame version 2](../../packages/kaji-runtime/src/guest/vm.rs).
The VM clears dead registers on entry to the selected instruction, before
saving a yield and at completion. The cleanup map is derived from the
verified image and shared by live snapshots. It never enters the saved
frame. Program IDs, instruction offsets, fuel and receipt charges stay
unchanged. Dropping a value cannot refund a reservation.

The [VM regressions](../../packages/kaji-runtime/src/guest/vm/tests.rs) pin
the version 1 frame digest after one paired read settles. Replay keeps the
old register rules for that invocation. A version 2 frame with a dead value
reinserted fails the exact replay check.

## Evidence and expansion

Run the existing [unified tests](examples/native-guest/tests/bytecode/unified.rs) separately from the [two-operation checker](examples/native-guest/src/lib.rs).

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/native-guest/Cargo.toml \
  --target-dir target/native-guest --test bytecode unified
```

The [recursive fixture](examples/native-guest/tests/bytecode/unified/frontend.rs) handles a limited set of SDK shapes including paired lookups. Its `read` takes a single numeric argument. The two-operation checker accepts the dependent grep/read case. Neither fixture compiles the mixed program above. The production guest compiler handles both examples and that composition. The 43 passing filtered fixture tests at the planning baseline demonstrate separate properties of lowering, accounting, recovery and scheduling.

Expand through separately versioned capabilities. First add richer patterns and collection transforms with deterministic memory bounds. Next admit named data types and nonrecursive functions with bounded monomorphization. Require the [type-system tests](guest-types.md) for ownership and generic inference before closures or local borrows. Keep loans out of durable frames. Larger concurrency requires measured scheduler fairness and recovery parity. [Migration](guest-migration.md) additionally requires fenced remote authority, compatible images and artifact verification. None of these expansions is required for A.

## BoundedFindV1

An explicit limit selects `BoundedFindV1`, or `ImportQueryV3` and
`InspectorV3` on the corresponding authorized routes. These readers also
support page metadata. The image stores the literal with the glob register.
The compiler uses the limit for loop costs and the VM checks it against
the complete receipt. One-argument calls keep their original encoding.
Drain invocations using the new readers before rolling back.

## ListingV1

[Directory listing](../releases/program.md#list-granted-names) projects a
complete `find` receipt to a sorted list of at most 32 names. The bound
matches the maximum grants and one dispatcher page. Immediate directories
are deduplicated. A subdirectory search uses a fixed literal prefix plus
`/**`. It cannot request a new filesystem traversal or turn a returned name
into a handle. [CLI tests](../../apps/cli/tests/program.rs) cover sibling prefixes,
multiple descendants, ungranted names, an empty result and the full grant
limit. [VM recovery](../../packages/kaji-runtime/src/guest/vm/tests.rs)
replays the receipt and rejects partial or off-prefix pages.

Only a program using `ls` requires this reader. [Image validation](../../packages/kaji-runtime/src/guest/ir.rs)
checks the literal and profile before restoring a frame. Keep a compatible
binary until those sessions finish.

## FoldsV1

A [bounded fold](../releases/program.md#choose-one-match-with-a-fold) consumes
an iterator and a seed. Each step moves the previous value and one item into
an inline synchronous callback. The callback returns the next value. The
[checker](../../packages/kaji-runtime/src/guest/check/control.rs) requires a
concrete accumulator type whose bounds hold after every step. Integer and
string seeds lose literal-specific argument guarantees. A computed count
cannot become a bounded read count by starting with a small literal.
Callbacks cannot capture an outer owner by move, start another fold, await
tools, return early or hide an unhandled result. Handle all lanes first.

The VM takes the accumulator only if the cursor yields an item. On
exhaustion the accumulator remains available as the result, including
when the list was empty. The [VM test](../../packages/kaji-runtime/src/guest/vm/tests.rs)
restores a string accumulator across several yields and checks exact fuel
for 32 steps, a skipped list and a reversed, mapped prefix. The
[image checks](../../packages/kaji-runtime/src/guest/ir.rs) reject aliased
destinations and profile downgrades. A fold needs a FoldsV1 reader.
Earlier blocks keep their original profiles.

## ContinuationsV1

A [continued read](../releases/program.md#continue-a-partial-read)
uses the same offset handle and dispatcher as direct mode. A path, line
number or string cannot stand in for the previous page. The compiler
charges the normal read bounds. The VM consumes both operands before
checking for an offset. An absent offset fails the group before creating
intents, including a valid sibling in a join.

[CLI tests](../../apps/cli/tests/program.rs) compare both modes at an 8 KiB boundary
inside a multibyte character. The first page ends before the character.
The second begins at the exact end byte on the same line. A
[recovery test](../../packages/kaji-runtime/src/guest/execute.rs) restores
the pending offset from a saved ledger and rejects a changed source before
another read. [Image checks](../../packages/kaji-runtime/src/guest/ir.rs)
require at least compiler and image 12 for `read_next`, including alongside a fold.
Earlier programs retain their profile and checksum domain.

## IndexedV1

[Position selection](../releases/program.md#read-one-match-by-position)
uses compiler and image 13. The [checker](../../packages/kaji-runtime/src/guest/check/control.rs)
lowers `.into_iter().nth(i)` after any bounded adapters and charges for
consuming the resulting collection. It rejects an element type that could
hide an unhandled result. A zero index is valid even though a read count
must be positive. `.get(i).copied()` reads a boolean or number from a local
collection without moving it. A number copied
from a mutable collector cannot establish a positive read bound.

If a loop consumes a collector on one path, a later push on another path
must preserve all bounds used at the point of consumption. The checker
reports `T012` on the widening value. The [owner regression](../../packages/kaji-runtime/src/driver/guest_tests.rs)
tries to append 65 after the exit path has already used the inferred count
of 1. Admission fails with no searches or reads. The same rule applies to
nested values and ordinary iteration.

The [CLI test](../../apps/cli/tests/program.rs) compares a selected match with a
direct read under the same grants. The [VM tests](../../packages/kaji-runtime/src/guest/vm/tests.rs)
restore the selected request before settlement, check the exact handle
and retain one charge for search and one for read. The
[image tests](../../packages/kaji-runtime/src/guest/ir.rs) reject a downgrade
even when the program also continues a read.

## BorrowedV1

[Immediate matching](../releases/program.md#inspect-a-match-before-reading-it)
uses compiler and image 14. The [checker](../../packages/kaji-runtime/src/guest/check/control.rs)
holds a shared loan from the start of index evaluation to the end of
`match` or `if let`. Both paths must be synchronous. The binding can
forward a shared input to a helper. A bare `get`, storing the reference,
moving the owner, or pushing to the borrowed collector fails admission.
Borrowing a number from a mutable collector cannot prove a positive read
bound. Borrowing records, nested collections and unsettled results remains
unsupported.

The [VM](../../packages/kaji-runtime/src/guest/vm/values.rs) keeps only
the scalar, the starting line of a hit or the byte length of a string.
The lookup takes one instruction regardless of position. A miss yields
`None`. No second handle or reference enters a saved frame.

The [image checks](../../packages/kaji-runtime/src/guest/ir.rs) pin an
IndexedV1 image ID and reject mismatched profiles and aliased registers.
The [driver test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
rejects an await on the missing path before dispatching the initial search.
The [recovery test](../../packages/kaji-runtime/src/guest/vm/tests.rs)
restores a search, reads the second line number and consumes the first
hit for one read. The [CLI test](../../apps/cli/tests/program.rs) checks the
one-call miss and the two-call success.

## OrderedV1

[Integer comparisons](../releases/program.md#filter-hits-by-line-number)
use compiler and image 15. The [checker](../../packages/kaji-runtime/src/guest/check.rs)
accepts four ordering operators on integers and lengths. A zero operand
in a comparison cannot supply a read count. Existing programs without
ordering keep their previous profiles.

The [image tests](../../packages/kaji-runtime/src/guest/ir.rs) reject
mismatched profiles and invalid operand registers. The
[VM test](../../packages/kaji-runtime/src/guest/vm/tests.rs) restores a
search and compares the borrowed and owned line numbers. The
[CLI tests](../../apps/cli/tests/program.rs) check the call bound, which hits
incur reads and which expressions fail before a grant opens.

## ImportQueryV1

Compiler and image 16 apply only to a [saved query program](../releases/import.md#request-a-search-term-during-execution).
The [runtime](../../packages/kaji-runtime/src/program/import.rs) accepts
one operator-bound callback. The normal model and saved-program compilers
reject the operation. Older programs keep their image versions.

The [image checks](../../packages/kaji-runtime/src/guest/ir.rs) require
one import instruction outside loops. The compiler counts the call
toward the 32-child limit and reserves 128 bytes for its result.
The [VM](../../packages/kaji-runtime/src/guest/vm.rs) checks the returned
search term before execution continues. File receipts stay separate.
Only an in-memory continuation can use the imported value. Restoring
this image's frame from disk fails before replay.

[`import_field`](../releases/import.md#use-a-declared-string-field) uses
the same import instruction. The host receives the literal field name
from `QueryProgram::compile_lookup` and supplies the checked string.
The source in the image binds the selected field. The text-only
`QueryProgram::compile` rejects a field request.

## InspectorV1

Compiler and image 17 apply only when a session grants the
[Inspector tool](../releases/inspect.md#grant-one-report-to-a-rust-session)
and the program uses it. The checker requires one literal trace handle
and checks it against the installed generation. Calls can share a program
with file reads. Each Inspector call runs alone. Its opaque result cannot
supply a file handle.

The [VM](../../packages/kaji-runtime/src/guest/vm.rs) records a separate
receipt for each call. Recovery validates the result against its pending
intent before the program continues. File receipts retain their original
encoding. Saved programs and imports have no Inspector grant.

## PageInfoV1

A guest can [check for the end of a file](../releases/program.md#stop-at-the-end-of-the-file)
before consuming a read page. On a bound `Page`, `complete` is a boolean,
`line` is the first one-based line and `start..end` describes the half-open
UTF-8 byte range in the source. A projection reads one scalar from the
receipt. It charges VM fuel and exposes no continuation handle. The
[checker](../../packages/kaji-runtime/src/guest/check/tests.rs) rejects a
projection after a move and rejects byte offsets as read counts.

These fields require compiler and image 18. Programs combining them with
an imported query use `ImportQueryV2` and still [refuse disk replay](../../packages/kaji-runtime/src/guest/vm/tests.rs).
Programs combining them with a granted report use `InspectorV2` and still
[check the grant before dispatch](../../packages/kaji-runtime/src/guest/execute.rs).
Programs without projections retain their previous image versions.

The [CLI comparison](../../apps/cli/tests/program.rs) checks a final
newline, a second line and a UTF-8 split against direct reads. The
[VM test](../../packages/kaji-runtime/src/guest/vm/tests.rs) restores the
receipt before selecting a branch. This covers explicitly authored blocks.
The model prompt and live qualification remain unchanged.
