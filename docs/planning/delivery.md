# Delivery plan and release gates

Start from `main`. Preserve the current [offline replay command](../../README.md#run-locally), its bounded text pipeline, help, version and error behavior. Use its scripted provider as a compatibility fixture. Design the session driver around typed model and tool decisions so it can also host Fabric programs.

## Local harness priorities

Use the [core harness trace](harness.md#the-integration-trace) for independent reads and the [complete loop](complete-loop.md) for a dependent search and read. The first user is a developer in a repository with a terminal and one provider. The core should also be usable as a Rust library with a scripted provider, temporary workspace and local session store.

1. Follow the [agent loop design](agent-loop.md) to build one turn driver for interactive and headless callers. Stream typed events, accept cancellation and record a terminal outcome for each attempt.
2. Exercise the [read-only tools](core-tools.md) in the loop against the repository question below. Bound context and tool results. Let users inspect why a file or excerpt reached the model.
3. Resume an interrupted turn from its durable record. Port the [local restart experiment](local-recovery.md#run-the-restart-experiment) to the runtime. Reconcile incomplete effects before continuing. Prove that restart cannot duplicate a completed action.
4. Add a reviewed edit and test cycle. Show the diff, command decision, test evidence and final workspace state in the same session.

Keep the local acceptance suite runnable with a fake provider and no daemon, network, remote account or external CLI. Use one opt-in real provider for live qualification under the [local credential gate](credentials.md#release-gates). Measure time to first useful output, tool calls, context bytes, correct file citations and recovery after cancellation.

Run the [integrated experiment](complete-loop.md#run-the-experiment) before changing the driver. Require identical evidence from both routes, no premature dispatch and only the missing read after reopening at the search receipt. The [release A gates](complete-loop.md#from-the-experiment-to-release-a) extend that check to a live adapter, a general workspace and the unified guest VM.

Reserve the remaining integration sections for later work. A new integration belongs behind an existing provider, tool, storage or event interface unless a local harness fixture demonstrates a missing capability.

## First milestone • ask a repository question

Use the [Rust package and interface design](rust-architecture.md) for boundaries and the [release A checklist](release-a.md) for landing order. The six outcomes below are cumulative. Several can progress in parallel after the in-memory owner works.

From a fresh terminal, ask “Where does this CLI reject extra arguments, and which test covers it?” One real streaming provider chooses a checked program, searches the workspace, reads the relevant lines and returns a cited answer. The user can interrupt, inspect calls, and resume the session. A headless invocation exercises the same driver. No model credentials are needed to run the test suite.

| Change | Deliverable | Merge evidence |
|---|---|---|
| 1. Behavior fixtures | A tiny Git fixture with an answer, a distractor and a sentinel in unrelated content. Define versioned command, model, action and event records, plus a fake clock | Assert the answer refers to the actual file and test. Assert unrelated content is absent from the next model input. Avoid matching prose verbatim |
| 2. Component hosting | Compiled factories, typed requirements, owned cleanup, validation, a readable composition report. Wire a scripted model, in-memory log and fake workspace | Missing dependency and cycle diagnostics name the path. Failed activation exposes no partial catalog or leaked task. Replace two services with configuration only |
| 3. Read-only dispatch | Local workspace, read, find and grep, result caps and scoped audit records. Exercise a second workspace through a local stdio daemon or a protocol fake | No controller file access through remote tools. Denied paths, symlink changes, timeouts and malformed arguments have no unintended effect. Missing isolation fails closed |
| 4. Conversation | Streaming driver, one real adapter, cancellation, steering, follow-up, journal, resume and terminal plus JSON consumers | Split tool arguments, interrupted streams, truncated calls, duplicate completions and provider errors have deterministic outcomes. Resume never runs an old call again |
| 5. Program execution | One real checked guest, scoped catalog, bounded concurrency and diagnostics. Read-only tools only | A loop and independent queries fit in one program. Bad types cause zero calls. Infinite loops terminate. A nested denied action stays denied. Compare direct and program results for the same inputs |
| 6. Integration | Run the opening question with recorded streams in CI and an opt-in live provider locally | Publish the redacted trace, model-visible bytes, latency, call count, usage and observed failures. A mock-only pass is insufficient for the live milestone |

Follow the [Rust code mode port](rust-code-mode.md). Run the [Rust compiler fixture](guest-compiler.md#run-the-rust-example) alongside the first harness tests. Defer remote compatibility experiments until a remote adapter is selected. Each must produce a small reproducer and a decision before its dependent change. Prefer Tokio for scoped async work and bounded channels, Serde for wire records, SQLite for local transactions and a terminal renderer consuming events. These are candidates, not a package list to install upfront.

## Incremental product releases

| Release | What the user can do | Release gate |
|---|---|---|
| A. Inspect | Use the first milestone locally | Same session semantics in terminal and JSON. No writes or shell enabled by default |
| B. Fix | Request an edit in a worktree, approve a command, see a diff, run tests and accept or discard it. Add skills, context folding and branch navigation | Reproduce a failing test, fix it and show evidence. A concurrent edit invalidates the patch. Denied execution leaves the checkout untouched. Stopping a job collects descendants |
| C. Delegate | Define a reviewer, invoke it by name, inspect its session, steer it and receive a single report. Add an SSH tools profile | Run the same fixture locally and on a configured VPS. Verify target identity and source digest. A dropped connection never triggers local execution or a duplicate submission |
| D. Collaborate | Run a lead and two peers with dependencies, task claims, plan approval, direct messages, independent worktrees and a team view | Two peers race for one task and only one wins. A stale owner cannot complete it. A peer can reject a plan, revise and resubmit. A restarted lead receives one logical completion |
| E. Run unattended | Start a durable actor on a resident host or an isolated disposable job. Reattach from another client and collect the patch | Kill the client after submission. Recover by ID. Simulate lost acknowledgments, expired leases, interrupted artifact export and failed teardown. Report every unconfirmed resource |
| F. Extend | Register an MCP server, saved program, alternative model and optional Fovea/Contour components. Introduce rolling replacement only after restart-based profiles are stable | Removing a component removes its prompt and actions together. A saved program runs under current grants. A replacement cannot change an in-flight binding or override a revocation |

The dependency order is intentional. A real SSH job needs process supervision from B. Durable team recovery depends on the task store in D. Revisit the order of C through F after the local edit and test cycle passes.

## External client access

Follow the [gateway release gates](gateway.md#release-gates). Start with scoped MCP reads over stdio. Require durable mesh and workflow receipts before enabling delegation. Qualify each client with hooks disabled first.

Qualify [profile sync](profile-sync.md#release-gates) on isolated targets before managing existing client installations. Include a shared Codex and Pi skill tree and an offline VPS in the rollout.

## Mesh milestones

Use the [mesh delivery gates](mesh.md#delivery-gates) to qualify inbox transactions, adapter reconciliation and context filtering before multi-host fan-out. Test the four-agent workflow with a shared root budget.

## External actor milestones

Follow the [adapter qualification order](external-agents.md#qualification-order) from scripted vendor protocols to a live mixed team. Test human-controlled terminals and managed bridges separately before admitting unattended tasks.

## Persistent terminal milestones

Follow the [Herdr adoption gates](herdr.md#adoption-gates). Verify lifecycle and read-only observation before keyboard takeover. Keep the headless runner independent of Core.

## Git workspace milestones

Follow the [workspace delivery gates](workspaces.md#delivery-gates). Verify isolated edits, candidate integration and preservation of user changes before remote publication. Evaluate Herdr terminal attachment separately from Git ownership.

## Remote execution milestones

Follow the [environment delivery gates](environments.md#delivery-gates). Validate a scoped workspace adapter, then an operator-owned VPS, before adding managed infrastructure. Require a provider inventory and teardown drill before scaling disposable workers.

## Daemon milestones

Follow the [daemon delivery gates](daemon.md#delivery-gates). Prove local command and event semantics over IPC, then reuse the same conformance cases for HTTPS and mobile catch-up. Validate worker leases separately from workspace RPC.

## Persistence milestones

Follow the [storage release gates](storage.md#release-gates). Prove local commit and recovery before remote dispatch, verify artifact publication before moves and rehearse a fenced restore before depending on an always-on Hub.

## Observability milestones

Use the [replay release evidence](observability.md#release-evidence) throughout delivery. Ship cursor-based inspection with the journal, record scripted regressions before live tools and verify remote receipt reconciliation before enabling cross-machine retries.

## Security milestones

Apply the [security release gates](security.md#release-gates) across milestones. Require scoped admission for the first read, verified isolation before untrusted execution, durable approval consumption before writes and lease reconciliation before remote handoff.

## Plugin milestones

Follow the [plugin delivery gates](plugins.md#delivery-gates). Begin with explicit skill loading and trusted compiled factories. Prove identical tool outcomes across clients, then test replacement with a live remote attempt before adding external executable packages.

## Terminal milestones

Follow the [terminal walkthrough and release evidence](tui.md#release-evidence). Ship conversation and interrupt handling alongside the headless driver. Add roster and board navigation when task claims exist. Gate remote approvals on command reconciliation with a second client. Keep the offline preview separate from the CLI.

## Provider milestones

Follow the [provider implementation sequence](providers.md#implementation-sequence-and-evidence) for the first streaming adapter. Use OpenAI Responses as the proposed offline protocol target and Anthropic Messages as a second conversion test. Confirm available credentials and operator policy before selecting live endpoints. Keep automatic fallback disabled until cross-provider and recovery tests pass.

## Tool execution milestones

Apply the [code mode gates](code-mode.md#delivery-gates) to A and B. The isolated QuickJS example establishes feasibility only. Require a checked guest and worker isolation before untrusted calls. Exercise local MCP fixtures early and enable external servers in F. Evaluate [policy and compiler tooling](verification.md) separately from the runtime release.

## Context and memory milestones

Run the [context release gates](context.md#evidence-and-release-gates) alongside each product milestone. Start with active-branch isolation and provider request budgeting. Establish recall quality and total team cost before adding semantic search.

## Orchestration milestones

Use the [reconnect scenario](orchestration.md) across releases C through E. In C, prove one child can report once after a parent reconnects. In D, add a team board, serial inboxes and a graph that requires both a test and an independent review of the same patch. In E, restart the lead and lose a remote launch response. Reconcile the original job before reassigning work. Defer quorum and automatic revision loops until these cases pass.

## Mobile and web delivery

Use the [Session continuity](continuity.md) protocol for laptop-to-VPS moves and recovery from disposable boxes. Require the [guest migration gates](guest-migration.md#integration-gates) before moving an in-flight code-mode call. Apply the [transport gates](guest-transport.md#integration-gates) and [HTTPS gateway gates](guest-gateway.md#integration-gates) before enrolling live workers. Follow the [Hub release gates](hub.md#release-gates) across releases. A provides the event contract for a read-only viewer. B adds authenticated controls. C and D expose remote placement and team views. E adds durable handoff, cleanup tracking and capability-tested hosted adapters. Start with the [offline handoff mockup](examples/hub.html).

## Scenarios that must fail safely

These checks run in the [offline workspace suite](PROGRESS.md#harness-verification).
**Local** covers the indicated product path. **Partial** leaves an integration
open. **Simulated** exercises the product with a fake provider or transport.
No row qualifies an external service.

| Injected fault | Expected observation | Current evidence and limit |
|---|---|---|
| User cancels while approval is pending | A late “yes” has no effect | Local · [Work plans](../../apps/cli/tests/work.rs) and [drafts](../../apps/cli/tests/fix/author.rs) reject late authorization after reopening. This covers cancellation before the first request |
| Guest calls a hidden tool by computed name | No dynamic bypass of the direct catalog or scope | Local · [Computed calls and indexing](../../packages/kaji-runtime/src/driver/guest_tests.rs) fail before even an earlier allowed search. [Direct dispatch](../../packages/kaji-runtime/src/actions/workspace_tests.rs) denies unknown tools |
| A child requests another child after the shared budget is reserved | Refuse with a visible reason or bound the queue. Never wait while holding the last slot | Partial · [Work](../../packages/kaji-runtime/src/fix/work/tests.rs) partitions slots before starting a fixed set of children. [Board verification](../../apps/cli/tests/fix/team.rs) refuses concurrent overbooking. [Bound team work](../../apps/cli/tests/work.rs) shares request and cost ceilings. Recursive child requests and host-wide scheduling remain open |
| Provider accepts a job and the controller dies before storing the reply | Look up the durable key. Never submit again while uncertain | Simulated · [Lost allocation reply](../../packages/kaji-runtime/src/fix/lease/tests.rs) reopens the ledger and counts one create. [Lost job start](../../apps/cli/tests/remote_job.rs) recovers the host journal |
| A teammate says “approved” in chat | The message cannot authorize a pending request | Local · [Revision-bound decisions](../../packages/kaji-runtime/src/fix/team/tests.rs) reject completion even after the lead sends that exact message. A separate approval must name the current plan |
| Two agents edit the same lines | Preserve both patches. Require reconciliation and fresh verification | Local · [Integration tests](../../apps/cli/tests/fix/integration.rs) cover same-line conflict, explicit resolution and a clean merge that fails tests. The operator can [select two completed tasks](../releases/team.md#integrate-completed-tasks) for fresh verification |
| Sandbox expires before export | Preserve known logs, distinguish incomplete artifacts from the provider outcome | Simulated · [Lease recovery](../../packages/kaji-runtime/src/fix/lease/tests.rs) fences late workers and reports missing exports even after a final invoice. Live provider log retention and teardown remain unqualified |
| Project config names a new cloud target | No upload or spend until a trusted operator binds the destination and scope | Simulated · [SSH client](../../apps/cli/src/remote/tests.rs) refuses profiles inside the active checkout before transport. The [lease controller](../../packages/kaji-runtime/src/fix/lease/tests.rs) refuses changed provider or quote before creation. No automatic project discovery of providers |

## How to decide whether this is better

Use the [testing and evals plan](evals.md) for the benchmark pack, grader checks, paired analysis and promotion criteria. Start with the [offline exercises](evals.md#run-the-offline-exercises) before running approved live comparisons.

Use the same model revision, task snapshots, tool permissions and budgets across Pi alone, Pi with Fabric, and Kaji. Include direct lookup, multi-file tracing, a single-file fix, competing hypotheses, a two-writer conflict and a disconnected remote job. Run each repeatedly, publish sample counts and failed attempts, and keep deterministic fault injection separate from model quality.

Track accepted patches and passing tests first. Then compare provider turns, input/output tokens, guest repair attempts, time to first visible progress, total wall time, peak memory, remote spend, cancellations and orphaned resources. Report totals across children. A faster answer that omitted a failing verification is a failure. Set latency and size budgets after measuring the baseline. Duplicate externally visible writes, unauthorized effects and silently lost approvals block release.

## Decisions to revisit with evidence

- **Guest language and packaging.** Evaluate [checked Rust blocks, Rune and Rust-to-Wasm](native-code-mode.md) on the same tasks. Start with the [restricted async Rust profile](syn-interpreter.md), [bytecode integration gates](rust-bytecode.md#next-integration-gates), [loop recovery gates](loop-bytecode.md#integration-gates), [unified VM](unified-vm.md#integration-order), [recursive frontend](guest-frontend.md#diagnostics-and-rollout), [type system gates](guest-types.md#diagnostics-and-release-gates), [repair gates](guest-diagnostics.md#integration-gates), [resource gates](guest-resources.md#integration-gates), [async runtime gates](guest-async.md#integration-gates) and [collection and join gates](kaji-rust-1.md#implementation-gates) for interactive turns and keep the TypeScript frontend as the Fabric compatibility reference.
- **First provider.** Pick one available tool-capable streaming API using recorded fixtures and one authorized live run. Delay broad protocol compatibility until tool IDs, usage, cancellation and errors are correct.
- **First remote target.** Prefer an operator-controlled Linux SSH fixture for reproducibility. Evaluate a disposable provider against snapshot import, process supervision, spend controls, cancellation, patch export and verified deletion. No cloud vendor belongs in the driver.
- **Compatibility scope.** Preserve behavior. Add importers for selected Markdown agent profiles, skills or saved programs only where a fixture demonstrates value. Reject unsupported grants explicitly. Binary compatibility with arbitrary Pi or DSH plugins is outside the plan.
