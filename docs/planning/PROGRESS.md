# Planning progress

[Backlog](BACKLOG.md) · [Architecture decisions](DECISIONS.md) · [Delivery sequence](release-a.md)

**Resume here.** Start with the next open planning question in the backlog. Check the working tree and remote revision first. Preserve the [replay contract](../../tests/cli.rs). Production implementation requires a separate request.

## Coverage baseline

At `9ba3e15`, the [coverage audit](ROADMAP.md#coverage-audit) groups 56 planning guides and two skill fixtures by the product boundary they exercise. All 985 relative Markdown references resolved. The existing workspace passed formatting, Clippy with warnings denied and 10 tests. The isolated [regression suite](examples/regressions.sh) passed 203 Rust and 34 Python checks. The production workspace still exposes synchronous replay only.

## Admission and reconnect

After `afdd676`, the [session contract](session-admission.md) distinguishes an admission receipt, a revision guarding mutation and a cursor recording display progress. Seven [SQLite checks](examples/session_receipts_test.py) pass for lost acknowledgments, identity scope, races, fencing, reconnect and unresolved sends. Rustdoc verifies the handle signatures. These checks leave process-level lock enforcement and real billing transitions to A3 and A7. Next, settle the path from workspace evidence through a bounded provider stream.

## Filesystem and streaming

After `31f11e4`, the [read path](read-path.md) joins A4, A5 and A7. On Linux the three workspace tests distinguish OS resolution from the host link-count rule and demonstrate stale file identity. Five synthetic SSE tests exercise a plain answer, every split of a tool response and termination. The first decoder lost the 17-token usage value on a final choice. After accounting for both wire shapes, the same fixture retains 17 across all split points. Both experiment crates passed isolated formatting and Clippy checks. Neither test exercises a live account. Next, define the release subset for the shared guest VM and reconcile older rollout tables.

## Release A language

After `2c1648a`, the [A6 contract](guest-release-a.md) includes bounded loops and independent read pairs. The unified bytecode filter passed 43 cases, including frame recovery, ownership, diagnostics and resource checks. The new mixed acceptance program still needs a production compiler. The language guide now separates the mandatory subset from later compatibility work. Next, check provenance and the release artifact gates.

## Provenance and decision review

After `026d133`, the [reuse ledger](upstream.md#release-a-reuse-ledger) distinguishes planned imports from behavioral references. DSH's vendored Cordis versions disagree. Reconcile the source before copying. The existing GDP Wired fixture checked three laws and rejected its deliberate mutation. Bend independently returned `ALL PROOFS CHECK`. The two checks cover different inputs. The loop guide now rejects all siblings of an invalid A batch. SQLite remains the A reference. Next, qualify the replay build procedure and define the ship decision.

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
