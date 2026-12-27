# Planning backlog

[Roadmap](ROADMAP.md) · [Decision register](DECISIONS.md) · [Progress](PROGRESS.md) · [Acceptance checklists](release-a.md)

Status describes the **design evidence**. Designed means a proposed contract exists. Prototyped means an isolated experiment exercised part of it. Validated applies only to the named check. Implementation-ready means the work can be assigned with a clear boundary, dependencies and falsifiable checks. All release checkboxes stay open until the product passes. Deferred items have explicit entry gates.

| Priority and item | Status | Waits for | Finding, decision and evidence | Remaining question and next action |
|---|---|---|---|---|
| P0 A1 client contract | Implementation-ready | Replay baseline | [Rustdoc](rust-architecture.md#public-rust-interface) checks sendable signatures. D1 preserves existing calls | Freeze the [versioned client cases](session-admission.md) first. Keep test IDs distinct from persisted production IDs |
| P0 A2 supervision | Implementation-ready | A1 | [Composition](examples/composition.rs) demonstrates binding and revocation. D2 keeps factories compiled | Run the [supervision tests](session-admission.md) under pressure. Tune provisional capacity after measurement |
| P0 A3 durability | Implementation-ready | A2 | [Recovery](examples/harness/src/recovery.rs) covers restart. D3–D5 select one fenced writer | Port the [receipt races](examples/session_receipts_test.py) and re-run under independent process crashes |
| P0 A4 tools | Implementation-ready | A2 | [Tool fixture](core-tools.md#run-the-example) exercises scoped inputs. D9 requires Linux confinement | Port the [Linux checks](read-path.md#linux-experiment). Still qualify special files, mount boundaries and live drift |
| P0 A5 conversation | Implementation-ready | A2 | [Assembler](examples/providers/src/lib.rs) buffers fragments. D5 forbids uncertain resends | Port the [fragmentation cases](read-path.md#stream-boundary), reject invalid siblings and test steering before reservation |
| P0 A6 minimum guest | Implementation-ready | A3, A4, A5 | [Compiler](guest-frontend.md) and [VM](unified-vm.md) run in isolation. D7 selects checked Rust | Pass the [mixed acceptance case](guest-release-a.md#one-a6-acceptance-case) through one compiler and recover both lane orders |
| P0 A7 HTTPS | Implementation-ready | A5 | [Transport graph](rust-architecture.md#what-the-dependency-experiment-established) compiled. D6 needs a qualified provider | Qualify the [live binding](read-path.md) against the actual provider before enablement. Inference remains untested |
| P0 A8 clients | Implementation-ready | A3–A7 | [CLI lifecycle](rust-architecture.md#what-a-caller-can-configure) shares one owner | Compare the public client, JSON and terminal using the [reconnect protocol](session-admission.md) |
| P0 A9 distribution | Implementation-ready | A8 | [Candidate matrix](release-a.md#candidate-checks) separates feature builds. D8 keeps the mode choice testable | Use the [release qualification](qualification.md) procedure after A8. Measure the budgets and test the actual artifact before promotion |
| P1 full guest | Deferred | Minimum A6 | [Language](kaji-rust-1.md) describes broader constructs than the A trace | Use the [expansion order](guest-release-a.md#evidence-and-expansion) after the A6 compiler and image tests pass |
| P2 local workflow | Deferred | A9 | [Worktree experiments](workspaces.md#run-the-git-exercise) demonstrate proposal isolation. D10 excludes writes from A | Prove edit preconditions, user changes and descendant cleanup for B |
| P3 actors and adapters | Deferred | B, then C | [Claims](orchestration.md), [mesh](mesh.md) and [terminal fixtures](herdr.md) model independent boundaries | Qualify a local reviewer, then one peer race and each real client |
| P4 placement | Deferred | Supervision and durable claims | [Continuity](continuity.md) and [migration](guest-migration.md) exercise transfer models. D3 keeps one owner | Verify actual host identity, cancellation, recovery and billable cleanup |
| P0 reuse and supply chain | Designed | Candidate inputs | [Reuse map](upstream.md) pins behaviors and optional dependencies | Apply the [release ledger](upstream.md#release-a-reuse-ledger) to the selected build. Resolve redistribution terms before external packaging |
