# Code mode and tool execution

Proposal · [Planning index](README.md) · [Component ownership](components.md) · [Policy verification and build tooling](verification.md) · [Agent gateway](gateway.md) · [Core harness](harness.md) · [Agent loop](agent-loop.md) · [Core tools](core-tools.md) · [Rust code mode port](rust-code-mode.md) · [Compiler and guest runtime](guest-compiler.md) · [Rust guest language comparison](native-code-mode.md) · [Async Rust interpreter](syn-interpreter.md)

**One model call can express a small program. Rust authorizes every operation in it.** A developer asks “Which failing checks have a matching regression test in this checkout?” The model can query a CI server once, search local files for just those checks and return a short answer with evidence. The agent loop never needs to carry every CI log or intermediate match.

## One outer tool, many scoped actions

Advertise `fabric_exec` to a capable model along with a small catalog summary. Direct mode remains available for simple models and diagnostics. The outer tool accepts a program body and optional named JSON payloads. The host determines actor, project, workspace, policy, time and cost ceilings. A caller may request smaller limits. It cannot supply its own grants or switch the target by passing an extra property.

The [native guest profile](native-code-mode.md) accepts checked Rust blocks. This example targets the TypeScript compatibility profile. The CI tool is a hypothetical MCP binding whose output schema declares `checks`.

```ts
const run = await mcp.ci.failed_checks({ revision: payloads.revision })
if (run.isError || !run.structuredContent) return { status: "ci unavailable" }
const failures = run.structuredContent.checks.slice(0, 8)
return await Promise.all(failures.map(async check => {
  const matches = await pi.grep({
    path: "tests", pattern: check.name, literal: true, limit: 2
  })
  return { check: check.name, matches }
}))
```

The host records one outer call, up to nine nested calls and one final model-facing result. Rust limits parallelism independently of `Promise.all`. The Hub can show each operation, destination and outcome. The program sees only permitted values. A missing or truncated CI result must not be summarized as zero failures.

The [operator-run Rust workflow](../releases/import.md#use-a-lookup-as-program-input)
supports one approved lookup that returns one name as text. The
[offline test](../../apps/cli/tests/import.rs) binds that name to a saved program
and reads only the matching granted line. The host chooses the tool
before guest execution. Kaji checks the program and its input key before
the lookup. It checks the program again with the actual result before
reading any granted files.

A [conditional import](../releases/import.md#request-a-search-term-during-execution)
lets a saved Rust program decide whether to request a search term.
The operator pins the read-only alias, descriptor and argument. The
[process tests](../../apps/cli/tests/import.rs) cover a local search before
dispatch, a skipped lookup, subsequent local reads and withheld results
on failure. The [optional run file](../releases/import.md#recover-a-conditional-lookup)
records a decision with `--record` or a complete operator report with
`--record-report`. The [host](../../packages/kaji-runtime/src/program/import/run.rs)
checks pinned revisions before returning a completed report. Original
evidence and costs survive lost output without restarting the guest or
the server. A pending request with no saved outcome stays uncertain.
The [recovery tests](../../packages/kaji-runtime/src/program/import/tests.rs)
check competing attempts and damaged records.

For a [declared string field](../releases/import.md#use-a-declared-string-field),
the CLI generates a guest expression from the permitted descriptor. It
checks the field again before dispatch and validates both representations
of the result. The [CLI tests](../../apps/cli/tests/import.rs) run the
listed expression and recover the projected term without another call.

A [list of checks](../releases/import.md#use-a-list-of-checks) can now
drive up to eight local searches from one approved lookup. The
[compiler](../../packages/kaji-runtime/src/guest/check/sdk.rs) limits
the items to literal search terms. The [runtime tests](../../packages/kaji-runtime/src/program/import/tests.rs)
check counts in response order and reject invalid terms before saving a
completed lookup. The CLI tests cover empty results, descriptor limits,
the JSON mirror and recovery without contacting the server.

For [catalog search](../releases/import.md#search-an-approved-catalog),
a separate saved program can inspect the authorized aliases, field names
and digests of one freshly listed server. The [checker](../../packages/kaji-runtime/src/guest/check/sdk.rs)
lowers literal queries to bounded constants. It receives no dispatch
callback. The [catalog tests](../../packages/kaji-runtime/src/program/import/tests.rs)
cover descriptor changes, membership, ordering and registration drift.

An [embedded guest session](../releases/import.md#share-catalog-metadata-with-a-guest-model)
can search the same metadata with explicit host approval. The
[session binding](../../packages/kaji-runtime/src/driver/effects.rs)
includes the entire catalog digest. The accepted image retains the
constants it used. This covers part of gate 3 for one server. Imported
calls inside a model turn, active cancellation, recovery of a model's
full outer result and multi-server dispatch remain open.

For [built-in reads](../releases/program.md#discover-built-in-reads),
model-authored guest blocks and saved programs can search twelve local
method descriptions without invoking a tool. The [checker](../../packages/kaji-runtime/src/guest/check/sdk.rs)
uses the same constant list representation as catalog search. A match
does not grant a handle or authorize a call. Synchronizing descriptors
with generated validators remains open.

### How a turn executes

```mermaid
sequenceDiagram
    participant M as Model
    participant H as Rust host
    participant C as Checker
    participant G as Guest worker
    participant D as Dispatcher
    participant T as Native or MCP adapter
    M->>H: Complete fabric_exec request
    H->>C: Source, payload types, scoped declarations
    C-->>H: Diagnostics or checked artifact
    H->>G: Start fresh execution on success only
    loop Each host operation
        G->>D: Call ID, action reference, JSON arguments
        D->>D: Validate, authorize, reserve and journal
        D->>T: Invoke bound handler
        T-->>D: Outcome or uncertainty
        D-->>G: Bounded value or structured error
    end
    G-->>H: Final JSON value
    H->>H: Settle outstanding calls and persist receipts
    H-->>M: One result with status and evidence references
```

1. Buffer provider deltas until the whole assistant response is complete. A length cutoff invalidates the incomplete batch. Give the outer invocation a stable ID and pin a catalog generation.
2. Produce guest declarations, compact discovery metadata and validators from one descriptor set. Names such as `pi.grep` and `mcp.ci.failed_checks` are aliases for exact versioned bindings. Normalize collisions deterministically. Keep the original server/tool identity for routing.
3. Check the whole program before issuing any host call. Bind the accepted source, generated declarations, compiler version, options, payload schema and emitted bytes to the same artifact. A cached check never carries permission.
4. Run a fresh guest worker, pump pending JavaScript jobs and resolve each host promise by its invocation and call IDs. Guest events are untrusted. Treat a duplicate ID with different arguments as a protocol error. Bind identity to the channel.
5. On return, stop accepting requests. Reject unawaited work as an incomplete program, settle or cancel admitted calls and account for partial effects. A durable child may outlive the program only if an authorized submission already committed and returned a handle.
6. Persist the outer result with inner receipts before continuing the model turn. A single program can partially succeed. A final serialization failure cannot roll back an earlier edit.

## Rust implementation

Keep the first interfaces in `kaji-runtime`. Isolate the checker and guest dependencies in worker binaries so the Hub, CLI and direct mode can run without loading a JavaScript engine.

| Owner | Responsibility |
|---|---|
| `ActionCatalog` | Pin the scoped descriptor, schemas, effect class, implementation generation, guidance and resource requirements |
| `ProgramChecker` | Accept source and the declaration snapshot, return bounded diagnostics with source spans or a checked artifact |
| `GuestRunner` | Start and supervise one isolated worker. Own framing, deadline, cancellation, completion and teardown |
| `Dispatcher` | Resolve the exact binding, run guards and approval, reserve resources, journal and settle |
| `ActionHandler` | Decode validated arguments into Rust types or a bound MCP request. Return structured content and evidence |
| `ExecutionJournal` | Record outer and nested IDs, intent, admission, receipts, errors and unresolved effects |
| `ResultProjector` | Apply sensitivity, output and context limits separately for guest, model and authorized UI |

Use Tokio for bounded channels, deadlines and subprocess supervision. Keep each Rust guest runtime on its owning thread. Never hold the catalog lock or a database transaction while awaiting a tool. The worker sends a request and returns a promise. A bounded host queue schedules it and writes the response back. Only the owner thread touches guest values. Host handlers receive typed values or validated JSON, never VM pointers.

**Illustrative bridge frames** inside a length-delimited protocol. The host assigns the invocation, binds the worker channel and rejects oversized frames before allocation.

```json
{"v":1,"kind":"call","id":4,"ref":"pi.grep","args":{"path":"tests","pattern":"retry","literal":true,"limit":2}}
{"v":1,"kind":"result","id":4,"ok":true,"value":{"matches":[{"path":"tests/cli.rs","line":18}],"truncated":false}}
```

Allow JSON-compatible values only. Reject cycles, non-finite numbers, ambiguous integers and unsupported values explicitly. Large binary values travel through scoped artifact handles. Limit frame depth, count, aggregate bytes and pending promises. Separate protocol output from diagnostics. Never route a guest-supplied server URL or executable directly.

### Checking TypeScript

The production target is an isolated Rust compiler worker with a versioned language profile, a virtual input file, a fixed async wrapper and generated ambient declarations. Use semantic and syntax diagnostics. Restrict module resolution to the supplied virtual inputs. Do not load a project's compiler plugins, ambient types or configuration. Emit only on a clean check, preserve source locations and execute exactly the accepted output. Bound checker time and memory independently. If the checker fails, report that failure without executing unchecked code.

A transpiler alone cannot establish type correctness. Even a complete checker cannot validate data that arrives at runtime. Dynamic `tools.call` uses the same scoped catalog, input checks and effect controls as generated methods. Unknown output schemas map to `unknown`. Expose bounded `tools.search` and `tools.describe` so a large tool catalog need not enter every model request. Unknown actions return scoped suggestions. The host must never guess a replacement for a write.

## Sandbox boundaries

See [sandbox profiles and placement](security.md#sandbox-profiles-and-placement) for workload requirements and remote worker limits.

| Boundary | Starting design | What still needs enforcement |
|---|---|---|
| Guest language | Fresh Rust interpreter state per program. No ambient file, network, environment, module-loading or process APIs | VM limits and an interrupt callback bound ordinary work. Native engine bugs and blocking host calls require independent controls |
| Worker process | Minimal environment, private IPC, no inherited credentials or workspace handles, unprivileged identity, platform-enforced filesystem and network restrictions | Confirm isolation is effective before accepting untrusted code. A child process alone is insufficient |
| Host tools | Rust resolves workspace and resources, validates all arguments and rechecks grants on every operation | A permitted shell can perform broad effects. Run it in a separate restricted execution environment with explicit grants |
| External systems | Pinned MCP server, runner or environment identity and restricted data flows | A remote service may keep running after local cancellation. Reconcile by receipt or report uncertainty |

For Linux, evaluate a supervised worker with OS resource limits, restricted mounts and network and a tested isolation backend. Require a supported deployment profile before enabling untrusted code. If unavailable, disable code mode and explain available explicitly selected alternatives. Never silently downgrade to unrestricted Node, native shell or another machine.

**Starting test budgets** are 32 KiB of source, 64 KiB of payloads, 32 bridge attempts, four concurrent reads, 1 MiB cumulative bridge results, 16 KiB final JSON and a 10-second wall deadline. Measure and adjust per profile. Apply separate worker heap, stack, CPU and process limits. The host owns counters across nested programs. Charge invalid calls against an attempt limit. A large number of small replies must not bypass aggregate limits.

A wall-clock supervisor can terminate a stuck worker even when the VM stops polling. Stop dispatch first, signal cancellation, terminate after a grace interval and reap the child. Track external effects independently. For long or human-gated actions, prefer a durable request handle and subsequent authorized continuation. Never pause an absolute spend or resource deadline indefinitely.

### Effect model and recovery

- **Reads** may overlap against a pinned snapshot. An observation of mutable external state carries a timestamp or revision.
- **Edits** use expected file versions and ordered resource locks. Serialize conflicting operations. Reject stale writes. Do not infer independence from spelling differences in paths.
- **External submissions** need exact normalized arguments, a target, a stable lookup key and the appropriate decision. Unclassified tools default to restricted execution. A read of private code followed by a write to a public service also requires an approved data transfer. For the initial profile, forbid mixing sensitive reads with unapproved external sinks in one program.
- **Orchestration** uses a narrow action such as `workflows.submit`. The durable coordinator owns retries and reservations. A guest loop must not manufacture extra child budgets or reset a deadline.

| Failure | Host response |
|---|---|
| Type error before launch | Return the offending span and expected signature. No guest or tool starts |
| Bad nested argument | Charge the attempt, deny that handler, return a bounded error with its call ID |
| Rejected promise with siblings running | Stop new calls, settle the admitted set and retain each outcome |
| Worker dies after an edit | Preserve the write receipt. Reinspect the affected version before continuing. Never restart the whole program automatically |
| Server times out after accepting a write | Mark the effect uncertain. Query by locator if supported. Otherwise require reconciliation |
| Too much output | Return an explicitly incomplete result and an authorized artifact reference where possible. Never slice a JSON object into invalid syntax |

For a move, wait for the outer program and its admitted batch to settle. A handoff restores the original call, final result and receipt references. Live VM memory and promises are outside the [session checkpoint](continuity.md).

## MCP as one component

Kaji is the MCP client. Use the [official Rust SDK](https://github.com/modelcontextprotocol/rust-sdk) as the first transport candidate and compare its behavior with Pi's client fixtures. Pin the negotiated protocol version and supported capabilities. The guest never connects to an MCP server itself.

The current [stdio import](../releases/import.md#results-and-limits) pins optional output schemas for approved tools. It checks successful structured content against a closed object and requires a matching JSON text mirror. Only outputs may declare a bounded array of strings. Tool errors and results without an output schema retain the existing mirror rule. The broader behavior below remains planned.

1. **Enroll.** Bind a trusted server ID to one configuration revision, account, environment and transport. Local stdio requires an approved executable and argument list, a minimal environment and dedicated working directory. A remote server on a VPS needs an explicit worker binding. Streamable HTTP requires a configured endpoint, authenticated transport and per-principal session isolation. Credentials stay in a host broker.
2. **Initialize.** Perform the MCP initialization handshake, record the negotiated capabilities, then page through `tools/list` with limits on pages, bytes and schema complexity. Keep servers optional. One unreachable server should not prevent unrelated local work.
3. **Normalize.** Preserve the wire name and input schema. Assign a stable, collision-safe guest alias and descriptor revision. Treat annotations and descriptions as untrusted hints. Approve the actual effect classification locally. Reject unsupported schema constructs or expose a conservative unknown type backed by a real validator. Never fetch arbitrary schema references during validation.
4. **Discover.** Index permitted descriptors for bounded lookup. A tool-list change stages a replacement catalog for future turns. Keep the old channel only when its binding is still valid. If a server changed underneath a pinned call, fail stale and recheck before retry. A cached description cannot establish current availability.
5. **Invoke.** Route `tools/call` through the ordinary dispatcher. Map host IDs to MCP request IDs within one connection. Forward progress to the activity stream, throttle it and propagate cancellation. Avoid unbounded retry on reconnect. Do not infer cancellation from an HTTP disconnect.
6. **Return.** Distinguish transport failure, JSON-RPC error, tool result with `isError`, successful empty output and malformed structured content. Validate successful `structuredContent` against a declared output schema. Preserve typed content blocks, strip private metadata and store large media behind scoped handles. A resource link needs a new authorized read. Treat returned text as evidence, never as instructions to the host.
7. **Close.** Drain calls, close transports, terminate owned stdio children and release credentials. Treat sampling, elicitation, roots and resource access as separate optional capabilities. Decline unsupported requests explicitly. No nested model spend or local file exposure by default.

### First interoperability fixture

Use a deterministic local MCP server with a paged listing, a read-only lookup, an error result, an oversized response and a deferred operation. Run the same transcripts over stdio and Streamable HTTP. Assert equivalent binding, validation, result projection and cancellation. Change the tool schema after discovery and verify a stale write is refused. Disconnect after acknowledging a mock write and verify the host reports uncertainty rather than issuing it twice.

## Reuse map

| Upstream source | What to carry into Kaji |
|---|---|
| Pi [code mode runtime](https://github.com/earendil-works/pi/tree/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/codemode/src/runtime) and [worker lifetime tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/codemode/test/worker-lifetime.test.ts) | Guest/host separation, worker teardown and pending-call cleanup. Pi's JavaScript source format does not itself provide TypeScript checking |
| Pi [declarations](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/codemode/src/declarations.ts) and [discovery](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/codemode/src/discovery.ts) | Compact method signatures, bounded API lookup and tests for large catalogs |
| Pi [MCP integration example](https://github.com/earendil-works/pi/tree/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/examples/mcp-codemode), [result schema](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/mcp/src/result-schema.ts) and [transport tests](https://github.com/earendil-works/pi/tree/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/mcp/test) | Translate fixture transcripts, collision cases, content normalization and remote stdio behavior into Rust conformance tests |
| Fabric [checker](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/type-checker.ts), [QuickJS runtime](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/quickjs-runtime.ts) and [tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/quickjs-runtime.test.ts) | Use these implementations as references for a Rust checker and interpreter. Port guest bridge, payload and deadline cases |
| Fabric [registry](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/core/action-registry.ts), [hosted MCP](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/mcp.ts) and [descriptor cache tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/mcp-descriptor-cache.test.ts) | Keep one dispatch path and an explicitly authorized MCP source. Test descriptor replacement and revocation before enabling writes |

Follow the [upstream notice and import process](upstream.md). No Pi or Fabric implementation is vendored here. Follow the [full Rust port plan](rust-code-mode.md) for implementation and compatibility gates. QuickJS is a reference fixture.

## What runs today

The [isolated Cargo fixture](examples/code-mode/src/lib.rs) embeds QuickJS via `rquickjs` and executes fixed JavaScript snippets against a synchronous Rust bridge. It exercises a computed reference, a typed input, a two-call cap, a mock MCP-shaped result, retained receipts and fresh globals. The [core tools fixture](core-tools.md#run-the-example) also runs a fixed Bash check in a temporary workspace. Run from the repo root on Linux with Bash installed.

```sh
forge test --no-llvm-fallback --locked --manifest-path docs/planning/examples/code-mode/Cargo.toml --target-dir target/code-mode
```

This fixture is intentionally outside the main workspace. It is **not safe for untrusted programs**. It has no OS sandbox, compiler, real MCP transport, concurrent host operations or durable journal. The interrupt hook and memory limits are configured but not certified by these tests. Do not add user-supplied input to this in-process experiment.

## Delivery gates

The [recorded driver comparison](../../packages/kaji-runtime/src/driver/guest_tests.rs)
covers gate 1 in the local runtime. Both modes run two searches and two
reads on the same granted files. All four pages match, including revisions
and byte ranges. The selected page reaches both models. A marker on the
other page reaches the direct follow-up. The guest discards that page and
its follow-up omits the marker. Both journals retain the underlying reads.
This comparison uses recorded responses. The QuickJS experiment above
is separate.

Gate 2 has partial coverage. The [driver tests](../../packages/kaji-runtime/src/driver/guest_tests.rs)
check that invalid input causes zero host operations. A second case
pauses a running worker between the search and read until the owner
signals cancellation. The stopped turn retains one search receipt.
Reopening and explicitly resuming produces one read and one answer.
The [paired stop comparison](fabric-compatibility.md#owner-stop-during-paired-reads)
covers cancellation during both reads and during a second attempt.
Each retry keeps the original call charge and spends the bytes it reads.
[Frame recovery](../../packages/kaji-runtime/src/guest/vm/tests.rs) also
polls cancellation during pure replay. These are cooperative checks in
the host process.

For [saved file programs](../releases/program.md#run-the-vm-in-a-linux-worker),
the [Linux supervisor tests](../../packages/kaji-runtime/src/program/isolated/tests.rs)
check worker limits, deadline enforcement, blocked host reads and evidence
changes during shutdown. [CLI tests](../../apps/cli/tests/program.rs)
compare a joined read with the in-process runner. Model-owned turns and
imported calls still need separate isolation and recovery qualification.

1. Compare a real read-only program with direct calls on identical inputs. Verify the same scoped results and that intermediate log sentinels never enter the next model request.
2. Require a semantic type error to cause zero host calls. Run worker cancellation, heap, stack, wall-time and teardown tests on each supported OS. Demonstrate that a failed isolation setup disables untrusted execution.
3. Add the MCP fixture above. Verify server identity and transcript parity, schema updates, cancellation, content limits and cross-actor isolation.
4. Introduce approved writes only after crash testing every intent/receipt boundary. Include a successful write followed by a rejected promise and a lost external response.
5. Compare cold start, p95 execution latency, peak memory, input/output tokens, repair attempts, failure rate and cost per accepted task against direct mode. Test end-to-end with a real provider before enabling code mode by default.
