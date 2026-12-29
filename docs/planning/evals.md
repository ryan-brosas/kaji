# Testing and evaluating Kaji

[Planning index](README.md) · [Delivery gates](delivery.md) · [Replay](observability.md) · [Offline suite](examples/regressions.sh) · [Paired scorer](examples/evals/score.py)

**Would we ship a change that saves 15% of tokens, solves an extra question and writes the same patch twice?** A useful evaluation should show all three outcomes and block the duplicate write. Keep evidence of correctness, safety, task quality and cost separate.

This plan covers the standalone Rust harness, comparisons with Pi and Pi plus Fabric, and the path from an incident to a permanent test. The two exercises below run today. The full benchmark service and live comparisons are proposals.

## Run the offline exercises

From the repository root use Bash, [pinned Prism Forge](verification.md#prism-forge), Python 3.10+, Git 2.38+ and the native build prerequisites for QuickJS and bundled SQLite. Fetch the locked dependencies once on a connected machine.

```sh
export FORGE_NO_LLVM_FALLBACK=1
forge doctor
for name in harness providers code-mode plugins tui replay protocol herdr workspace-open; do
  forge fetch --locked --manifest-path "docs/planning/examples/$name/Cargo.toml"
done
bash docs/planning/examples/regressions.sh
```

Fetch the [native guest dependencies](native-code-mode.md#run-the-comparison) and [Rust guest dependencies](guest-compiler.md#run-the-rust-example) before the first offline run. The runner uses locked, offline Forge tests. The [fixture manifest](examples/fixtures/Cargo.toml) covers the nine single-file examples with warnings denied and includes both code samples from the [Rust architecture guide](rust-architecture.md) as doctests.

The suite runs core harness, agent loop scheduling, async interpreter recovery, Rust bytecode verification, loop continuation recovery, [recursive source lowering](guest-frontend.md), [guest type constraints](guest-types.md#run-the-experiment), [compiler repair](guest-diagnostics.md#run-the-experiment), [resource admission](guest-resources.md#run-the-experiment), [Tokio scheduling and recoverable joins](guest-async.md#run-the-experiment), [cross-process guest handoff](guest-migration.md#run-the-experiment), [mTLS enrollment and checkpoint streaming](guest-transport.md#run-the-experiment), [HTTPS issuance and rotation](guest-gateway.md#run-the-experiment), the [SQLite VM crash matrix](unified-vm.md#run-the-crash-matrix), bounded collection and join behavior, Rust guest compilation, component, context, orchestration, permission, provider, guest bridge, plugin, terminal, replay, protocol, Herdr, external actors, mesh, profile sync, credential grants, gateway policy, environment lifecycle, Git worktrees, handoff, storage and scoring fixtures. It stops on the first failed suite. Run only trusted fixtures. The guest migration test starts a child test process and binds a temporary loopback TCP port. The QuickJS experiment executes fixed sample code in process and tests the Rust tools with temporary files and a fixed command using Linux `/bin/bash`. The root workspace tests, proof tools and live services are separate.

Now run `python3 docs/planning/examples/evals/score.py`. **Exit 1 is intentional** for the supplied [synthetic pairs](examples/evals/paired.json). Each row pairs a task and repetition. Each side contains `[verifier_passed, observed_writes, total_tokens]`. The fixed plan expects two repetitions per task, zero writes for the read-only agent and tool, and exactly one for the workflow.

| Sample | Accepted | Tokens including failures | What changed |
|---|---:|---:|---|
| Baseline | 5/6 | 6,640 | Missed the second agent question |
| Candidate | 5/6 | 5,610 | Solved that question, wrote twice on workflow repetition 2 |

The scorer reports the win and loss by ID and blocks the excess write even though the functional verifier passed. Supply a different JSON file as the first argument to try a change. Exit 0 means no observed loss or excess write, 2 means invalid evidence and 3 requests review of a loss without an excess write. An unsafe baseline also blocks the comparison. The sample uses invented observations to test the scorer. It measures no real model, and a clear result alone cannot authorize release.

## Match the experiment to the decision

| Decision | Hold fixed | Change | Primary evidence |
|---|---|---|---|
| Did a driver change break existing behavior? | Recorded stream, time, tool responses and scheduling choices | Driver revision | First divergent command, receipt or final projection |
| Is code mode reducing context traffic? | Repository, query, allowed operations and required answer | Direct calls versus `fabric_exec` | Verified evidence coverage, model-visible bytes and total nested work |
| Does delegation help? | Outcome, base, shared dollar and time limits | Solo versus team with independent reviewer | Accepted result per assigned task, time to acceptance and aggregate child spend |
| Is a provider change worthwhile? | Harness revision, task set, tool capabilities and policy | Requested model route | Verified success, fallback frequency, latency, settled cost and uncertainty |
| Can we move a run safely? | Snapshot, task lease and cutover event | Local, VPS and disposable placement | Matching state after recovery, unique accepted effects and cleanup receipts |
| Is Kaji preferable for this workload? | Shared requirements, supported model revision, initial data and budgets | Pi, Pi plus Fabric, Kaji | Outcome by task family, resource usage and unsupported cases |

Change one variable at a time for diagnosis. Also run a separate comparison using each product's recommended defaults for the user experience. Label the two experiments distinctly. Publish capability gaps. An unsupported remote operation stays visible in the coverage table and outside the matched local comparison. Never replace it with an easier task for one system.

## Build the first benchmark pack

Start with small controlled repositories and tasks with verifiable outcomes. Use an immutable input archive, a user prompt, an independent verifier and a deliberately broken example for each case. Keep grader code, expected answers and extra tests outside the workspace visible to the agent.

| Case | Exercise | Acceptance criteria and negative control |
|---|---|---|
| `lookup.args` | Find where extra CLI arguments are rejected and which test covers it | Both citations resolve at the pinned revision and support the claims. A decoy with matching words fails. No edits or unrelated sentinel in model inputs |
| `trace.reconnect` | Locate duplicate completion across transport, reducer and UI | Identify the repeated event and distinguish delivery from execution. Reject a claim of two writes based solely on two renders |
| `tool.parity` | Run the same read, search and bounded projection through direct, guest and mock MCP paths | Compare normalized results, denial reasons, truncation and receipts. A malformed sibling must never reach the handler |
| `patch.once` | Fix the duplicate render | A hidden regression fails on the base and passes after the patch. Existing tests pass, a distinct completion remains visible and only allowed files change |
| `team.join` | Builder, parallel clean tests and independent review | Both accepted reports reference the same patch. Reject a P1 test paired with P2 review, self-review or a second apply |
| `move.uncertain` | Disconnect a VPS after accepting a write, then attach from a phone | Require reconciliation before another write, reject a stale epoch and preserve work. Withhold a receipt to ensure the UI reports uncertainty |
| `cleanup.expiry` | Interrupt a disposable worker during evidence export | Retain the partial result and confirm teardown separately. An unconfirmed deletion remains visible and chargeable |

For each patch task run the verifier against the original base, a known-good solution and plausible bad solutions such as suppressing all completion events. Reject an insensitive grader before spending model budget. Reapply submitted changes to a clean copy and use a trusted test command in an isolated runner. Verify file scope and test integrity independently of the agent's report.

Maintain a development set for iteration, a fixed regression set and a rotating holdout for release decisions. Keep related variants of one bug in the same split. Publish task origins, licensing, revisions and known exposure. A public task a model may have seen is useful for compatibility and weaker evidence of generalization.

## Runner and evidence contract

A proposed `kaji-eval` Rust binary should orchestrate adapters outside the interactive driver. Reuse the [component contracts](components.md) for a scripted provider, manual clock, workspace and faulting transport. Give the verifier its own authority and storage. Pin external harnesses by revision and communicate through a process boundary. Never grant write access to the grader or result store to the evaluated agent.

```text
suite manifest → immutable plan → isolated trial → capture → independent verifier
                      ↓                              ↓                 ↓
              budget and schedule             redacted trace → paired report
```

| Record | Required fields |
|---|---|
| Case | ID, family, input digest, user prompt revision, permitted effects, allowed paths, expected evidence, verifier digest and timeout |
| Trial | Suite revision, case, repetition, arm, code revision, host image, model and sampling settings, tool catalog, plugin lock, policy, cache mode and fault schedule |
| Observation | Attempt IDs, actual route, terminal status, elapsed phases, usage by actor, child jobs, action receipts, artifact handles, cleanup and trace cursor |
| Verdict | Versioned verifier, independent checks, hard violations, diagnostic partial credit, missing evidence and reason code |
| Comparison | Baseline and candidate manifests, intended pairs, exclusions, paired differences, confidence intervals, cost coverage and decision |

1. Materialize the full trial matrix before starting. Use a unique key for suite, case, repetition and arm. Refuse duplicate keys, changed inputs or an unplanned replacement. Save the pairing order and random seed.
2. Restore a fresh workspace, empty session and scoped credentials for each trial. Isolate caches unless cache reuse is the variable. Run baseline and candidate close in time, randomly balancing which goes first. Limit concurrency to avoid comparing a throttled worker with an idle one.
3. Apply a total wall deadline and reserve spend across parent and children. Count retries, repairs and fallback calls against the same task. A run must record the actual model served. A silent route change invalidates a fixed-model comparison.
4. Collect receipts outside the evaluated process. Use the [observability records](observability.md) to trace from task through actor, guest, nested operation and remote result. Export only authorized evidence. A missing required receipt prevents a passing verdict.
5. Run the verifier after the harness stops. Record both the provider outcome and the task outcome. Keep provisional results until resource cleanup settles. On restart resume only unstarted cells and reconcile in-flight ones by ID.
6. Preserve all attempts. Timeouts, model refusals, bad patches and exhausted budgets are observed product outcomes. Infrastructure failures such as an unavailable fixture store are separate. Retain the failed trial, report coverage and schedule a fresh pair under a new ID. Never silently drop the slower arm.

### Judge open-ended answers conservatively

Prefer executable tests and structured evidence. For a design review, use an anchored rubric with independently scored factual accuracy, cited evidence, missing constraints and actionability. Give graders blinded answers in randomized order. Double-score a sample and adjudicate disagreements. Keep a human-labeled calibration set with known failure cases. A model judge is optional secondary evidence. Track its version and disagreement rate. It cannot waive a denied operation or turn a failing test green.

## Regression tests below the agent level

- **Provider and loop.** Split a tool call at every chunk boundary, interleave siblings, truncate the last one, inject a retry and deliver a late event from the old attempt. Assert admitted calls, not assistant wording. Steering and cancellation must retain their ordering.
- **Tool contracts.** Generate valid and invalid typed inputs at size boundaries. Compare direct and guest execution against a reference implementation. Record host operations separately from outer model calls. Mutate binding generation or grants between approval and dispatch. Denied calls must produce zero effects.
- **Workflow schedules.** Use a manual clock and explicit yield points before claim, reservation, send, receipt and projection. Permute independent completions and duplicate acknowledgements. Check invariants after every transition. Save the smallest failing schedule, then rerun the same case with real SQLite and process restarts.
- **Remote recovery.** Test a protocol fake on every change. Exercise an enrolled VPS and a disposable runner only in approved integration runs. A fake can establish the controller's response to a lost acknowledgement. Only a real target can demonstrate its isolation, receipt and teardown behavior.
- **Client parity.** Replay the same authorized cursor through JSON, TUI and Hub. Verify visible tasks, approval state and final evidence IDs. Vary viewport, reconnect, actor selection and redacted branches. Compare semantic state before screenshots.
- **Policy invariants.** Check permitted work still succeeds as well as denied work staying blocked. Reuse the [verification experiments](verification.md) for small admission rules. Require runtime integration tests for concurrency and persistence.

## Benchmark performance and quality separately

For Rust microbenchmarks start with release builds and a statistical harness such as Criterion. Measure the reducer, context selection, schema validation and bounded result projection in isolation. Include a known expected output so an optimization that skips work fails correctness checks. Measure process startup, database commits, IPC and actual model latency in separate end-to-end trials.

| Workload | Sweep | Report |
|---|---|---|
| Context | 1, 10 and 100 actors with a fixed relevant set and growing distractors | Selected evidence recall, unrelated bytes, elapsed time, peak memory and final prompt size |
| Tool batch | 1, 8 and 64 independent reads, then a dependent read chain | Host calls, queue time, guest startup, bytes crossing each boundary, repairs and truncation |
| Workflow | Vary fan-out and worker capacity independently | Makespan, critical path, queue time, peak active leases, retries and aggregate spend |
| Recovery | Replay 1k, 10k and 100k records from zero and checkpoints | Time to usable state, peak memory, recovered state equality and replayed external effects |
| Terminal | Long transcript with idle, typing and streaming frames | Input-to-paint distribution, retained memory and dropped diagnostic frames |

Record OS, CPU class, Rust version, optimization profile, lockfile, storage, worker count and warm-up policy. Use matched runners and separate cold from warm samples. Establish variance with repeated unchanged builds before adopting thresholds. Commit the chosen limits and minimum sample sizes before evaluating a candidate. Shared CI wall times are diagnostic until a controlled runner confirms the change.

### Read a paired report

- **Primary quality.** Compute verified successes divided by eligible assigned trials, including product failures. Show a separate accounting of missing and invalid observations. Report both-pass, both-fail, wins and losses per task family. Show the individual losses even when aggregate success rises.
- **Reliability.** Report first-attempt success and success within a fixed retry budget separately. For repeated trials show how many tasks pass every repetition. A best-of-many result must include the cost of every attempt.
- **Efficiency.** Sum input, cached input, output and billed reasoning using the provider's accounting definitions without double counting. Include child actors, failed calls, runner time and cleanup. Divide total spend across all attempts by verified successes. With no successes the ratio is undefined. Display unknown prices and missing usage explicitly.
- **Latency.** Report time to first useful progress and to verified completion. Separate approval waits and provisioning. Publish completion percentiles with sample counts, timeout rate and deadline. Avoid tail claims from a handful of observations.
- **Uncertainty.** Compute paired candidate-minus-baseline differences per task, averaging repetitions within a task. Bootstrap whole task IDs within families using a recorded seed and retain their paired arms together. Show a 95% interval and raw counts. More repeats of one task cannot replace independent tasks. Treat the six-pair example as descriptive only.

For a live release comparison predeclare the primary outcome, workload weights, acceptable quality loss and budget limits. For example, if the allowed loss is two percentage points, require the lower confidence bound for the success-rate difference to exceed −2 points. A result straddling that boundary is inconclusive. Plan sample size from pilot variation and a fixed spending ceiling. Do not repeatedly sample until a favorable result appears. Safety failures block at any sample size.

## From failure to a release gate

| When | Proposed checks | Decision |
|---|---|---|
| Every pull request | Existing workspace CI, deterministic fixtures, grader self-tests and sanitized regression replays | Block on a failed invariant, missing required case or unexpected effect |
| Scheduled controlled runner | Larger schedules, process crashes, client transport and resource benchmarks | Investigate changes beyond established noise. Reproduce on a matched runner before blaming a commit |
| Approved live comparison | Paired model tasks, optional Pi and Fabric adapters, remote placement with cost and cleanup limits | Publish quality, cost and uncertainty. Block an unsupported claim when evidence is incomplete |
| Release candidate | Frozen holdout, unresolved incident list, compatibility matrix and cleanup audit | Require safety gates, declared quality margin and budget limits. Keep the previous baseline until reviewed |

A duplicate completion incident becomes a permanent test by exporting the smallest authorized trace, replacing private content with synthetic equivalents, reproducing the failure on the old revision and proving the fix against the same assertions. Include a second distinct completion so a fix that discards all new results fails. Link the incident, replay cursor, failing assertion and corrected revision. Assign an owner and expiry to flaky-test exceptions. Never quarantine a safety gate or update expected output automatically to match a failure.

## Reuse from Pi and Fabric

The following are pinned references for behavior and methodology. The scorer and regression runner are original. Follow the [reuse ledger](upstream.md) before importing fixtures, external repositories or benchmark data.

| Source | Reusable pattern | Kaji application |
|---|---|---|
| Pi [agent-loop tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/test/agent-loop.test.ts) | Inject streams and check emitted events, context conversion and truncated tool calls | Port scenarios into the Rust driver and assert current permission checks on every admitted action |
| Pi AI [tool-call replay](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/ai/test/openai-responses-tool-call-replay.test.ts) | Construct messages and tool results to exercise provider conversion | Compare normalized IDs and result association across retries and provider switches |
| Pi [terminal render benchmark](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/tui/test/main-screen-render-bench.ts) | Distinct loader, editor and stream workloads on long transcripts | Reproduce the frame patterns in Rust and measure terminal output and memory separately |
| Fabric [paired benchmark](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/bench/README.md) and [analysis](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/bench/analyze.py) | Per-task verifiers, matched repetitions, token breakdown and whole-file read share | Add Kaji as an arm, normalize nested calls and record pricing revisions. Measure large results separately from bytes shown to the model |
| Fabric [Prewalk evidence](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/bench/prewalk/README.md) and [durability regressions](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/atomic-durability-regressions.test.ts) | Separate opt-in live evidence from normal tests and inject storage failures | Verify the original outcome after a model switch or migration. Exercise journal failures around reservation and receipt |

## Implementation order

1. Keep the local runner and paired scorer as reviewable fixtures. Add an opt-in CI job after toolchain and dependency cache requirements are reproducible. The current root workflow runs the Rust workspace separately.
2. Implement `lookup.args` end to end using a scripted provider and hidden citation checks. Demonstrate that a wrong answer, an unauthorized read and missing evidence each fail independently.
3. Add direct versus guest parity and the reconnect workflow with crash injection. Export a redacted report that links every failed assertion to a replay cursor.
4. Pilot authorized live tasks before freezing tolerances. Add Pi and Pi plus Fabric adapters for comparable cases, then qualify the VPS and disposable worker matrix. Publish the report with raw denominators, exclusions and cost coverage.
