# Observability, debugging and replay

[Planning index](README.md) · [Security](security.md) · [Orchestration](orchestration.md) · [Continuity](continuity.md) · [Rust replay example](examples/replay/src/main.rs) · [Testing and evals](evals.md)

**Did the agent run the command twice, or did the client display the same completion twice?** Kaji should let an operator answer that question from a phone after the disposable worker is gone. Start with durable evidence on the project supervisor. Add optional distributed tracing for performance and offline fixtures for reproducing bugs.

The local runtime supports [journal verification](../releases/inspect.md#verify-a-session-journal),
[structural traces](../releases/inspect.md#export-a-structural-trace) and
[usage summaries](../releases/inspect.md#check-session-usage). The distributed
incident below and the tracing backend remain proposals.

## Investigate a reconnect incident

Lead starts on a laptop. Builder produces P1 on a VPS. A clean box tests it while an independent reviewer inspects it. The phone approves applying P1. The laptop reconnects and prints two completions.

```text
Run R17   branch L4   graph v3                  cursor 9 · following
01  laptop   Lead turn
02  vps      └─ Builder / fabric_exec
03  vps         └─ patch P1 on B
04  box            ├─ tests passed P1
05  vps            └─ review accepted P1
06  laptop   join requires #04 and #05          ready
07  phone    approve apply P1                   decision committed
08  laptop   apply intent E9                    reserved
09  laptop   apply receipt E9                   applied
```

The cursor orders committed records. Tests and review could have overlapped. The client showing the second completion needs its own delivery diagnostics.

1. Select the duplicated row. Compare its session entry ID, source event ID and client cursor before and after reconnect. If both renders refer to #09, inspect whether the snapshot and resumed stream overlapped.
2. Follow #09 to effect E9, the dispatch record, worker receipt and exact patch. Count distinct intent IDs, delivery attempts and accepted effects separately. One committed receipt alone cannot establish how often an external system ran a command.
3. If the target confirms one application and the UI inserted #09 twice, reproduce the overlap against the client reducer. If two intent IDs exist, follow their causes back to retries, user commands or separate model calls. If the target cannot establish the outcome, keep it unknown and block automatic repetition.
4. Step back to #08. At that cursor the operator knows the write was reserved and has no result. Advance to #09 to see the receipt. Replaying either view must produce zero writes.

## Try the offline replay

From the repository root on stable Rust, run the [synthetic journal](examples/replay/run.jsonl) through the [reducer](examples/replay/src/main.rs). Cargo may fetch dependencies on the first build.

```sh
manifest=docs/planning/examples/replay/Cargo.toml
forge run --no-llvm-fallback --locked --manifest-path "$manifest" --target-dir target/replay -- 8
forge run --no-llvm-fallback --locked --manifest-path "$manifest" --target-dir target/replay -- 9
forge test --no-llvm-fallback --locked --manifest-path "$manifest" --target-dir target/replay
```

Try 6 for `waiting for approval`, 7 for `approved`, 8 for `outcome unknown at cursor` and 9 for `applied`. The tests inject duplicate and conflicting deliveries, a missing record, a wrong receipt, a wrong parent and evidence for different patches.

This example uses one embedded, ordered stream with synthetic IDs and successful checks. A row represents an already accepted fact. It has no device authentication, real model, tool dispatcher, persistence, file importer or telemetry backend. The general design below also handles failures, access filtering, concurrent attempts and long histories.

## Keep four records distinct

| Record | What it answers | Durability and access |
|---|---|---|
| Project journal | What did the authority accept, in what order, and which commands caused it? | Append state transitions and outbox notifications together. Required for recovery. Never sample |
| Security audit | Who authorized a resource, which policy applied and what did the target acknowledge? | Commit required decision and reservation facts with the transition. Give investigators a restricted projection |
| Diagnostic spans, logs and metrics | Where did the time and budget go? What stalled or retried? | Bounded, redacted and optionally exported. Loss degrades diagnostics. Never infer a failed job from a missing span |
| Evidence and replay artifacts | Which input, output, diff or fixture can reproduce a result? | Separately authorized, versioned, size-limited and expiring. Keep a summary and an explicit availability marker |

Use the [existing SQLite writer](design.md) as the authority. A recoverable projector builds indexes for runs, actors, attempts, decisions, effects and causal edges. Advance its checkpoint in the same transaction as the index changes. Expose its cursor and lag. The live inspector can wait for a requested cursor or report that the index is behind. Admission always checks authoritative state.

## Link an agent turn to a remote effect

Assign stable IDs at the layer that owns them. Use optional fields only when the event kind permits them. An abbreviated committed event might look like this.

```json
{
  "v": 1, "project": "K", "seq": 8, "event": "ev8",
  "kind": "effect.reserved", "causes": ["ev7"],
  "run": "R17", "graph_rev": 3, "task": "apply", "attempt": "A4",
  "session": "S1", "branch": "L4", "actor": "lead", "turn": "T6",
  "owner_epoch": 4, "lease_epoch": 2, "environment": "laptop",
  "action": "patch.apply", "binding_rev": 3, "effect": "E9",
  "decision": "D1", "input_ref": "P1", "base_ref": "B"
}
```

- **Conversation.** Track session, branch leaf, actor, turn and provider attempt separately. A fallback starts a new attempt. Link every accepted assistant message to its source attempt, context manifest and catalog generation.
- **Execution.** Preserve provider tool-call ID within its attempt. Allocate a host invocation ID for the outer `fabric_exec` and a distinct call ID for each nested tool. Map those to worker attempts, stable effect IDs and delivery IDs. An MCP request ID is scoped to its transport connection.
- **Workflow.** Record graph revision, step, task, attempt and lease. Include the input artifact revisions on every result. A join lists every required predecessor. For a message record send, durable inbox acceptance and later consumption as separate facts.
- **Placement.** Bind the environment ID to its enrollment or disposable instance revision. Record source and target ownership epochs around a move. Treat late results from a fenced worker as diagnostic observations until reconciled.
- **Transport.** Each worker reports its instance ID, local sequence and stable report ID. Persist locally until acknowledged where supported. The supervisor checks scope and epoch, deduplicates and commits before acknowledging. Reject conflicting payloads for an existing ID. A worker unable to spool must advertise reduced recovery guarantees.

Use a primary parent for nesting and additional causal links for fan-in, retries, handoff and asynchronous delivery. A long-lived actor can start a new trace per turn linked to its wake event. A run may span many traces. A trace ID conveys no access rights.

Store wall time for display and local monotonic durations for timing. Include clock uncertainty when available. Never subtract clocks on different machines to infer queue latency. Measure submit-to-receipt at the supervisor and execution duration at the worker. Label any unexplained remainder. Estimate the critical path from dependencies and non-overlapping intervals, mark incomplete coverage and avoid summing parallel work.

## Instrument the Rust runtime

Use typed journal events and a pure reducer shared by CLI, Hub and offline inspection. Keep operational telemetry replaceable through the [component model](components.md). A possible first stack is `tracing`, `tracing-subscriber` and an optional OpenTelemetry bridge with OTLP export. Local inspection must work with export disabled.

| Instrumentation point | Minimum useful observations |
|---|---|
| Context builder | Selected branch and source revisions, included and omitted counts by reason, token allocation, compaction and cache use. Keep the prompt outside telemetry |
| Provider adapter | Requested and served model, attempt, request setup, first visible token, normalized stop, retry reason, input/output/cache usage and pricing revision |
| Tool dispatcher | Resolution, validation, policy outcome, approval wait, reservation, queue, invocation, completion and evidence reference. Explain calls that never reached a worker |
| Code mode and MCP | Compilation stage, guest limits, outer and nested call identities, server binding revision, cancellation and partial effects after a program failure |
| Actor and workflow supervisor | Wake cause, mailbox lag, claim, dependency waits, blocked reason, retry lineage, join evidence and budget consumption |
| Environment adapter | Placement selection, provisioning, transfer size, sandbox readiness, heartbeat age, lease expiry, reconnect, output export and teardown receipt |
| Client | Snapshot cursor, requested resume cursor, received event ID, dedup decision, projection revision and render count. Keep draft text and keystrokes out |

Instrument async futures explicitly so concurrent tasks retain the right parent across awaits. Propagate validated W3C trace context on trusted worker transports. Strip unapproved baggage and start a linked local trace when crossing a trust boundary. Give unaffiliated external providers only approved correlation metadata. Never put credentials or task data in trace headers.

Use bounded channels for telemetry. Coalesce stream progress into counts and timing summaries. Count discarded telemetry and expose exporter health locally. A full diagnostic queue must never stall a model response. A failed mandatory journal or audit commit must stop new effects under the [approval protocol](security.md#approval-protocol). A trace exporter never owns the outbox.

### What to graph first

| Signal | Measure | Investigate |
|---|---|---|
| Responsiveness | Turn-to-first-visible-token p50/p95, provider setup and context build separately | Which stage regressed? Track no-token attempts separately |
| Work waiting | Queue age, approval wait, dependency wait, stale heartbeat count and oldest unacknowledged outbox item | Is the run waiting on a person, capacity, prerequisite or lost worker? |
| Reliability | Attempts per completed task, provider fallback count, unresolved effects, conflicting reports, failed cleanups | Reconcile unknown effects and abandoned resources before routine retries |
| Cost | Provider usage per attempt, billed runner time and storage, estimated versus settled spend | Include interrupted and failed attempts. Missing usage stays unknown |
| Diagnostic health | Export drops, index lag, artifact truncation and replay divergence | Can this view support the conclusion the operator is drawing? |

Use bounded labels such as operation family, deployment class, normalized outcome and provider family. Keep project names, IDs, paths, model-generated names and exception prose out of metric labels. Start with local counters and histograms. Measure baselines before setting latency alerts. Surface unknown writes and overdue teardown immediately in the operator inbox.

## Inspect from the terminal or phone

Proposed interfaces below share one authorized query service. They are future CLI commands.

```sh
kaji inspect run R17 --why-blocked
kaji inspect actor builder --turn T6
kaji inspect call C12 --children
kaji inspect effect E9 --receipts
kaji replay R17 --through 8
kaji replay R17 --diff 8..9
```

The [terminal](tui.md) should open a timeline from the selected workflow step. Filter by actor, attempt, environment or outcome. Freeze the cursor when scrolling back. Show a count of new entries, preserve the current selection and offer a return to live view. The [Hub](hub.md) starts with blockers, active costs and uncertain outcomes. A deep link opens the same event with current authorization.

- **Why blocked?** Traverse the selected outcome's unmet dependencies. For each one show the last accepted transition, current owner, deadline and next permitted action. Distinguish a queued job, missing evidence, expired lease, policy denial and an approval waiting for a human.
- **Why this answer?** Show the selected context sources, omitted references, model route, tool evidence and visible assistant response. Highlight context changes between attempts. Exclude private reasoning, hidden provider state and other actors' private branches.
- **What changed?** Compare two cursors by entity revision. Group transitions into new inputs, accepted decisions, attempted effects and confirmed results. Show whether the comparison spans a move, retry, compaction or plugin upgrade.
- **Where did time go?** Expand a waterfall into local durations and linked remote attempts. Label gaps and time spent waiting for a person. Jump from a slow segment to the associated evidence without loading raw logs into the next model turn.

A historical cursor opens read-only. A button to investigate or reconcile an effect first returns to current state and rechecks the operator's permissions. Debug pauses, if enabled, stop admission at the next safe boundary. They do not freeze external systems, extend leases or rewind completed work.

## Replay modes and safety

| Mode | Inputs | Allowed output |
|---|---|---|
| Historical projection | Recorded transitions through a cursor | Reconstructed state, timeline and differences. No model, tool, credential broker or network dependency |
| Driver regression | Sanitized scenario, recorded provider events, expected tool requests, receipts, fake time and scheduler order | Proposed commands compared to fixtures, with first divergence. No live fallback |
| New experiment | Explicit fork, reviewed snapshot and current grants | New run and effect IDs, costs and authorization. Record lineage to the source cursor |

**Historical projection.** Resolve a verified checkpoint at or before the target cursor. Check schema and reducer version, validate the checkpoint and fold subsequent events in committed order. Verify the expected high-water mark. Ignore identical redelivery and reject conflicting identities. Stop at a missing transition or unknown state-changing event. Mark the last trustworthy cursor. Rebuild from an earlier checkpoint when possible. A missing optional log affects detail only.

A full project stream can contain unrelated events. Apply continuity checks before filtering. For scoped clients issue an authorized snapshot and opaque continuation cursor. Never assume visible sequence numbers must be contiguous or expose private event counts. Recheck access when the viewer opens a historical artifact and clear cached private details on revocation.

**Driver regression.** Record normalized provider chunks only in an approved fixture capture. Include cancellation, timer firings, retry decisions, model and tool schema versions, graph revision and external response order. Feed the driver an injected clock, ID source, scheduler and scripted adapters. A tool request must match the expected action, canonical input fixture, parent and attempt. Return its recorded result exactly once. A mismatch, unexpected outbound call or exhausted script terminates the run with a minimal diff. Compare normalized commands, ledger totals and resulting state. A transcript alone cannot reconstruct a stream or reproduce a provider's future text.

**New experiment.** Create a new branch and workspace from a known snapshot. Disclose missing inputs, expected spend and differences in worker capabilities. Reevaluate policy, current credentials and placement. Never carry approval consumption, live leases or pending outbox entries from the recording. Keep real execution outside the replay binary.

### Debug bundle and privacy

Export a minimal authorized bundle containing a versioned manifest, pseudonymous IDs, selected records, causal links, artifact availability, schema versions, completeness markers and checksums. Record which replay modes the bundle supports. A structural trace can diagnose ordering without exposing executable payloads. Exact fixture capture requires a separate consent and data policy.

Redact before persistence and again before sharing. Use an allowlist of fields and stable error classes. Keep secrets, raw environment variables, provider headers, private reasoning and arbitrary plugin error text out. Limit inline summaries by bytes and operation count. Store large logs and diffs as access-controlled artifacts with independent expiry and counts for omitted, truncated and redacted values. A pruned artifact shows as expired. Do not reconstruct it from other actors' content.

Treat imported recordings as untrusted data. Enforce schema and size limits, verify included objects and reject unsafe paths. Never load package code, execute a recorded command or resolve a remote URL during import. Include the requesting principal, export scope and expiration in the audit. Revoking online access cannot recall a downloaded copy.

## Reuse from Pi and Fabric

These pinned sources inform the design. The example is original Rust. Follow the [upstream reuse policy](upstream.md) before importing code or fixtures.

| Reference | Reuse | Kaji adaptation |
|---|---|---|
| Pi [session manager](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/session-manager.ts) | Entry IDs, parent links and branch reconstruction | Keep conversation ancestry separate from workflow fan-in and journal order |
| Pi AI [telemetry schema](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/ai/src/telemetry.ts) | Typed request attributes, stop reasons, token classes and cost | Define Rust fields once, track attempts separately and keep high-cardinality IDs off metrics |
| Pi Durable [harness telemetry](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/durable/src/harness/telemetry.ts) | Emit entry IDs and kinds while content stays in the transcript | Resolve content through current access checks and link host failures to affected attempts |
| Fabric [execution trace V1](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/audit-trace.md) and [sidecar tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/audit-sidecar-budget.test.ts) | Bounded structured phases, operation outcomes, omission counters and fallback summaries | Use portable artifact handles across machines. Keep timestamps and correlation data outside the stable content projection |
| Fabric [child trace context](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/agents/trace-context.ts) and [tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/child-trace-context.test.ts) | W3C context and nested call association on child launch | Preserve causal links across relaunch and migration without inheriting the parent environment |

## Release evidence

[Session verification](../releases/inspect.md#verify-a-session-journal)
compares every event, receipt and checkpoint with replay from the origin.
The [300-commit test](../../packages/kaji-runtime/src/journal/writer.rs)
detects mismatches before the second checkpoint. It compares the final
command map, feed and private state with ordinary recovery. It does not
qualify exports, actor migration or external effects.

The local [usage summary](../releases/inspect.md#check-session-usage)
reduces reservations and reports from the retained event feed at one
cursor. [Journal tests](../../packages/kaji-runtime/src/journal/tests.rs)
distinguish missing usage, explicit zero and totals wider than 64 bits.
[Work usage](../releases/work.md#check-work-usage) reads the three pinned
roles in one task. The [recovery matrix](../../packages/kaji-runtime/src/fix/work/tests.rs)
checks counts before the parent records each child result. Account-wide
invoices and cross-host correlation remain open.

The [local trace](../../packages/kaji-runtime/src/journal/trace.rs) verifies
the complete journal before filtering. The [CLI test](../../apps/cli/tests/inspect.rs)
compares repeated exports, checks citation links and excludes identifying
payloads. A [300-event test](../../packages/kaji-runtime/src/journal/writer.rs)
selects 256 events across two checkpoints, validates the row checksum and
compares equivalent windows at opposite ends. This covers the local
structural part of step 4. Session events do not attribute a person.

For step 4 the [team trace](../releases/team.md#trace-one-member) uses
the actor recorded by the board. The [projection](../../packages/kaji-runtime/src/fix/team/trace.rs)
selects one current member's actions after full replay and numbers each
page independently. [Journal tests](../../packages/kaji-runtime/src/fix/team/tests.rs)
check a hidden invalid tail and a page boundary. [Process tests](../../apps/cli/tests/fix/team.rs)
cover mixed authors, stable positions and revocation. The [pinned MCP reader](../releases/mcp.md#read-only-action-history)
checks the peer binding on every read. The [stdio test](../../apps/cli/tests/mcp/team_reader.rs)
rejects a caller-selected member and rechecks a saved page after revocation.
This covers local attribution and structural export. Tenant isolation,
live stream filtering, cross-epoch history, audit of downloaded copies,
expiration and replayable bundles remain open.

### Slow Hub viewers

The [Unix socket test](../../apps/cli/tests/inspect/hub.rs) leaves two
event bodies unread. A third stream gets HTTP 503 while an ordinary
timeline read succeeds. Without closing the first two clients, it opens
two replacements and compares the resumed update with the CLI trace from
the last fully applied snapshot. This covers [Hub stream capacity](../releases/hub.md).

In a separate Linux experiment at `d8a093e8`, an instrumented listener
limited the send buffer on each accepted socket to 4,608 bytes. Each
unread body had 4,097 bytes queued both before and after replacement.
The direct and guest CLI traces were 10,902 and 10,635 bytes including
the trailing newline. Across five
trials per mode, both replacements connected and the first replay
matched in 2.11–2.36 seconds from opening the first unread stream.
All 50 timeline reads during the stalls succeeded. The committed test
uses normal socket settings. Gateway write timeouts and telemetry
exporter performance still need separate qualification.

### Remaining qualification

1. Replay the same journal from zero and from every checkpoint. Compare projections at each cursor. Test forked branches, expired evidence, schema upgrades, missing history and duplicate notifications.
2. Feed the [provider fixture](examples/providers/src/lib.rs) through scripted attempts and the [code-mode fixture](examples/code-mode/src/lib.rs) through recorded results. Inject a mismatched call and prove the driver stops before any live adapter can run.
3. Disconnect after reservation, after target acceptance and before client acknowledgement. Move the actor to a new epoch. Simulate clock skew, duplicate reports, mixed patch inputs and a lost disposable worker. Confirm the inspector distinguishes an unknown effect from a duplicate render.
4. Verify tenant and actor filtering on live streams, historical cursors and export. Check sentinel content stays out of telemetry and shared bundles. Expire a log and remove a team member while the panel is open.
5. Benchmark replay time, index lag, journal growth, first-token overhead and resident memory with export off, healthy and stalled. Publish fixture sizes and actual measurements. Require zero lost durable transitions, bounded diagnostic queues and identical domain state across exporter modes.
