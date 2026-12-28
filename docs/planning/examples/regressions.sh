#!/usr/bin/env bash
# Run trusted local design fixtures. Cargo may need its dependency cache populated first.
set -euo pipefail
cd "$(dirname "$0")/../../.."
# Check the links from release gates to their evidence before compiling fixtures.
python3 -B - <<'PY'
from pathlib import Path
import os
import re
n = 0
for page in Path("docs/planning").rglob("*.md"):
    for ref in re.findall(r"\]\(([^ )\n]+)\)", page.read_text()):
        if ":" in ref:
            continue
        name, _, anchor = ref.partition("#")
        dest = page.parent / name if name else page
        if not dest.exists():
            raise SystemExit(f"{page} links to a missing path {ref}")
        if anchor and dest.suffix == ".md":
            titles = re.findall(r"^#+ +(.+)$", dest.read_text(), re.M)
            slugs = {re.sub(r"[^a-z0-9_ -]", "", t.lower()).replace(" ", "-") for t in titles}
            if anchor not in slugs:
                raise SystemExit(f"{page} links to a missing heading {ref}")
        n += 1
print(n, "relative links resolved")

progress = Path("docs/planning/PROGRESS.md")
rows = re.findall(r"^\| (A[1-9]|[B-F]) \| \[`([a-z0-9_:]+)`\]\(([^)]+)\) \|", progress.read_text(), re.M)
expected = [f"A{i}" for i in range(1, 10)] + list("BCDEF")
if [gate for gate, _, _ in rows] != expected:
    raise SystemExit("Expected one offline release check for each of A1–A9 and B–F in PROGRESS.md")

# Only the all-features product run can satisfy a gate. An ignored test,
# a planning example or another profile's pass does not count.
log = os.environ.get("KAJI_WORKSPACE_LOG")
passed = set(Path(log).read_text().splitlines()) if log else None
for gate, test, source in rows:
    path = progress.parent / source
    name = test.split("::")[-1]
    if path.suffix != ".rs" or not re.search(rf"^\s*(async )?fn {name}\(", path.read_text(), re.M):
        raise SystemExit(f"{gate} test {name} missing from {source}")
    if passed is not None and f"test {test} ... ok" not in passed:
        raise SystemExit(f"{gate} test {test} did not pass in the all-features workspace run")
print(len(rows), "offline release checks matched", "source and test results" if log else "source only")
PY

examples=docs/planning/examples
mkdir -p target/evals
rustdoc --edition 2024 --test docs/planning/rust-architecture.md
for name in guest_types composition context orchestration security environments external_actors profile_sync credential_grants; do
    echo "Testing $name"
    rustc --edition 2024 --test -D warnings "$examples/$name.rs" -o "target/evals/$name"
    "target/evals/$name"
done
for name in native-guest rust-guest harness providers code-mode plugins tui replay protocol herdr; do
    forge test --no-llvm-fallback --locked --offline --manifest-path "$examples/$name/Cargo.toml" --target-dir "target/$name"
done
if [[ $(uname -s) == Linux ]]; then
    forge test --no-llvm-fallback --locked --offline --manifest-path "$examples/workspace-open/Cargo.toml" --target-dir target/workspace-open
else
    echo "Skipping Linux openat2 experiment on this host"
fi
python3 "$examples/handoff_test.py" -v
python3 "$examples/worktrees_test.py" -v
python3 "$examples/storage_test.py" -v
python3 -B "$examples/session_receipts_test.py" -v
python3 "$examples/mesh_test.py" -v
python3 -B "$examples/gateway/test_gateway.py" -v
python3 -B "$examples/evals/test_score.py" -v
