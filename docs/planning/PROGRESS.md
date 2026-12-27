# Planning progress

[Backlog](BACKLOG.md) · [Architecture decisions](DECISIONS.md) · [Delivery sequence](release-a.md)

**Resume here.** Start with the next open planning question in the backlog. Check the working tree and remote revision first. Preserve the [replay contract](../../tests/cli.rs). Production implementation requires a separate request.

## Coverage baseline

At `9ba3e15`, the [coverage audit](ROADMAP.md#coverage-audit) groups 56 planning guides and two skill fixtures by the product boundary they exercise. All 985 relative Markdown references resolved. The existing workspace passed formatting, Clippy with warnings denied and 10 tests. The isolated [regression suite](examples/regressions.sh) passed 203 Rust and 34 Python checks. The production workspace still exposes synchronous replay only.

The highest-risk gap is a lost response to a durable command. A retry must neither create a second effect nor skip events that shared the same revision. Next, settle identity, event position, stop and resume across A1–A3 and A8. Then close the workspace, provider, guest, dependency and packaging questions in the backlog.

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
