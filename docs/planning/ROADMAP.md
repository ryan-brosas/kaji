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
| P4 hosts | [Daemon](daemon.md), [workers](environments.md), [continuity](continuity.md), [Hub](hub.md) | Protocol, handoff, lifecycle models and UI mockup | E requires live teardown and durable recovery after disconnect |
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
