# Planning progress

[Backlog](BACKLOG.md) · [Architecture decisions](DECISIONS.md) · [Delivery sequence](release-a.md)

**Planning checkpoint.** The first assignable change is [A1](release-a.md#a1--freeze-replay-and-client-contracts). Check the working tree and remote revision before starting. Production implementation requires a separate request.

## Implementation readiness

**Ready to start A1. Release A still requires implementation and qualification.** The production CLI runs bounded offline replay. All nine units have a dependency boundary, proposed files, observable cases and failure thresholds. [The release checklist](release-a.md) tracks product completion. [The backlog](BACKLOG.md) tracks the maturity of the plan.

1. **First implementation task.** Record the current CLI outputs, including the exact workspace members line, failure statuses and empty stdout on a rejected program. Add the tiny repository fixture, frozen v1 records and external compile tests for typed commands, revisions and cursors. Keep the existing `agent::run`, `fabric::Program` and CLI behaviors unchanged. Stop A1 at an additive contract behind `local`.
2. **Critical path.** Add A2's in-memory owner before parallelizing A3 disk recovery, A4 confined workspace reads and A5 streaming. A7 can start after A5 independently of A6. A6 requires A3–A5. Integrate via A8, then run A9. Rebase shared manifests and the lockfile between landings. The [roadmap](ROADMAP.md#release-dependencies) contains the independent gates for B–F.
3. **Reversible decisions.** Module layout, compiled factory selections, queue sizes, performance limits and default tool presentation can change before release with isolated checks. Keep the speculative backends and build accelerators optional. Profile changes apply to new sessions unless a migration is explicitly tested.
4. **High-cost decisions.** Command identity, event ordering, cursor scope, project fencing, evidence authority, charge accounting and image compatibility outlive a binary. Before committing a durable format, require versioned decode failures, stale-owner rejection, backup and restore, and a non-destructive reader. Preserve closed failures when a compatible continuation is unavailable.

| Risk still open | Owner and proof required |
|---|---|
| Lost external responses and live spend | A3/A7. The synthetic attempt stays blocked. Qualify a real non-thinking model revision, supported tool schemas, cancellation, actual send counts, costs and recovery under an approved budget |
| Hostile filesystems and disclosure | A4/A5. Reproduce denial on each target. Exercise changing aliases, mounts, special files, disclosure policy and revoked excerpts. Disable the affected capability on unsupported hosts |
| One compiler and durable join | A6. Pass [the mixed program](guest-release-a.md#one-a6-acceptance-case) through one production frontend. Restore after each lane settlement, verify counters and refuse stale image versions |
| Delivery across interfaces | A8. Compare JSON, terminal and Rust callers on identical history. Interrupt the integrated process, restore with a second process and prove no repeated effects |
| Build, performance and distribution | A9. Run [candidate qualification](qualification.md) on a clean target, measure the proposed budgets, audit the locked native closure and decide redistribution terms before external publication |

Keep each row open until its named proof exists. No live request, remote deployment, registry publication or production change was made in this planning phase.

## Coverage baseline

At `9ba3e15`, the [coverage audit](ROADMAP.md#coverage-audit) groups 56 planning guides and two skill fixtures by the product boundary they exercise. All 985 relative Markdown references resolved. The existing workspace passed formatting, Clippy with warnings denied and 10 tests. The isolated [regression suite](examples/regressions.sh) passed 203 Rust and 34 Python checks. The production workspace still exposes synchronous replay only.

## Admission and reconnect

After `afdd676`, the [session contract](session-admission.md) distinguishes an admission receipt, a revision guarding mutation and a cursor recording display progress. Seven [SQLite checks](examples/session_receipts_test.py) pass for lost acknowledgments, identity scope, races, fencing, reconnect and unresolved sends. Rustdoc verifies the handle signatures. These checks leave process-level lock enforcement and real billing transitions to A3 and A7.

## Filesystem and streaming

After `31f11e4`, the [read path](read-path.md) joins A4, A5 and A7. On Linux the three workspace tests distinguish OS resolution from the host link-count rule and demonstrate stale file identity. Five synthetic SSE tests exercise a plain answer, every split of a tool response and termination. The first decoder lost the 17-token usage value on a final choice. After accounting for both wire shapes, the same fixture retains 17 across all split points. Both experiment crates passed isolated formatting and Clippy checks. Neither test exercises a live account.

## Release A language

After `2c1648a`, the [A6 contract](guest-release-a.md) includes bounded loops and independent read pairs. The unified bytecode filter passed 43 cases, including frame recovery, ownership, diagnostics and resource checks. The new mixed acceptance program still needs a production compiler. The language guide now separates the mandatory subset from later compatibility work.

## Provenance and decision review

After `026d133`, the [reuse ledger](upstream.md#release-a-reuse-ledger) distinguishes planned imports from behavioral references. DSH's vendored Cordis versions disagree. Reconcile the source before copying. The existing GDP Wired fixture checked three laws and rejected its deliberate mutation. Bend independently returned `ALL PROOFS CHECK`. The two checks cover different inputs. The loop guide now rejects all siblings of an invalid A batch. SQLite remains the A reference.

## Qualification checkpoint

After `9bd27e4`, the [qualification procedure](qualification.md) records an opt-in build, binary-level acceptance suite and safe downgrade path. Two clean builds of the production replay sources at `026d133`, with the existing default and with default features disabled, reported the same 13 package identities and the same binary SHA-256 on this host, `8d23eeaafa2b9803b9ede481c093d8bed08741a8981615b05f6474ff44bef507`. The revised procedure pins the target triple and build directory. Two clean runs at `9bd27e4`, one with an inherited `CARGO_TARGET_DIR` override, produced `c2a4fe41594fb5db3a2a7eda568ed5a8251fd19a1238b8b80dc5835cdd305e69` and the same CLI outcomes. Compare hashes only under identical build settings. Neither pair establishes cross-host reproducibility.

The planning corpus contains 66 Markdown files including the two skill fixtures. All 1,199 local references resolved. Final local verification passed formatting, Clippy with warnings denied, 10 workspace tests and 252 planning checks (211 Rust and 41 Python) on Linux. The [synthetic scorer](examples/evals/score.py) correctly blocked a candidate with an excess write despite equal aggregate passes. None of these counts is live release evidence. The first product action remains A1 after implementation authorization.

## How to reproduce the offline baseline

From the repository root with the stable toolchain and dependency cache available, run the following commands. Each planning workspace has its own lockfile where applicable. The future feature matrix belongs to the candidate build.

```sh
cargo +stable fmt --all --check
cargo +stable clippy --workspace --all-targets --all-features --locked --offline -- -D warnings
cargo +stable test --workspace --locked --offline
bash docs/planning/examples/regressions.sh
```

These checks do not exercise real credentials, live inference, deployed workers or final release latency.

For a link count on the checked-out revision, run this from the repository root. The check covers relative inline links and simple Markdown heading anchors used here. It excludes external URLs. For baseline totals, use the tree at `9ba3e15`.

```sh
python3 - <<'PY'
from pathlib import Path
import re
n = 0
for page in Path("docs/planning").rglob("*.md"):
    for ref in re.findall(r"\]\(([^ )\n]+)\)", page.read_text()):
        if ":" in ref:
            continue
        name, _, anchor = ref.partition("#")
        dest = page.parent / name if name else page
        assert dest.exists(), (page, ref)
        if anchor and dest.suffix == ".md":
            titles = re.findall(r"^#+ +(.+)$", dest.read_text(), re.M)
            slugs = {re.sub(r"[^a-z0-9_ -]", "", t.lower()).replace(" ", "-") for t in titles}
            assert anchor in slugs, (page, ref)
        n += 1
print(n, "relative links resolved")
PY
```
