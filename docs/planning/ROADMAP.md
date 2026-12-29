# Roadmap and planning coverage

[Planning index](README.md) · [Backlog](BACKLOG.md) · [Decisions](DECISIONS.md) · [Checkpoint](PROGRESS.md)

**The first product is a local, read-only coding harness.** Preserve the existing offline replay path. A developer should be able to ask a streaming model where a behavior lives, inspect its sources, interrupt the turn and continue it in the same session. The first end-to-end proof uses the CLI argument rejection and its covering test.

Use [delivery](delivery.md) for the user outcomes, [release A](release-a.md) for the change sequence, and the [Rust architecture](rust-architecture.md) for package and API ownership. The priorities below group planning work. They do not change the product release letters. Only the minimum P1 guest is on A's critical path.

For the commands you can run today and the qualification work still open,
see [delivery coverage](PROGRESS.md#delivery-coverage).

## Coverage audit

The [current delivery table](PROGRESS.md#delivery-coverage) tracks working
features and open gates for A–F. The [Fabric comparison](fabric-compatibility.md)
maps upstream behavior to Rust tests and records known differences.

### Delivery gate evidence

Read this with the [release checklist](release-a.md) and the [A–F outcomes](delivery.md#incremental-product-releases).
**Local** means the linked behavior runs in the opt-in build. **Partial**
means the product covers only part of the gate. **Experiment** means the
linked code runs outside the product. **Deferred** needs an operator decision
or an external qualification. Every item in the last column remains open.

| First milestone | Product path and evidence | Remaining proof |
|---|---|---|
| 1. Behavior fixtures | Local · [Session records](../../packages/kaji-runtime/src/session/command.rs), [fixture and citations](../../apps/cli/tests/inspect.rs), [request contents](../../packages/kaji-runtime/src/driver/streaming_tests.rs) | Keep both recorded routes deterministic when changing the grants or fixture |
| 2. Component hosting | Local · [Compiled session bindings](components.md#compiled-session-bindings) validate the workspace and model before writer startup. [Cleanup tests](../../packages/kaji-runtime/src/composition.rs) cover cancellation and reverse release. [Tool visibility](components.md#explain-the-initial-inspect-catalog) explains the first request. | Profile changes require a new owner. [Arbitrary plugin graphs](components.md#3-resolve-two-graphs) and live replacement remain design proposals |
| 3. Read-only dispatch | Local · [Shuffled Git tree and second workspace](../../packages/kaji-runtime/src/actions/workspace_tests.rs) use the same dispatcher. [Interrupted reads](../../packages/kaji-runtime/src/actions/dispatch/tests.rs) keep charges and discard unreturned handles on restart | The second workspace is an in-memory protocol fake. [SSH review](../../apps/cli/tests/remote.rs) still needs separate VPS qualification |
| 4. Conversation | Local · [Session owner](../../packages/kaji-runtime/src/session/mod.rs), [recovery cuts](../../packages/kaji-runtime/src/driver/restart_tests.rs) and [CLI](../../apps/cli/tests/inspect.rs) | Repeat cross-client interruption checks on changes to the owner |
| 5. Programs | Local · [Checked guest](../../packages/kaji-runtime/src/guest/execute.rs), [direct comparison](../../packages/kaji-runtime/src/driver/guest_tests.rs) and [page completion before continuation](guest-release-a.md#pageinfov1) | Retain zero-dispatch diagnostics and both join completion orders. See [language limits](guest-release-a.md) |
| 6. Integration | Partial · [Scripted pairs](../../apps/cli/tests/inspect.rs), [Zro evaluation](PROGRESS.md#model-authored-zro-evaluation) and [hosted timings](PROGRESS.md#a9-hosted-comparison-at-35fae22) | Deferred · reconcile usage, review redacted stream capture, qualify target storage and secure A9 operator acceptance. Replay stays the default |

The following rows follow [delivery](delivery.md#external-client-access) in order.
Use the [offline checks](PROGRESS.md#harness-verification) for product
changes. The [planning suite](examples/regressions.sh) checks examples
and links. Keep [policy and compiler experiments](verification.md) separate
from runtime qualification. Example passes do not establish product or live coverage.

| Gate | Evidence today | Remaining proof |
|---|---|---|
| [Gateway](gateway.md#release-gates) | Partial · [stdio server](../../apps/cli/src/mcp.rs), [team observer](../../packages/kaji-runtime/src/fix/team/peer/observer.rs), [message receipts](../../packages/kaji-runtime/src/fix/team/peer/message.rs) and [queued review recovery](../../apps/cli/tests/mcp/workflow.rs) with an optional [operator watcher](../releases/review.md#watch-one-queued-review) | Resident scheduling, multi-step templates, pinned clients, remote continuity and distribution |
| [Profile sync](profile-sync.md#release-gates) | Partial · [Snapshot comparison](../releases/profiles.md#resolve-the-kaji-declaration) and [shared skill preview](../releases/profiles.md#preview-a-skill-shared-by-codex-and-pi). [Isolated Linux projects](../releases/profiles.md#stage-an-isolated-project) support four MCP formats and roll back the [optional skill](../releases/profiles.md#include-one-skill) with the settings. One [Codex pilot](../releases/profiles.md#codex-project-pilot) verified skill discovery and granted reads across a change and rollback with fresh processes. [Fleet decisions](examples/profile_sync.rs) remain an experiment | Other clients, automatic activation, live reload, roles, hooks, shared ownership, existing installations and fleet recovery |
| [Mesh](mesh.md#delivery-gates) | Partial · [team state](../../packages/kaji-runtime/src/fix/team/state.rs), [peer delivery](../../apps/cli/tests/peer.rs), [competing claims](../../apps/cli/tests/fix/team.rs), [actor context and revocation](context.md#actor-context-on-a-local-board), [inbox review recovery](mesh.md#delivery-gates) and [model reservations](../../apps/cli/tests/work.rs) | Native wakeups, adapter reconciliation, cross-host delivery and invoice settlement |
| [External actors](external-agents.md#qualification-order) | Partial · [Codex turn observation](../releases/codex.md) and [reconnect pilot](external-agents.md#offline-codex-pilot), [Pi RPC delivery](../releases/pi.md), [plain Pi and Fabric pilots](external-agents.md#offline-pi-pilot) and [journal recovery](../../packages/kaji-runtime/src/pi/tests.rs). The [mixed team](examples/external_actors.rs) remains an experiment | Qualify permissions and verified output with and without Fabric. Qualify Codex approvals, Claude Code, OpenCode and managed bridges before a mixed team |
| [Persistent terminals](herdr.md#adoption-gates) | Partial · [Read-only Core pilot](herdr.md#read-only-release-pilot) and [binding checks](../../packages/kaji-runtime/tests/herdr.rs). The [takeover simulation](examples/herdr/) remains an experiment | Process lifetime, live observation, interactive control and deferred remote qualification |
| [Git workspaces](workspaces.md#delivery-gates) | Partial · [candidate workflow](../../packages/kaji-runtime/src/fix/workflow.rs), [conflicts and integration](../../apps/cli/tests/fix/integration.rs), [delegated multi-file verification and discard](../../apps/cli/tests/work.rs) and [one new file under review](../releases/work.md#plan-one-new-file) | Handoff across hosts and protected publication |
| [Execution hosts](environments.md#delivery-gates) | Partial · [SSH job reconnect](../../apps/cli/tests/remote_job.rs) and [simulated lease failures](../../packages/kaji-runtime/src/fix/lease/tests.rs) | Deferred · operator-owned VPS, then independent expiry, teardown, billing and production load |
| [Daemon](daemon.md#delivery-gates) | Partial · [Read-only stdio](../releases/session-protocol.md), [local steering and queue queries](../releases/daemon.md#steer-a-running-turn), [recorded approval waits](../releases/work.md#watch-several-proposals-on-one-board) and [timer-driven board checks](../releases/work.md#resume-approved-work-on-a-timer). [Process tests](../../apps/cli/tests/inspect/daemon.rs) cover launch races, crash recovery, drain and idle exit | Resident project scheduling, automatic project discovery, Hub conformance, worker expiry and upgrade under load |
| [Storage](storage.md#release-gates) | Partial · [local journal](../../packages/kaji-runtime/src/journal/sqlite.rs), [branch replay](../../packages/kaji-runtime/src/journal/writer.rs), [full verification](../releases/inspect.md#verify-a-session-journal), [diagnostic backup](../releases/inspect.md#make-a-diagnostic-backup) [restart tests](../../packages/kaji-runtime/src/journal/restart_tests.rs) and [bounded local exports](../releases/leases.md#keep-one-local-artifact) | Artifact pinning, sync, remote continuity and fenced backup restore |
| [Observability](observability.md#release-evidence) | Partial · [cursor inspection](../../apps/cli/tests/inspect.rs), [local structural traces](../releases/inspect.md#export-a-structural-trace), [member action pages](../releases/team.md#trace-one-member), [session usage](../releases/inspect.md#check-session-usage) including [late operator reports](../releases/inspect.md#record-late-usage), [work usage](../releases/work.md#check-work-usage), [recovery measurements](../releases/measurements/35fae22-recovery.jsonl) | Tenant and live stream filtering, cross-epoch replay, audited exports and slow-subscriber measurements |
| [Security](security.md#release-gates) | Partial · [scope](../../packages/kaji-runtime/src/scope.rs), [approval checks](../../apps/cli/tests/fix/author.rs) and [Linux isolation](../../packages/kaji-runtime/src/fix/runner/tests.rs) | Equivalent plugin admission, multi-device decisions, remote revocation and operational review |
| [Plugins](plugins.md#delivery-gates) | Partial · [Content discovery by digest](../releases/skills.md), [prompt access](../../apps/cli/tests/mcp/skills.rs), [explicit review skills](../../apps/cli/tests/review.rs), [catalog turnover](../../apps/cli/src/mcp/profile.rs), [Inspector sessions](../../packages/kaji-runtime/tests/inspector.rs), and [JSON report expansion](../../packages/kaji-runtime/tests/inspector_view.rs) in the [terminal](../releases/inspect.md#inspect-repeated-events-in-the-terminal) and [Hub](../../apps/cli/tests/inspect/hub.rs) | Live panel replacement, cross-client revocation, and distribution during a live lease |
| [Terminal](tui.md#release-evidence) | Partial · [CLI](../../apps/cli/src/inspect.rs), [team navigation](tui.md#browse-a-local-team) and [Inspector keys and fallback](../../apps/cli/tests/inspect/terminal.py). The [team editor](examples/tui/) is a preview | Conversation editing, streaming thread switches, remote decisions and large transcript measurements |
| [Providers](providers.md#implementation-sequence-and-evidence) | Partial · [DeepSeek family](../../packages/kaji-runtime/src/model/deepseek.rs) with [response ID recovery](../releases/inspect.md#match-a-provider-response-to-an-attempt), [offline Responses and Messages](../releases/recordings.md) and [stream tests](../../packages/kaji-runtime/src/model/deepseek/sse/tests.rs) | [Other protocol fixtures](examples/providers/) need runtime conversion, credential lifecycle and failure recovery before automatic switching |
| [Tool execution](code-mode.md#delivery-gates) | Partial · [runtime VM](../../packages/kaji-runtime/src/guest/vm.rs), [conditional MCP imports](../../apps/cli/tests/import.rs) and [local query recovery](../releases/import.md#recover-a-conditional-lookup) | Dynamic discovery, cross-client parity and resource measurements. Writes remain a [separate approval flow](../releases/work.md) |
| [Context](context.md#evidence-and-release-gates) | Partial · [projection](../../packages/kaji-runtime/src/context/project.rs), [branch isolation and expansion](../../packages/kaji-runtime/tests/context.rs) and [recorded seed comparison](context.md#delegate-seed-comparison) | Recall quality, aggregate fan-out cost and migration |
| [Orchestration](orchestration.md) | Partial · [one review](../../apps/cli/tests/review.rs), [tested patch join](../../apps/cli/tests/fix/team.rs) and [lost launch reply](../../apps/cli/tests/remote_job.rs) | Reconcile the whole graph after lead loss before automatic reassignment |
| [Mobile and web](hub.md#release-gates) | Partial · [Read-only Linux Hub](../releases/hub.md) with [paged history](../releases/hub.md#read-an-earlier-page) and local browser recovery during a CLI tool call. The [mockup](examples/hub.html) and [handoff fixture](examples/handoff_test.py) use simulated data | Physical phone and production gateway qualification, streaming, control, [continuity](continuity.md), [migration](guest-migration.md#integration-gates), [transport](guest-transport.md#integration-gates) and [HTTPS](guest-gateway.md#integration-gates) before hosted operation |

### Planning baseline at `9ba3e15`

These are the owners of the 56 top-level planning guides present at `9ba3e15`. The evidence column records the prototypes available at that revision. Each last column names a missing integration or a deliberately later gate. The [index](README.md) remains the entry point for individual questions.

| Priority and scope | Owning guides | Evidence available | Next proof |
|---|---|---|---|
| P0 product | [Design](design.md), [delivery](delivery.md), [packages](rust-architecture.md), [A1–A9](release-a.md) | Replay binary, Cargo probe, type checks | Build the opt-in candidate in a clean checkout |
| P0 owner | [Harness](harness.md), [complete loop](complete-loop.md), [driver](agent-loop.md), [components](components.md) | Scripted streams, activation and queue fixtures | One public owner survives pressure, cancellation and restart |
| P0 model | [Providers](providers.md), [configuration](provider-runtime.md), [DeepSeek](deepseek-provider.md), [routing](provider-routing.md) | Stream assembler and synthetic routing | Confirm real continuation and billing uncertainty. Multi-route selection can wait |
| P0 visibility | [Context](context.md), [prompt cache](prompt-cache.md), [compaction](cache-compaction.md), [observability](observability.md) | Projection, omission and replay examples | Bound each converted request and prove revoked excerpts disappear |
| P0 durability | [Local recovery](local-recovery.md), [storage](storage.md), [Turso](turso.md) | SQLite commit and crash tests | Restore the actual driver from disk, then compare a second engine independently |
| P0 authority | [Tools](core-tools.md), [security](security.md), [credentials](credentials.md) | Denials, grants, isolated text tools | Confine live traversals and redact the host credential across failures |
| P0 qualification | [Evals](evals.md), [reuse](upstream.md), [verification](verification.md) | Paired scorer, pinned references, policy experiments | Repeat on the built artifact and report quality before cost |
| P1 language | [Code mode](code-mode.md), [Rust port](rust-code-mode.md), [backend comparison](native-code-mode.md), [profile](kaji-rust-1.md), [interpreter](syn-interpreter.md) | Checked blocks and comparison backends | Pin one supported subset and reject everything else before I/O |
| P1 compiler | [Compiler](guest-compiler.md), [frontend](guest-frontend.md), [types](guest-types.md), [diagnostics](guest-diagnostics.md) | Recursive lowering, ownership and repair fixtures | Type and lower the same model-generated program in the installed runtime |
| P1 execution | [Bytecode](rust-bytecode.md), [loops](loop-bytecode.md), [VM](unified-vm.md), [resources](guest-resources.md), [async](guest-async.md) | Independent frame, budget and scheduler tests | Restore each join child against the real journal without resetting credits |
| P2 local changes | [Git](workspaces.md), [extensions](plugins.md), [terminal](tui.md) | Worktree conflicts, scoped plugins and views | B must preserve concurrent user edits, bound processes and verify a patch. Dynamic loading waits |
| P3 teams | [Actors](orchestration.md), [mesh](mesh.md), [external clients](external-agents.md), [Herdr](herdr.md) | Claim races, duplicate delivery, terminal framing | C first qualifies one supervised delegate. D qualifies concurrent peers |
| P3 interoperability | [Gateway](gateway.md), [profile sync](profile-sync.md) | Synthetic stdio and configuration fixtures | Test each installed client independently, with restart and rollback |
| P4 hosts | [Daemon](daemon.md), [workers](environments.md), [continuity](continuity.md), [Hub](hub.md) | Local scripted owner and read-only viewer. Worker handoff and lifecycle models remain experimental | E requires live teardown and durable recovery after disconnect |
| P4 guest portability | [Migration](guest-migration.md), [transport](guest-transport.md), [HTTPS gateway](guest-gateway.md) | Checkpoint transfer and local transport fixtures | Qualify actual hosts, identity lifecycle and transfer failure before moving authority |

The example [gateway skill](examples/gateway/kaji-review/SKILL.md) and [plugin skill](examples/plugins/skills/check-replay/SKILL.md) are fixture inputs. Do not install them into a developer's global configuration to run this plan.

## Release dependencies

1. **A · Inspect.** A1 contracts → A2 owner → independent A3 storage, A4 workspace and A5 streaming. A6 joins all three. A7 needs A5 only. A8 integrates both paths. A9 decides whether to enable them by default.
2. **B · Fix.** Reuse A's grants, evidence and receipts. Add a verified worktree base, preview, approval bound to exact inputs, atomic edit, supervised test and explicit accept or discard. A changed base expires approval. Preserve a failed patch for inspection.
3. **C · Delegate.** Build on B's process cleanup. Release one named local reviewer before allowing an SSH tools profile. Require workspace identity, bounded grants, attributable findings and a failed-connection test with no local fallback.
4. **D · Collaborate.** Require C plus durable task claims and inbox deduplication. Give peers separate worktrees and one shared parent budget. Prove a stale claimant cannot publish a completion. Treat external clients and terminal control as separately qualified adapters.
5. **E · Run unattended.** Extend D's durable ownership to remote execution. Require lease fencing, evidence export and confirmed cleanup. A phone may reconnect to an existing owner without moving it. An unconfirmed teardown remains visible and chargeable.
6. **F · Extend.** Review optional MCP, provider, plugin and UI adapters individually. Local static configuration and a built-in skill may land earlier. Hot replacement waits for validated activation, rollback and in-flight scope tests. No extension requires E unless it depends on remote placement.

Re-evaluate C–F after B using failure rates, verification quality and user demand. Do not expand A to satisfy a later demo.
