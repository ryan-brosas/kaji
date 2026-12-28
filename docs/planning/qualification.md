# Release A qualification and rollback

[Change sequence](release-a.md) · [Evidence rules](release-a.md#evidence-rules) · [Paired evals](evals.md) · [Supply chain](upstream.md#cargo-and-development-tools)

A successful A9 run delivers one privately testable Linux x86-64 CLI and an embeddable library in the same source revision. The library stays a path dependency. Keep `publish = false`. Shipping a public package, signing releases, enrolling workers and running paid inference remain separate actions.

## Establish the replay control

The following check works on the current checkout. It uses committed inputs, a new build directory and the existing dependency cache. It ignores uncommitted edits. Run it with Bash from a clean repository root on Linux. The explicit host and target directory keep user Cargo defaults from redirecting the artifact. For a revision that predates the workspace move, use the procedure in that revision.

```bash
set -euo pipefail
revision=$(git rev-parse HEAD)
mkdir -p target
out=$(mktemp -d "$PWD/target/replay-qualification-XXXXXX")
git archive "$revision" Cargo.toml Cargo.lock rust-toolchain.toml apps packages tests examples | tar -x -C "$out"
(
  cd "$out"
  forge doctor
  rustc -vV
  host=$(rustc -vV | sed -n 's/^host: //p')
  test -n "$host"
  forge build --no-llvm-fallback --release --locked --offline -p kaji --no-default-features \
    --target "$host" --target-dir "$out/target"
  forge tree --locked --offline -p kaji --target "$host" --no-default-features -e normal,build \
    --prefix none --format '{p}' | sed 's/ (\*)$//' | sort -u >packages.txt
  wc -l packages.txt
  bin="$out/target/$host/release/kaji"
  "$bin" --version
  "$bin" run examples/members.json Cargo.toml >actual
  printf 'members = ["apps/cli", "packages/kaji-runtime"]\n' | cmp - actual
  code=0
  "$bin" --help extra >stdout 2>stderr || code=$?
  test "$code" = 2
  code=0
  "$bin" run Cargo.toml Cargo.toml >stdout 2>stderr || code=$?
  test "$code" = 1
  test ! -s stdout
  sha256sum "$bin"
)
```

At the planning baseline the optimized replay control built on `x86_64-unknown-linux-gnu` with rustc 1.101.0. The tree contained 13 unique package identities. The CLI and runtime reported 0.1.0, the manifest replay matched byte-for-byte and the two failures exited 2 and 1. The checksum identifies one build. Reproducible binary output across hosts requires a separate comparison.

## Candidate ownership

| File or boundary | Change required for A9 | Release evidence |
|---|---|---|
| `.github/workflows/ci.yml` | Keep workspace format, lint and locked tests, isolated [feature checks](release-a.md#candidate-checks) and clean Linux release builds | Commands, exact compiler and target, native tools, lock digest, [selected package inventory](upstream.md#selected-linux-builds), shared libraries and outcome by profile |
| `tests/fixtures/inspect/` and `apps/cli/tests/inspect.rs` | Reuse A1's corpus. Drive the installed binary as a child with scripted input and a private state directory | Exit status, stdout schema, stderr, evidence ranges, tool counts and final workspace digest |
| `Cargo.toml` and `Cargo.lock` | Review resolved features and licenses. Switch the default to `inspect` only after the opt-in candidate qualifies | Candidate builds with and without the feature. Replay tree diff excludes the async runtime, SQLite, guest dependency and TLS |
| `README.md` and `docs/releases/inspect.md` | Document install, supported Linux environment, explicit profile, credential source, disclosure, signal behavior, inspect, resume, limitations and downgrade | Follow the instructions from a fresh home. Record every external prerequisite |
| Release artifact | Assemble a versioned directory containing `bin/kaji`, instructions, applicable notices, version manifest and checksums | Extract into an empty location. Run with a clean environment and no source tree on PATH. Verify checksums and required shared libraries |

Cache dependencies by target, compiler and lockfile. Populate the cache with explicit locked fetches for the root and independent experiment manifests before testing offline. Never restore one job's writable cache into a different trust domain. Test the baseline and candidate from separate directories. A successful Cargo `--offline` invocation only constrains Cargo. Deny external egress separately for scripted tests, preserving local fixture endpoints. A missing network control leaves that isolation check open.

Build the opt-in candidate with `forge build --no-llvm-fallback --locked --offline --release -p kaji --features inspect`. Record `forge --version`, `forge doctor`, the compiler version and the lockfile digest for the candidate. Use a separate target directory for replay to prevent copying the last binary over the intended artifact. Run the saved binary outside the repository in an operator-owned, disposable fixture. The interactive artifact must function without the Rust toolchain, Node, Bun, Python, an MCP server or a background daemon. Python remains a dependency of the planning suite.

## A8 to A9 handoff

The opt-in client runs in a fixture repository containing a known source branch, covering test, distractor and withheld marker. Use a scripted test profile configured by the trusted test harness. An arbitrary checkout cannot install a profile or approve outbound traffic. Use an explicit live profile only in a separately approved qualification run.

| Scenario | Surface and expected result |
|---|---|
| First use | `kaji ask --mode direct "Where does this CLI reject extra arguments, and which test covers it?"` emits a session ID, progress and two correct source spans. A missing live credential fails before send, without falling back |
| Headless parity | Repeat with `--json` and the same recorded inputs. Parse each stdout line independently. Normalize only IDs and time. Check ordered committed facts, evidence and exit code. Draft frequency can differ |
| Guest equivalence | Select `--mode guest`. Compare evidence, completeness, grants and charged child operations. Include the [mixed program](guest-release-a.md#one-a6-acceptance-case). A different number of model calls is allowed |
| Interrupt and reconnect | Stop after a committed grep. `kaji session show <id> --json` makes no requests. `kaji resume <id>` continues the same turn using the original evidence and a fresh cancellation scope. A second resume of a finished answer spends nothing |
| Lost response | End the transport after a reservation without proof of completion. Restart shows uncertainty, returns exit 3 on attempted continuation and produces zero replacement sends |
| Invalid input and pressure | Test a malformed sibling, a denied file, an expired cursor, a full preview queue, a stalled writer and a changed source. Require typed outcomes, no partial batch dispatch, no unbounded buffering and no uncited replacement text |

Use the [admission test](session-admission.md#offline-evidence), [stream test](read-path.md#stream-boundary) and [VM filter](guest-release-a.md#evidence-and-expansion) to localize failures. The integrated candidate must also repeat the [commit interruption matrix](local-recovery.md#run-the-restart-experiment) with real child exits and two competing CLI processes. A passing mock, parser check or in-process race cannot substitute for that run.

## Decide with evidence

For each invocation retain a redacted record with build ID, target, case, fixture revision, repetition, route revision, mode, admission and outcome, expected and observed citation ranges, operation and submission counts, input bytes, token usage or unknown, time to first useful output, total time, maximum resident memory and recovery result. Correlate each attempt, parent call and child operation using scoped IDs. Keep raw prompts, secrets, private model fields and unrestricted paths out of shared evidence. Report skipped and failed cases alongside passes.

- Measure first useful output from accepted input to a validated source hit or committed answer. Exclude startup banners, draft prose and keep-alives. Compare matching workloads and apply the [A9 budget](release-a.md#a9--qualify-and-enable-inspect). Investigate failures before revising a proposed limit.
- Run `python3 -B docs/planning/examples/evals/score.py` on the bundled synthetic pairs as a scorer sanity check. It should block the sample even though both sides pass five of six cases. The candidate loses `workflow/2` and exceeds its write limit. That score is evidence about the grader only.
- Keep the live gate open until an operator-authorized run uses a synthetic test repository, a confirmed endpoint and account, a hard budget, a supported non-thinking model revision and the exact binary under review. Check actual terminal usage, cancellation and restart. A silent fallback, an unexpected send, an unsupported continuation or a private marker in a request blocks promotion.
- Run the final default build through the same offline gates, compare its effective features and verify the qualified live artifact still matches. If binary or effective inputs differ, repeat affected qualification. Record the selected default, reviewer, deviations and original evidence. No green status for unrun checks.

### Repeat the paired timing check

After both builds finish, stop other work on the host. Use the same explicit target, locked toolchain, features and local disk. Run the [Linux measurement harness](examples/evals/inspect_latency.py) from the checkout with two trusted absolute executable paths. Select a CPU available to both processes and keep that choice constant. The following command uses the CPU chosen for the Cloud rehearsal.

```bash
taskset -c 3 python3 -B docs/planning/examples/evals/inspect_latency.py \
  "$baseline" "$candidate" >paired.jsonl
```

For a fresh hosted Linux runner use `gh workflow run ci.yml --ref main`. The manual run adds a separate `inspect-latency` job. It builds the frozen A8 revision and the selected candidate into separate directories on the same host and disables networking during measurement. Expand the Raw measurements group in the job log for all 12 JSON lines, including on timing failures. Save them with the build revisions before logs expire. Normal pushes and pull requests keep timing off the correctness path.

Each fresh process gets the scripted profile and a new state directory. The harness alternates the build order within each pair, warms both five times and records 30 pairs for each question and mode. Build 0 is the baseline. Build 1 is the candidate. The measurements start when the parent reads the accepted event and end at the first validated source or process exit. Citation validation happens after timing. Inspect the raw samples, executable hashes, usage, sizes, operation counts and `wait4` peak resident memory. The latter can include Python's pre-exec memory. Do not use it to claim a change in binary memory use. The harness checks scripted text, settlement IDs, source positions, citations, attempt reservations and guest lane charges after timing. Use the restart tests to verify physical dispatch counts. Any individual p95 over 110% of its control fails the comparison. A repeat with the same executable on both sides helps diagnose host variance. Keep all failed measurements. Neither a repeat nor a control run overrides a failed gate.

## Roll back without losing history

1. Stop admitting new interactive commands and drain or record outstanding effects. Preserve observed usage and the project directory. Capture the session and build identifiers.
2. Restore the preceding binary only if it can read the current schema and image version. Otherwise keep the matching inspector available and use the replay-only binary for unrelated work.
3. Restore a verified backup into a separate directory for diagnosis. Compare the last committed prefix and reconcile any external attempts newer than the backup. Never run both writers or rewind billing evidence.
4. Repeat the failing case and a clean restart before permitting new admissions. Keep the feature opt-in if a live route, a release artifact or data recovery remains unqualified.
