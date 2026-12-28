# Implementation sequence for release A

[Planning index](README.md) · [Rust crate architecture](rust-architecture.md) · [Delivery milestones](delivery.md#first-milestone--ask-a-repository-question) · [End-to-end trace](complete-loop.md)

**Release A adds read-only repository questions to the existing replay binary.** A developer can ask where the CLI rejects extra arguments, see the supporting lines and test, interrupt the process, and continue the same session. Rust callers and the two CLI renderers use the same owner. Each change below lands on `main` with its own evidence. The [required offline checks](PROGRESS.md#offline-release-checks) track one regression per stage. Open boxes still need the stated evidence.

## Landing order and dependencies

Land A1 → A2 → A3 → A4 → A5 → A6 → A7 → A8 → A9 as the default review order. The table gives the actual dependency graph. A3, A4 and A5 can branch independently from main after A2. A6 and A7 can proceed in parallel once their respective prerequisites land. A8 is the first user-facing integration. A9 enables the feature by default only after qualification.

| PR | Waits for | Owns | [Milestone outcomes](delivery.md#first-milestone--ask-a-repository-question) |
|---|---|---|---|
| A1 | Current main | Replay fixtures and session types | 1. Behavior |
| A2 | A1 | Component lifecycle, owner, memory journal and fake ports | 2. Hosting |
| A3 | A2 | SQLite journal, fencing and recovery | 4. Conversation |
| A4 | A2 | Workspace catalog, dispatch and scoped reads | 3. Dispatch |
| A5 | A2 | Context projection, normalized streaming and decisions | 4. Conversation |
| A6 | A3, A4, A5 | Checked Rust and resumable VM | 5. Programs |
| A7 | A5 | Credential binding and streaming HTTPS | 4. Conversation |
| A8 | A3, A4, A5, A6, A7 | Library lifecycle, CLI and renderers | 6. Integration |
| A9 | A8 | Qualification, defaults, CI and release notes | 6. Integration |

The six outcomes are cumulative acceptance criteria. For example, A5 can finish with a scripted adapter, but outcome 4 stays open until the live adapter and restart paths have run through the same driver. Keep the first cut local. The worker gateway, TUI, mesh, plugin SDK, edits and shell have no place on this critical path.

### Evidence rules

- Below, `rt/` abbreviates `packages/kaji-runtime/`. Paths are proposed. Test private ports in crate-local `#[cfg(test)]` modules. Reserve `rt/tests/` for clients of public exports. Add a dependency to its owning manifest only with its first caller. Rebase concurrent manifest changes, regenerate the shared lockfile through Cargo, inspect the diff and retest isolated features. Do not replace another branch's lockfile wholesale.
- For each PR, collect the baseline on the parent main revision first. Use the same host, stable toolchain, release profile, input digest and warm dependency cache for both revisions. Record commit, profile and exact invocation. For latency, warm five times and measure 30 runs with a monotonic clock, reporting median and nearest-rank p95. Use operation counts and byte totals where those are better signals. Compare new paths to the named planning fixture or the specified control until main has an equivalent.
- Performance limits below are **proposed failure thresholds**. Record raw measurements and investigate failures before changing a budget. Keep host-sensitive timing out of deterministic CI. Live checks drive the actual boundary introduced by the PR. Only A7 and A9 require a paid route, under the [local credential gate](credentials.md#release-gates). Test synthetic data first.
- Request operator review before merging changes to client contracts, model-visible behavior, authority, recovery UX or defaults. For this sequence that means A1 and A3–A9. A2 stays internal unless it changes an interaction. Attach sample input, redacted output, failures, performance results and rollback instructions to the review.

## A1 — Freeze replay and client contracts

Use the [command, owner and journal specification](session-admission.md) for A1–A3 and A8. Its rollback table applies independently to each of those changes.

- [x] **Depends on** the current [CLI tests](../../apps/cli/tests/cli.rs). Record help, version, exit codes, bounded input and the exact workspace members output before moving code.
- [x] **Files** — `apps/cli/tests/cli.rs`, `tests/fixtures/inspect/`, `rt/src/{lib.rs,session/}`, `rt/tests/session_contract.rs`, runtime manifest. Introduce the empty `local` feature and gate the additive [session types](rust-architecture.md#public-rust-interface).
- [x] **Change** — define typed command IDs, turn IDs, revisions, cursors, receipts, client errors and feeds. Freeze version 1 fixture records for model frames, intents and facts. Include a fake clock, a real branch and covering test, a distractor and an unrelated sentinel.
- [x] **Unit** — compile an external consumer that moves a handle across a task boundary. Reject accidental ID substitution, unknown wire versions and conflicting command reuse in the fixture.
- [x] **Live** — run `kaji run examples/members.json Cargo.toml`, `kaji --help extra` and the invalid program case. Compare stdout, stderr and status with main. Inspect fixture citations against the copied source.
- [x] **Performance** — time 30 warm subprocess launches of the replay example. Fail above main p95 × 1.20 plus 2 ms. Fail on any new normal or build package in replay-only mode.

## A2 — Run one supervised in-memory turn

- [x] **Depends on** A1. Consume the frozen commands and facts.
- [x] **Files** — `rt/src/{composition,scope}.rs`, `rt/src/{driver,journal,model,actions}/`, `rt/src/driver/hosting_tests.rs`, runtime manifest and lockfile. Add Tokio and `tokio-util` under `local`.
- [x] **Change** — activate typed factories for a scripted model, memory writer and fake workspace. Admit one question, commit a result, drain children and release resources in reverse order. Allow implementations to change through a trusted profile. Keep the owner private.
- [x] **Unit** — port [composition failures](examples/composition.rs) and extend coverage. Inject a missing service, cycle, partial activation, saturated preview channel and cancellation during acquisition. Require no published partial catalog, orphan work or lost settlement.
- [x] **Live** — drive a real Tokio owner with two subscribers. Pause one, submit the same ID twice, then stop while the model is waiting. Observe one admission, one stopped turn and identical committed history on catch-up.
- [x] **Performance** — record outstanding workspace references after main's composition fixture releases its final pin. Track retained references, live tasks and queued items over 100 open/stop cycles. Fail on any remaining child after shutdown or queue growth beyond its declared capacity.

## A3 — Recover one disk-backed turn

- [x] **Depends on** A2's journal contract. Use the same scripted services.
- [x] **Files** — `rt/src/journal/{mod,sqlite,recovery}.rs`, `rt/src/journal/migrations/`, `rt/src/journal/restart_tests.rs`, runtime manifest and lockfile. Add bundled `rusqlite` under `local` and share the optional `serde_json` entry with A5.
- [x] **Change** — replace the memory writer with a bounded mailbox to a SQLite thread. Transactionally persist command identity, owner epoch, branch head, ordered facts, receipts and checkpoints. Check schema version before writes. Back up before migration and reject a newer schema safely.
- [x] **Unit** — run identical append, replay and conflict cases against both stores. Inject stale epochs, lost acknowledgements, corruption, disk-full errors, stale cursors and interrupted migrations. Verify snapshot plus tail equals full replay.
- [x] **Live** — kill a child process before and after each commit in the [restart matrix](local-recovery.md). Reopen from another process. Completed operations stay settled, an uncertain send stays blocked and a second writer cannot acquire ownership.
- [x] **Performance** — compare dispatch counters with the main [recovery fixture](examples/harness/src/recovery.rs) for every crash point. Fail if any settled operation repeats or the owner automatically replaces any uncertain send. Record p95 time to recover a 1,000-event journal on the test disk. Fail above 500 ms.

## A4 — Read real repository evidence

Use the [evidence and provider specification](read-path.md) for A4, A5 and A7. It defines shared acceptance limits and the rollback boundary for each unit.

- [x] **Depends on** A2's workspace port. Use its memory writer.
- [x] **Files** — `rt/src/actions/{mod,dispatch,workspace}.rs`, `rt/src/actions/workspace_tests.rs`, runtime manifest and lockfile. Add `rustix`, `globset` and `blake3` under `local`.
- [x] **Change** — publish a closed find, literal grep and read catalog. Bind scoped file handles, source revisions, byte limits, evidence spans, completeness and continuation. Keep journal files outside the checkout.
- [x] **Unit** — force a symlink swap, alias, denied subtree, changed hit, oversized line, missing confinement primitive and cancelled walk. Reject malformed or unauthorized requests before exposing bytes.
- [x] **Live** — run the question on a temporary Git tree with shuffled paths. Locate both the rejection and its test. Change the file after grep and require a stale-hit result. Swap in a [protocol fake](../../packages/kaji-runtime/src/actions/workspace_tests.rs) with different contents and no controller root. [Interrupt a scan and a read](../../packages/kaji-runtime/src/actions/dispatch/tests.rs) and verify that only delivered handles survive reopening. This is offline evidence.
- [x] **Performance** — run the [main grep/read trace](examples/harness/src/inspect.rs) against the same known file first. Fail above two logical operations on that trace, any read beyond the configured scan budget or any sentinel byte in returned evidence. Account for physical I/O separately.

## A5 — Stream a complete scripted conversation

- [x] **Depends on** A2. Use fake workspace data and the memory journal so this work can proceed before A3 or A4.
- [x] **Files** — `rt/src/{context,model,driver}/`, `rt/src/driver/streaming_tests.rs`, runtime manifest and lockfile if needed. Share the same optional `serde_json` entry as A3. Whichever lands first introduces it.
- [x] **Change** — freeze one bounded request, reserve an attempt, assemble normalized frames, validate the entire terminal, dispatch accepted calls and project results into the next request. Add steering at safe boundaries, queued follow-ups and a separate stop signal.
- [x] **Unit** — port [assembler cases](examples/providers/src/lib.rs). Split every byte boundary, corrupt one sibling call, interrupt after argument completion, overflow the prompt, revoke evidence and duplicate a terminal. Require no premature call, missing tool result or retry of an uncertain send.
- [x] **Live** — feed the [dependent-read question](complete-loop.md#a-question-that-exposes-the-difference) as recorded frames through the owner. Observe previews before finish and a committed citation after the second tool result. Repeat with steering before reservation, then stop while output is backpressured.
- [x] **Performance** — measure the main direct trace first. Fail above three scripted sends or two logical reads for the fixed uninterrupted trace. Measure rendered request bytes including schemas separately. Fail above the configured input allowance or if the unrelated sentinel reaches any request.

## A6 — Execute a checked Rust block through the same dispatcher

Use the [A6 language and VM contract](guest-release-a.md). Its mixed grep, join and collector case must compile through one production entry point.

- [x] **Depends on** A3, A4 and A5. Use the scripted route. No live model required.
- [x] **Files** — `rt/src/guest/`, `rt/src/actions/mod.rs`, `rt/src/driver/owner.rs`, `rt/src/journal/sqlite.rs`, `rt/src/guest/resume_tests.rs`, runtime manifest and lockfile. Add `guest` with `syn` 2 and `proc-macro2`.
- [x] **Change** — lower supported Rust blocks to one verified image. Support typed locals, bounded collection iteration, branching, error propagation, dependent awaits and a bounded pair of independent reads. Persist the program counter, live values, child IDs and credits. Reject unsupported constructs with source spans. Use the [recursive frontend](guest-frontend.md) and [unified VM](unified-vm.md) as references.
- [x] **Unit** — prove bad types and denied capabilities cause zero calls. Exhaust fuel, attempt an invalid move, revoke a grant after suspension, corrupt a frame and reverse join completion order. Require deterministic results and bounded diagnostics.
- [x] **Live** — run the same question directly and through `fabric_exec` on disk. Kill after the grep receipt. Resume only the missing read. Repeat with a loop and a pair of independent reads, killing after either child settles. Verify evidence parity and one charged receipt per child. A fixed two-operation checker cannot pass this gate.
- [x] **Performance** — compare with the [main checked trace](complete-loop.md#run-the-experiment). Fail above two scripted sends or two logical actions for the dependent pair, more than two concurrent reads for the pair, or any reset of consumed credits on resume.

## A7 — Qualify a single HTTPS adapter

- [x] **Depends on** A5. Use the memory writer and fake workspace. The adapter must have no dependency on the guest feature.
- [x] **Files** — `rt/src/model/{mod,deepseek}.rs`, `rt/src/composition.rs`, `rt/src/model/deepseek_tests.rs`, runtime manifest and lockfile. Add `deepseek` with `reqwest` and `futures-util`.
- [x] **Change** — bind one approved origin, account reference, model revision and tool-capable [DeepSeek profile](deepseek-provider.md). Keep credential resolution in the trusted host. Start with an explicitly non-thinking tool profile whose continuation can survive restart. Block incompatible profiles during preflight. Decode byte chunks into the A5 contract.
- [ ] **Unit** — replay [reviewed captures](deepseek-provider.md#replay-a-reviewed-sse-response-offline) and synthetic SSE with split UTF-8, multiple events per chunk, usage alongside the terminal choice, a separate generic usage-tail case, missing terminal, auth failure and disconnect after send. Reject a redirected request, unsupported continuation or revoked binding. Scan logs and public events for a synthetic credential sentinel.
- [x] **Live** — on an approved synthetic project, stream one bounded tool request. Match provider IDs, arguments, usage or explicit unknowns and terminal reason. Stop a second stream. Verify the adapter makes no replacement request, including after reconnect. [Verified on the Zro route](PROGRESS.md#model-authored-zro-evaluation). Native DeepSeek remains unqualified.
- [x] **Performance** — measure time from the first complete text frame to its preview on the main assembler. Wrap the same frames as SSE and measure the new decoder at the same cadence, from completion of the first text record. Fail if added p95 processing delay exceeds 50 ms or any reservation produces more than one HTTP submission. Report live latency and cost separately.

## A8 — Ship the opt-in client surface for review

- [ ] **Depends on** A3–A7. Keep the root default empty here.
- [x] **Files** — `rt/src/{lib.rs,session/,composition.rs}`, `rt/tests/client.rs`, `apps/cli/src/{main.rs,inspect.rs,render/}`, `apps/cli/tests/inspect.rs`, CLI manifest and root lockfile. Add the CLI `inspect` feature forwarding both runtime capabilities and CLI Tokio features.
- [x] **Change** — make [open, inspect, handle and shutdown](rust-architecture.md#public-rust-interface) usable through the library. Add `ask`, `session show` and `resume` to the CLI. Keep runtime construction, signal handling and terminal formatting in the binary. Provide a deterministic scripted profile for the integration suite.
- [x] **Unit** — drive the public API as an external crate. Compare terminal and JSON projections of the same committed history. Test a lagging viewer, expired cursor, duplicate submission, denied state directory, unsupported profile, lost receipt, missing credential and a second writer.
- [x] **Live** — use the built binary on the A1 Git tree in a terminal. Ask the opening question, interrupt during a known safe pause, inspect by ID from a fresh process and resume in JSON. Check both cited spans, unchanged checkout, preserved charge counts and exactly one final answer after the held turn resumes. Repeat with a completed session and require zero sends.
- [x] **Performance** — compare with main replay startup and the A3 recovery baseline. Fail if replay p95 exceeds main × 1.20 plus 2 ms, or if showing the same 1,000-event session takes over 500 ms p95. Fail on any provider connection from view-only mode.

## A9 — Qualify and enable inspect

Use the [qualification and rollback guide](qualification.md) for the clean build, installed artifact tests, evidence record and deployment limits. Replay remains the default. The [interactive candidate](../releases/inspect.md) runs with explicit opt-in. Keep A9 open pending operator review and the remaining qualification evidence.

- [ ] **Depends on** A8 and operator acceptance of the CLI and public library. Close the gates below before changing the default.
- [ ] **Files** — `.github/workflows/ci.yml`, `apps/cli/tests/inspect.rs`, `apps/cli/Cargo.toml`, `README.md` and release notes. Enable `inspect` by default after the candidate passes. Keep the replay-only build.
- [ ] **Change** — qualify one Linux build with a locked toolchain report, documented provider setup, recovery guidance, limitations and a default tool surface selected from paired results. Keep direct mode as the conservative tie-breaker. Both routes must pass.
- [x] **Unit** — run the matrix below on the candidate including [all crash boundaries](complete-loop.md#from-the-experiment-to-release-a). Rebuild from a clean checkout, verify replay-only dependency isolation, run migration rollback and restore a backup into a fresh state directory.
- [x] **Live** — repeat the opening question against an approved test repository with the real provider, once per mode. Verify both spans against the source and test, then interrupt and resume. Separately prove that a lost response remains unresolved. Attach a redacted trace with revision, call IDs, model-visible bytes, usage, latency and recovery decision. See the [Zro trace](../releases/measurements/de50059-zro.jsonl).
- [ ] **Performance** — baseline A8 with `--features inspect` on main. Run the same recorded independent, dependent and ambiguous questions in both modes. Fail above 10% p95 regression in time to first useful output for either mode, any incorrect required citation, policy leak, duplicate charge submission or budget overrun. Compare live cost only after correctness parity.

### Candidate checks

Run each package profile separately. A workspace-wide all-features build can mask a missing dependency in an isolated feature. Use a populated Cargo cache for offline tests. Keep the live run separate from ordinary CI and require no provider keys in CI.

```sh
set -eu
forge fmt --all --check
forge clippy --workspace --all-targets --all-features --locked -- -D warnings
forge test --no-llvm-fallback --workspace --locked --offline
forge test --no-llvm-fallback --locked --offline -p kaji --no-default-features
forge test --no-llvm-fallback --locked --offline -p kaji-runtime --no-default-features
for profile in local guest deepseek guest,deepseek; do
  forge test --no-llvm-fallback --locked --offline -p kaji-runtime --no-default-features --features "$profile"
done
forge test --no-llvm-fallback --locked --offline -p kaji --features inspect
forge tree --locked --offline -p kaji -e normal,build
bash docs/planning/examples/regressions.sh
```

Inspect the last dependency tree for any newly reachable runtime, transport, SQLite or guest parser edge. Serde derives already depend on a syntax parser. Check the specific dependency path as described in the [Cargo experiment](rust-architecture.md#what-the-dependency-experiment-established).

On pushes and pull requests, [CI](../../.github/workflows/ci.yml) checks
the default replay build rejects `ask`. It limits stripped Linux x86-64
release binaries to 576 KiB for replay and 14 MiB for inspect. These
limits allow growth over the local `9a1495b` measurements of 481,392
and 12,561,824 bytes. Investigate dependency and code changes before
raising either limit. The shipped binaries are left intact.

Run the same three scripted questions in both modes against a trusted
Linux inspect binary with
`python3 -B docs/planning/examples/evals/inspect_latency.py --verify target/release/kaji`.
This checks answers, citation ranges, charges and fixture integrity once
per case. Timing comparisons remain a separate manual run.

### Ship decision and rollback

Ship only with evidence for **all six** [delivery outcomes](delivery.md#first-milestone--ask-a-repository-question), both renderers, both modes, an opt-in real inference run and a durable restart. A scripted pass alone leaves A9 open. If the route, VM or recovery matrix fails, keep the candidate opt-in and the existing replay build available. Disable new admissions before rolling back. Preserve the state directory, receipts and unknown attempts. Use a compatible reader or recover from a verified backup into a new directory. Never reopen an old snapshot as authority to resend unsettled work.
