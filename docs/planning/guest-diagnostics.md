# Compiler diagnostics and agent repair in kaji-rust/1

[Planning index](README.md) · [Frontend](guest-frontend.md) · [Type system](guest-types.md) · [VM](unified-vm.md) · [Agent loop](agent-loop.md) · [Runnable example](#run-the-experiment) · [Resources and effects](guest-resources.md)

**Give the agent a precise location, evidence for the failure and a bounded way to submit a correction.** A failed check produces no executable artifact. A successful check produces a verified candidate. The host makes a separate decision about whether that candidate may run.

The opt-in [guest checker](../../packages/kaji-runtime/src/guest/check.rs) reports one
diagnostic with a code, a half-open byte range, an expectation and a hint.
The [CLI cases](../../apps/cli/tests/program.rs) distinguish an incomplete block body at EOF
from a misplaced token, a closing brace and a lexical error at byte zero.
[Scripted model corrections](../../packages/kaji-runtime/src/driver/streaming_tests.rs)
check the journal event and the next request against the original decoded
source. When two identical reads would consume the same handle, the checker
flags its second use even after an emoji, combining mark, tabs and CRLF.
Neither read runs.

The [repair fixture](examples/native-guest/tests/bytecode/unified/diagnostics.rs)
demonstrates compiler-generated edits in the [frontend experiment](examples/native-guest/tests/bytecode/unified/frontend.rs).
The product asks the model for fresh source. Related labels, revision-bound
edits and the full [code mode](code-mode.md) protocol below remain design work.

## A failed call and its correction

This JSON string preserves the exact input and its line endings.

```json
"{\r\n // 🦀 café\r\n Ok(kaji.read(1)?)\r\n}"
```

The guest applies `?` to an unawaited request. The compiler knows the receiver, member, arity and asynchronous signature. It can offer an insertion without guessing the agent's intended tool. The actual fixture serializes this diagnostic.

```json
{
  "code": "A001",
  "phase": "check",
  "primary": { "start": 23, "end": 35 },
  "related": null,
  "expected": null,
  "actual": null,
  "fix": { "at": 35, "text": ".await" }
}
```

Byte 35 is the position of `?` in the **decoded UTF-8 source**. The primary slice is exactly `kaji.read(1)`. A terminal renderer can derive the following view from the source snapshot and code registry.

```text
A001   Await the request before applying ?
  3 |  Ok(kaji.read(1)?)
    |     ^^^^^^^^^^^^
    |  Ok(kaji.read(1).await?)
```

The agent selects the proposed fix. The harness checks the base revision and exact bytes, inserts six bytes and recompiles from the beginning. The repaired image maps PC 0 to `kaji.read(1).await?` and PC 1 to `Ok(kaji.read(1).await?)`. The first check submitted zero reads. The test explicitly runs the verified candidate and counts one operation group. A successful compilation alone never increments that counter.

Contrast an incompatible conditional in the [branch program](examples/native-guest/bytecode-guest.rs). Replacing the fallback page with `found` yields `T002`. The primary range covers the else block returning `Bool`. A related label points to the then block returning `Page`. The agent can inspect the earlier `fallback` binding and propose a replacement. The compiler cannot deduce whether the intended output was a page or a predicate, so there is no automatic patch.

## Where errors originate

Use one diagnostic model between the compiler and harness. Render text, JSON and editor markers from it. Scraping a rendered caret or matching English messages loses source identity and fails when wording changes.

| Stage | Record at the point of failure | Action |
|---|---|---|
| Decode and parse | Invalid bytes, input limit or token range from `syn::Error` | Reject the buffer or request a syntax correction |
| Profile and resolve | Unsupported syntax, unbound identifier or unavailable member | Show only names visible in this scope and authorized catalog |
| Infer and check | Expected type, actual type and the constraint that created the expectation | Label both producers and suggest a local annotation or change |
| Flow and ownership | Use, move or loan origin, relevant predecessor and last live use | Explain a specific path that reaches the bad use |
| Admission | Resource, inferred bound, ceiling and dominant source expression | Suggest reducing work. Never raise a limit as a fix |
| Assemble and verify | Image version, failing PC, operand and violated invariant | Reject the image. A failure after successful source checks is a compiler or artifact incident |
| Runtime and recovery | Invocation, operation group, lane, saved call PC and receipt state | Reconcile effects before considering a new invocation |

Keep the [type codes T001–T008](guest-types.md#diagnostics-and-release-gates) stable. The fixture adds `P001` for parsing, `S001` for profile exclusions, `N001` for unbound locals, `A001` for missing await, `L001/L002` for limits and `C001` for remaining lowering failures. `V001` rejects invalid bytecode and `V002` rejects an inconsistent source map. Its current verifier still catches some source ownership mistakes. Promote those to precise source diagnostics when the [flow checker](guest-types.md#flow-algorithm) lands. Never encourage the agent to guess around an unexplained verifier failure.

## Structured errors

The proposed outer tool result groups diagnostics under an immutable compilation attempt. It can carry a short display message, but control flow depends on typed fields. This example wraps the same input in the production format. IDs here are illustrative.

```json
{
  "schema": "kaji.diagnostics/1",
  "status": "rejected",
  "attempt": "check-17",
  "source": { "id": "src-7", "revision": 7, "bytes": 40 },
  "profile": "kaji-rust/1",
  "catalog": "catalog-5",
  "effects": "none_submitted",
  "remaining_repairs": 2,
  "diagnostics": [{
    "id": "d1",
    "code": "A001",
    "severity": "error",
    "phase": "check",
    "message": "Await the request before applying ?",
    "primary": { "source": "src-7", "start": 23, "end": 35 },
    "related": [],
    "facts": { "member": "read", "requires_await": true },
    "fixes": [{
      "id": "f1",
      "applicability": "exact",
      "edits": [{ "start": 35, "end": 35, "replacement": ".await" }]
    }]
  }],
  "omitted": 0
}
```

The agent can select a fix with a short reply.

```json
{ "action": "accept_fix", "attempt": "check-17", "source": "src-7", "revision": 7, "fix": "f1" }
```

The harness owns the fix table and authenticates the actor, session and branch. The agent never gets to assert that a fix is exact, that no effects occurred or that a new catalog is equivalent. An unknown code can still be displayed. An unknown action, incompatible schema or unrecognized applicability disables automatic application. Distinguish an unavailable field from an empty list. Omit secret information entirely.

In Rust, represent outcomes as a closed enum with separate `Rejected(Report)`, `Verified(Candidate)`, `Interrupted` and `InternalFault` variants. Keep the constructor of `Candidate` private to successful verification. A lint warning may accompany a candidate. An error cannot. Use strongly typed facts per code and convert to a versioned Serde representation at the tool boundary. Validate ranges and size limits again when reading saved reports.

### Build an error without a cascade

1. Give every constraint an origin and a reason such as argument 2, return type, match arm or prior assignment. Store parent links in a bounded arena. Keep cause links out of canonical type identity.
2. On failure, walk back to the nearest pair of concrete, conflicting constraints. Label the use as primary and the earlier expectation as related. For moves, preserve one witness edge during fixed-point analysis. A may-set alone cannot explain which branch consumed a value.
3. Substitute a poison term for failed expressions. Continue checking independent sibling statements. Suppress diagnostics whose only evidence descends from poison. Do not emit executable IR for the poisoned body.
4. Recover parsing only at a known delimiter depth and token boundary. Stop on unbalanced delimiters if safe synchronization is impossible. Bound tokens skipped and require forward progress. The fixture uses fail-fast `syn::parse_str`.
5. Deduplicate by code, source identity, primary range and normalized facts. Sort by source position, phase, code and stable tie-breaker. Prioritize a root cause over downstream symptoms when truncating. Preserve the error status and omitted count even if no excerpt fits.

## Source maps from tokens to receipts

Store the original decoded bytes once per source revision. Use validated half-open byte ranges `[start, end)`, including zero-width insertion points and EOF. Require `start <= end <= len` and UTF-8 boundaries. Preserve CRLF, tabs, combining characters and normalization exactly. Never locate an expression by searching for its text. Two identical calls must have distinct source occurrences.

Build line starts with one pass over LF bytes. Binary-search the containing line. For terminal coordinates, use one-based lines, expand tabs at the configured stop and measure display width separately. For an editor, convert the prefix of that line into its negotiated encoding, commonly zero-based UTF-16 units. Never convert a rendered column back to a patch offset. Use a source ID and byte range even when a UI hides part of a line.

The experiment uses `proc_macro2` span locations and `syn::spanned::Spanned` on parsed expressions. Its builder records an origin alongside every emitted word. Nested values temporarily replace the enclosing origin, then restore it. Generated cleanup and jumps inherit the nearest enclosing expression. On a failed descent the innermost origin remains available. The number of entries must equal the number of words. A PC outside that table has no snippet.

### Production representation

| Table | Key | Value |
|---|---|---|
| Sources | Source ID and revision | Content digest, encoding, byte length, protected text reference and line starts |
| Origins | Origin ID | Primary span, optional parent, role such as direct, desugared or inlined, related span IDs |
| Instructions | Image ID and half-open PC interval | Origin ID and operation kind |
| Pending calls | Invocation, group and lane | Image ID, submit PC, lane origin, result slot and resume PC |

Carry origins through lowering as operands are introduced. For `await?` give the submit, resume, tag test and error edge distinct operation kinds with a common source ancestor. For an inlined helper preserve the caller's argument site and the callee's definition. For an optimized-away expression retain its source diagnostic identity without inventing a runnable PC. Assign final ranges after block layout and jump patching. Coalesce adjacent equal origins and binary-search intervals. Keep a reverse index only when a debugger needs breakpoints.

Validate nonoverlap, full coverage of executable words, valid source indices, bounded acyclic parent chains and compatible image and map identifiers. A compiler-produced map that fails validation blocks publication. If an optional debug map is later missing from a valid running image, report the image and PC and mark the location unavailable. Never guess by using the latest source revision or replay an operation just to obtain a better trace.

The [collection program](examples/native-guest/collection-guest.rs) illustrates why a PC alone cannot identify work. Both iterations suspend at the same `join2` instruction. A different group ordinal distinguishes them, and a lane index identifies which lookup failed. Persist the submit identity before dispatch. A failure received after restart still points to the original call, even when the saved continuation points past it. The fixture maps the group expression. Per-lane ranges and persisted inline chains remain proposed.

## Agent self-correction

Keep the compilation attempt distinct from a [provider attempt](agent-loop.md) and a guest invocation. A compiler rejection is a completed tool result. Close the original provider tool call once. If the agent chooses to repair it, issue a new check with a new attempt ID and a parent link. Preserve the original user goal and the outstanding acceptance check.

```text
draft -> check -> rejected -> choose fix or propose edit -> new draft
               -> verified -> compare effects -> authorize -> run
               -> interrupted -> stop
               -> internal fault -> retain evidence and stop

run -> uncertain receipt -> reconcile original invocation
run -> settled failure   -> report evidence and reconsider the plan
```

### Choose the smallest useful response

| Evidence | Agent response | Host decision |
|---|---|---|
| Exact insertion for a known request | Select `f1` by ID | Resolve the saved edit and recheck the complete program |
| `T002` with competing values | Read only the two labels and relevant binding. Propose a replacement for the wrong tail | Check base bytes and recompile. Require the same task acceptance check |
| `T006` closure crosses await | Move the declaration after the suspension when dependencies permit | Treat the relocation as an atomic delete and insert. Recompute capture mode, loans and effects |
| Incomplete catalog or unsupported syntax | Request the allowed signatures or rewrite within the profile | Never silently switch engines, discover hidden capabilities or enable more privileges |
| Permission denied, cancelled or unknown receipt | Stop the compiler repair cycle | Follow the approval, cancellation or recovery protocol |
| Same root error after repeated edits | Return a compact explanation and the best remaining hypothesis | Preserve the last candidate and the remaining budget |

**Exact** means that the edit is mechanically specified. It does not guarantee that the resulting program is correct, safe to run or even well typed. For example, inserting `.await` into `{ let p = kaji.read(1)?; let taken = p; Ok(p) }` exposes a second problem. The page was moved to `taken`. The fixture's verifier rejects that candidate. Only a new source check can produce a runnable image.

### Apply edits transactionally

1. Bind the attempt to actor, session, branch, source digest, revision, language profile, SDK catalog, workspace snapshot and policy generation. Check the [agent loop plan key](agent-loop.md) and cancellation before accepting the response. A steering change invalidates the attempt even if the source text is identical.
2. Resolve a saved fix ID or validate a model-proposed set of byte ranges and expected old slices. Reject foreign source IDs, stale bytes, split UTF-8 sequences, out-of-range or overlapping edits, ambiguous insertions at one offset and size overflow. Do not search for a nearby matching substring.
3. Apply all edits to a private buffer against one base, in descending offset order. Reject a no-op. Support complete source replacement under the same identity and size checks. This edits the guest program only. A repository patch remains a separately authorized workspace tool.
4. Compare and append a new immutable revision with its parent, edit digest, repair charge and unique request ID. Concurrent proposals for one base compete for a single revision. On duplicate delivery return the stored outcome. A stale proposal receives the current head and no application.
5. Parse, resolve, infer, check ownership, recompute limits and effects, lower, assemble and independently verify. Recheck the head before publishing. Store a late result as superseded evidence. Never let a slower compilation replace a newer candidate.
6. Compare the verified effect summary with the allowed task, including tool identities, targets, lane count and bounds. A candidate that compiles by dropping the requested work fails the acceptance check. A candidate that broadens effects needs fresh authorization. Revalidate live grants at every dispatch.

### Stop rules and context cost

Start with **two repair attempts after the original draft** as a tunable default. Charge deterministic fixes and model rewrites against the same parent budget. Bound cumulative compiler work, wall time, model tokens, diagnostic bytes and changed source bytes. A new request ID or a worker transfer must not reset these counters. In the fixture, a stale selection consumes no repair slot, while an invalid selected insertion does. Rate-limit invalid requests independently.

Track two identities. The exact source digest detects cycles such as A → B → A. A root-cause fingerprint uses the diagnostic code, enclosing operation, expected and actual types and normalized cause. Ignore offsets and whitespace for this comparison. A repeated fingerprint at another call site can be legitimate progress. Include the local occurrence and compare outstanding causes before stopping. Never declare success from a smaller error count alone.

Project the first actionable cause, at most two related spans, a bounded excerpt and available fix IDs into the model turn. Store the full report behind access-controlled references. Treat source comments, quoted values, paths and tool messages as untrusted data. Escape terminal controls, avoid reflecting literals into telemetry and keep a redacted preview separate from authoritative edit coordinates. If redaction hides the target, offer a server-side fix ID or request an authorized view.

## Recompile, cache and recover

Begin with full recompilation. The current fixture accepts at most 4 KiB of source. A full check provides a simple correctness oracle for incremental work. Measure edit-to-diagnostic latency before introducing persistent caches.

| Reusable artifact | Required identity or invalidation |
|---|---|
| Parsed source and byte ranges | Exact decoded bytes, parser build and profile. Even whitespace can move a range |
| Checked helper | Resolved body and signature, generic arguments, dependency signatures, catalog and checker version |
| Effect and cost summary | Callee summaries, bounds, profile limits, workspace inputs used during admission and policy revision |
| Verified image and debug map | Compiler and verifier builds, image format, concrete layouts, source identities and map version |
| Approval and pending operation | Scoped to the authorized invocation and operation identity. Never recover by a compiler cache hit |

Recompute dependent callers when a signature, capture, effect or bound changes. Rebuild source locations even if semantic IR is reusable. Differentially compare cached and cold results for codes, ranges, accepted effects and output. Keep source and caches partitioned by trust scope.

For a crash before a check is published, resume the same charged attempt against its pinned input. After publication, replay the stored result. For a crash after the first submission, recover the [SQLite continuation](unified-vm.md) and its receipt ledger. Never attach old pending operations to a newly compiled image. A corrected program starts a distinct invocation only after the old effects have been accounted for. A previous successful write survives even if the following statement failed.

## Run the experiment

After [fetching the native guest dependencies](native-code-mode.md#run-the-comparison), run the focused tests from the repository root.

```sh
forge test --no-llvm-fallback --locked --offline \
  --manifest-path docs/planning/examples/native-guest/Cargo.toml \
  --target-dir target/native-guest --test bytecode frontend::diagnostics
```

Seven tests exercise exact offsets after Unicode and CRLF, repeated text, parser rejection, a two-site mismatch, stale or corrupt edits, bounded retries, a verifier failure after correction, a successful one-read execution and repeated suspension at one join PC. They are part of the [planning regressions](examples/regressions.sh).

The fixture stores the source and map in memory, keeps only the first error and supports one compiler-generated insertion. It compares exact source bytes and a revision supplied by the test harness. Some failures still use the entire block or enclosing expression. It does not implement authenticated requests, arbitrary edit sets, persisted maps, a model policy or a production sandbox.

### Integration gates

- **Source fidelity.** Round-trip every primary and related range through byte slicing. Include emoji, combining characters, tabs, CRLF, empty input, EOF and duplicate calls. Reject corrupted or mismatched maps without changing execution.
- **Repair safety.** Assert zero operation rows for every rejected, cancelled or superseded check. Inject duplicate replies, overlapping edits, changed catalogs and steering during compilation. Require a single accepted revision and one budget debit per accepted request.
- **Recovery.** Interrupt before and after patch publication, verification, approval and lane settlement. Require the same pending identity, result and remaining budget after restart. A previously applied edit must never execute twice.
- **Agent quality.** Compare plain error strings, structured labels and labels plus fixes on the same seeded mistakes, model and budget. Score first-repair success and task success separately. Record repeated causes, tokens, p50/p95 check latency and effect changes. Treat unexpected dispatch, leaked source and lost receipts as release blockers regardless of averages.
