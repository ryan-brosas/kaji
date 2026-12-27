# Planning backlog

[Roadmap](ROADMAP.md) · [Decision register](DECISIONS.md) · [Progress](PROGRESS.md) · [Acceptance checklists](release-a.md)

Status describes the **design evidence**. Designed means a proposed contract exists. Prototyped means an isolated experiment exercised part of it. Validated applies only to the named check. Implementation-ready means the work can be assigned with a clear boundary, dependencies and falsifiable checks. All release checkboxes stay open until the product passes. Deferred items have explicit entry gates.

| Priority and item | Status | Waits for | Finding, decision and evidence | Remaining question and next action |
|---|---|---|---|---|
| P0 A1 client contract | Verified | Replay baseline | [Rustdoc](rust-architecture.md#public-rust-interface) checks sendable signatures. D1 preserves existing calls | Use the [frozen cases](session-admission.md) in A2. Keep test IDs distinct from persisted production IDs |
| P0 A2 supervision | Verified in memory | A1 | [Composition](examples/composition.rs) demonstrates binding and revocation. D2 keeps factories compiled | Repeat the [supervision tests](session-admission.md) with a blocked disk writer in A3 |
| P0 A3 durability | Verified scripted recovery | A2 | [Recovery](examples/harness/src/recovery.rs) covers restart. D3–D5 select one fenced writer | Retain the 14-cut owner matrix for changes to [receipts](session-admission.md) |
| P0 A4 tools | Verified including empty search freshness | A2 | [Tool fixture](core-tools.md#run-the-example) exercises scoped inputs. D9 requires Linux confinement | Use the same [read path](read-path.md) for guest children |
| P0 A5 conversation | Scripted batch admission verified | A2 | [Assembler](examples/providers/src/lib.rs) buffers fragments. D5 forbids uncertain resends | Qualify the [HTTP stream boundary](read-path.md#stream-boundary) under A7 |
| P0 A6 minimum guest | Saved image and diagnostics verified | A3, A4, A5 | [Compiler](guest-frontend.md) and [VM](unified-vm.md) run in isolation. D7 selects checked Rust | Retain both lane orders in the [mixed acceptance case](guest-release-a.md#one-a6-acceptance-case) and qualify the live route separately |
| P0 A7 HTTPS | Wire digest, budget and loopback verified, live blocked | A5 | [Transport graph](rust-architecture.md#what-the-dependency-experiment-established) compiled. D6 needs a qualified provider | Loopback owner verified with fake workspace. Capture approved [provider frames](read-path.md) and qualify real inference before enablement |
| P0 A8 clients | Scripted acceptance and follow-up cursor verified, pending live A7 | A3–A7 | [CLI lifecycle](rust-architecture.md#what-a-caller-can-configure) shares one owner | Retain both PTY interruption drills and repeat with the qualified provider |
| P0 A9 distribution | Dependent direct p95 above limit with grouped writes, keep opt-in pending review | A8 | [Candidate matrix](release-a.md#candidate-checks) separates feature builds. D8 keeps the mode choice testable | Use the [release qualification](qualification.md) procedure after A8. Repeat on an isolated host, qualify live usage and obtain operator acceptance before promotion |
| P1 full guest | Deferred | Minimum A6 | [Language](kaji-rust-1.md) describes broader constructs than the A trace | Use the [expansion order](guest-release-a.md#evidence-and-expansion) after the A6 compiler and image tests pass |
| P2 local workflow | Deferred | A9 | [Worktree experiments](workspaces.md#run-the-git-exercise) demonstrate proposal isolation. D10 excludes writes from A | Prove edit preconditions, user changes and descendant cleanup for B |
| P3 actors and adapters | Deferred | B, then C | [Claims](orchestration.md), [mesh](mesh.md) and [terminal fixtures](herdr.md) model independent boundaries | Qualify a local reviewer, then one peer race and each real client |
| P4 placement | Deferred | Supervision and durable claims | [Continuity](continuity.md) and [migration](guest-migration.md) exercise transfer models. D3 keeps one owner | Verify actual host identity, cancellation, recovery and billable cleanup |
| P0 reuse and supply chain | Designed | Candidate inputs | [Reuse map](upstream.md) pins behaviors and optional dependencies | Apply the [release ledger](upstream.md#release-a-reuse-ledger) to the selected build. Resolve redistribution terms before external packaging |
