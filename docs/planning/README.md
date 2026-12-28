# Kaji planning

Kaji is a standalone Rust coding harness combining Pi's interactive sessions with Fabric's programmable execution and agent coordination. The first goal is a dependable local loop that can inspect a repository, make a reviewed change, run tests and resume after interruption.

These documents describe proposed behavior. The [repository README](../../README.md) describes what runs today.

## Current focus

Start with [delivery coverage](PROGRESS.md#delivery-coverage) for the commands
available in releases A–F and the evidence still missing. The
[required offline checks](PROGRESS.md#offline-release-checks) identify one
CI regression for each release stage. The [harness checks](PROGRESS.md#harness-verification) link each local workflow
to its tests. Replay remains the default and `inspect` needs explicit
opt-in pending operator review. See [qualification](qualification.md) for
the build and rollback procedure.

For each change, pick a [release gate](delivery.md#incremental-product-releases),
check the current CLI or Rust interface against it and reproduce the gap.
Update the owning guide and the evidence table when the workflow changes.
Keep isolated experiments, scripted CLI checks and live qualification
separate. A passing planning example alone leaves the product gate open.

Use the [roadmap](ROADMAP.md) to locate each subsystem, the [backlog](BACKLOG.md) to choose work, the [decision register](DECISIONS.md) to resolve overlapping proposals and the [progress checkpoint](PROGRESS.md) to resume verification.

Start with the [Rust crate architecture](rust-architecture.md) and [release A implementation sequence](release-a.md). They map the first usable local harness to the existing CLI and library, their public interfaces, Cargo features and nine independently verifiable changes.

Follow [one complete loop](complete-loop.md) through streaming, direct tools or checked Rust, a SQLite restart and a cited answer. The [core harness walkthrough](harness.md) explains the turn contract. The [local milestones](delivery.md#local-harness-priorities) define what must work before release.

The remote worker, mobile Hub, external client and fleet plans below are optional integrations. Keep their dependencies out of the local execution path.

## Where to start

| Question | Plan |
|---|---|
| Which Rust package owns each interface and dependency? | [Crate architecture](rust-architecture.md) |
| What happens if admission commits and the response is lost? | [Session admission and reconnect](session-admission.md) |
| When can a file excerpt reach the model and a streamed call run? | [Workspace evidence and provider admission](read-path.md) |
| What can land in parallel, and how do we qualify the first usable release? | [Release A implementation sequence](release-a.md) |
| How do the model, tools, actors and teams work together? | [Runtime design](design.md) |
| How do I manage actors, teams and workflows in the terminal? | [Terminal experience](tui.md) |
| When do steering, follow-ups, cancellation and recovery take effect? | [Inside the Rust agent loop](agent-loop.md) |
| What happens if Kaji exits between a provider request and a committed answer? | [Resuming a local coding session](local-recovery.md) |
| How does the agent stream responses, authenticate and switch providers safely? | [Agent loop and model providers](providers.md) |
| How do read, write, edit, bash, grep and find work? | [Core tools](core-tools.md) |
| Can agents write Rust directly, and how do syn, Rune and Rust-to-Wasm compare? | [Rust-native code mode](native-code-mode.md) |
| Which Rust constructs and tools must work together for the first release? | [Release A guest contract](guest-release-a.md) |
| Which Rust blocks can agents write, and how do async calls resume? | [The syn interpreter](syn-interpreter.md) |
| How does syn lower to typed IR, verified bytecode and resumable execution? | [Rust bytecode](rust-bytecode.md) |
| How do loop back edges preserve ownership and resume partially completed joins? | [Loop bytecode](loop-bytecode.md) |
| How do the compiler and loop VM share one typed IR and recover from SQLite? | [Unified guest VM](unified-vm.md) |
| How can one recursive compiler lower supported syn trees into the unified IR? | [General Rust frontend](guest-frontend.md) |
| How do inference, generics, closures and loans interact with durable tool calls? | [Guest type system](guest-types.md) |
| How do agents locate compiler errors, repair a draft and recompile safely? | [Diagnostics and source maps](guest-diagnostics.md) |
| How does the guest bound work, enforce capabilities and replay deterministically? | [Resources and effects](guest-resources.md) |
| How does Tokio schedule, cancel and move a suspended guest between workers? | [Async guest runtime](guest-async.md) |
| How does a suspended guest move to a VPS or disposable box with tools in flight? | [Cross-machine worker migration](guest-migration.md) |
| How do workers enroll, renew leases and resume a checkpoint stream over mTLS? | [Authenticated worker transport](guest-transport.md) |
| How does an Axum gateway issue, rotate and revoke worker certificates over HTTPS? | [HTTPS worker gateway](guest-gateway.md) |
| How do loops, matching, collections, errors and parallel reads work together? | [kaji-rust/1 language](kaji-rust-1.md) |
| How do we port the full Fabric code-mode pipeline to Rust? | [Rust port](rust-code-mode.md) |
| Which Rust crates implement parsing, checking, compilation and execution? | [Guest compiler and runtime](guest-compiler.md) |
| How does a checked program call native tools and MCP servers? | [Code mode and tool execution](code-mode.md) |
| Where do GDP Wired, Bend 2 and Prism Forge fit? | [Policy verification and Rust builds](verification.md) |
| How do actors delegate, share work, exchange messages and accept evidence? | [Actors, teams, mesh and workflows](orchestration.md) |
| What should each actor remember, share and retrieve within a prompt budget? | [Context engineering and memory](context.md) |
| How do we benchmark agents, tools and workflows and catch regressions? | [Testing and evals](evals.md) |
| How can external clients use Kaji through MCP, skills and hooks? | [Agent gateway](gateway.md) |
| How do we keep client settings, MCP servers, skills and hooks in sync across machines? | [Profile sync](profile-sync.md) |
| How do client logins and worker grants stay isolated? | [Credentials and secrets](credentials.md) |
| How do external actors message peers, delegate tasks and share evidence across machines? | [Cross-environment mesh](mesh.md) |
| How can Claude Code, Codex, OpenCode and Pi collaborate as actors? | [External agents through Herdr](external-agents.md) |
| How can the TUI and phone share persistent agent terminals? | [Herdr Core integration](herdr.md) |
| How do agents edit in parallel and integrate changes across machines? | [Git, worktrees and patches](workspaces.md) |
| How do we connect a VPS, provision disposable workers and verify cleanup? | [Remote execution and environments](environments.md) |
| How do the CLI, TUI, mobile Hub and workers communicate? | [Daemon and protocols](daemon.md) |
| Where do sessions, events, artifacts and agent state live across machines? | [Storage and persistence](storage.md) |
| How can Kaji run offline with embedded Turso and share project data through Turso Cloud? | [Native Turso storage and AgentFS](turso.md) |
| How do we trace, debug and replay work across machines? | [Observability and replay](observability.md) |
| Who can authorize actions, delegate access and run code on another machine? | [Security and permissions](security.md) |
| How can a package add tools, actors, skills and terminal panels? | [Plugins, extensions and skills](plugins.md) |
| How do we replace a model, driver or workspace without changing its consumers? | [Component architecture](components.md) |
| How do we manage a workflow across a laptop, VPS and disposable workers? | [Mobile and web Hub](hub.md) |
| How do we preserve conversation context, uncommitted changes and job ownership during a move? | [Session continuity](continuity.md) |
| Which parts of Pi, Fabric, DSH and Jev can we reuse? | [Reuse ledger and licensing](upstream.md#release-a-reuse-ledger) |
| What should we build first and how will we verify it? | [Delivery milestones and release gates](delivery.md) |

## First milestone

Answer a real repository question through a streaming model and a checked, read-only program. Show the evidence behind the answer, let the user interrupt and resume, and exercise the same driver from the terminal and headless client.

Release A targets checked Rust blocks and one opt-in native DeepSeek profile. Both need integrated qualification. TypeScript belongs to a later Fabric compatibility profile. An operator-controlled Linux VPS is a remote candidate. Treat Codex Cloud as a hosted task integration until its adapter can demonstrate the capabilities required for a full session move.

## Design experiments

- [Rust guest language comparison](native-code-mode.md#run-the-comparison) runs a checked Rust block and optional Rune and Wasmi tests.
- [Async interpreter tests](syn-interpreter.md#run-the-tests) compare checked Rust blocks with the SDK and restore pending tool calls.
- [Bytecode tests](rust-bytecode.md#run-the-experiment) check branch ownership, instruction verification, suspension and the published trace.
- [Loop VM tests](loop-bytecode.md#run-the-experiment) restore partial joins in a fresh process and check both completion orders.
- [Unified VM crash matrix](unified-vm.md#run-the-crash-matrix) interrupts SQLite transitions before and after commit.
- [Collection and join tests](kaji-rust-1.md#run-the-experiment) check bounded loops and ordered results under reversed completion.
- [Type checker constraints](guest-types.md#run-the-experiment) cover generic calls, nominal identity, field moves and live loans.
- [Compiler repair tests](guest-diagnostics.md#run-the-experiment) check source ranges, bounded repairs and suspension locations.
- [Resource and effect tests](guest-resources.md#run-the-experiment) check static bounds, live grants, durable credits and receipt order.
- [Async runtime tests](guest-async.md#run-the-experiment) exercise cooperative turns, cancellation, conflicting receipts and worker handoff during a join.
- [Worker migration tests](guest-migration.md#run-the-experiment) transfer a suspended VM over loopback, reconcile the outstanding lookup and resume in a separate process.
- [Transport tests](guest-transport.md#run-the-experiment) check certificate enrollment, mutual TLS, a dropped transfer, verified chunks and lease expiry.
- [HTTPS gateway tests](guest-gateway.md#run-the-experiment) exercise two Axum listeners, certificate activation, key rotation and revocation on open HTTP/2 connections.
- [Rust guest compiler](guest-compiler.md#run-the-rust-example) parses and executes a checked read with Oxc and a Rust interpreter.
- [Core tool tests](core-tools.md#run-the-example) run six Rust operations through fixed QuickJS programs and direct calls on Linux with Bash.
- [Core harness exercise](harness.md#run-the-example) follows a repository question through two reads, recovery and a cited answer.
- [Complete loop experiment](complete-loop.md#run-the-experiment) compares direct and guest requests for the same file evidence, including a process exit between grep and read.
- [Local restart experiment](local-recovery.md#run-the-restart-experiment) interrupts all seven SQLite commits on both sides and checks which model requests can be recovered.
- [Agent loop tests](agent-loop.md#run-the-scheduling-tests) exercise stream interruption, queue delivery, stop races and uncertain effects.
- [Credential grant exercise](credentials.md#offline-exercise) checks scope, expiry, cancellation and handoff.
- [Profile sync exercise](profile-sync.md#offline-exercise) checks ownership, local edits, shared skills and worker replacement.
- [MCP stdio exercise](gateway.md#try-the-stdio-exercise) checks tool discovery, scoped reads and workflow retries against a synthetic server.
- [SQLite mesh exercise](mesh.md#run-the-mesh-exercise) checks delegated offers, redelivery, worker changes and context revocation.
- [Mixed team exercise](external-agents.md#run-the-team-exercise) checks cross-agent task delivery, independent verification and stale reports.
- [Herdr adapter exercise](herdr.md#run-the-adapter-exercise) checks framed reads, control handoffs and stale input rejection.
- [Git workspace exercise](workspaces.md#run-the-git-exercise) tests parallel proposals, conflict isolation, patch transfer and stale ref updates.
- [Rust environment lifecycle](environments.md#run-the-lifecycle-exercise) tests lost provisioning replies, placement, expiry, ownership and deletion confirmation.
- [Rust protocol exercise](daemon.md#try-the-protocol) tests JSONL framing, repeated commands, reconnects and worker receipts.
- [SQLite crash fixture](storage.md#run-the-crash-fixture) tests atomic commits, lost replies, stale owners and replica recovery.
- [Offline test suite and paired scorer](evals.md#run-the-offline-exercises) run the design fixtures and expose a workflow failure hidden by aggregate scores.
- [Rust replay example](observability.md#try-the-offline-replay) steps through a remote workflow, a phone approval and a local write receipt.
- [Security decision model](security.md#run-the-decision-model) exercises scoped permissions, one-use approval races and revocation before dispatch.
- [Rust plugin example](plugins.md#try-the-trace-inspector) binds a user-only skill, trace tool, actor template and evidence panel in one package.
- [Interactive Rust terminal preview](tui.md#try-the-terminal-preview) exercises actor drafts, a blocked review and competing decisions from the phone and terminal.
- [Rust component example](examples/composition.rs) tests binding lifetimes, failed replacement and permission revocation. See the [run instructions](components.md#run-the-small-ownership-experiment).
- [Orchestration model](examples/orchestration.rs) checks task claims, lost workers, inbox retries and parallel verification. See the [test instructions](orchestration.md#what-to-borrow-and-test).
- [Context projection](examples/context.rs) checks bounded selection, duplicate reports, scope changes and unrelated team traffic. See the [test instructions](context.md#evidence-and-release-gates).
- [Provider fixture](examples/providers/src/lib.rs) tests streamed tool batches and fallback eligibility. See the [run instructions](providers.md#implementation-sequence-and-evidence).
- [QuickJS bridge](examples/code-mode/src/lib.rs) runs fixed JavaScript against a mock MCP handler. [Policy experiments](verification.md) check call admission separately. Both Cargo examples are independent workspaces.
- [Hub mockup](examples/hub.html) simulates choosing a destination and reviewing a handoff. Open the HTML locally to try it.
- [Handoff fixture](examples/handoff_test.py) exercises Git workspace recovery and a SQLite ownership model. Run `python3 docs/planning/examples/handoff_test.py -v` from the repository root.

These experiments run locally. Real provider calls, distributed recovery and mobile control still need end-to-end tests.
