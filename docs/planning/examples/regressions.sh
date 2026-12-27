#!/usr/bin/env bash
# Run trusted local design fixtures. Cargo may need its dependency cache populated first.
set -euo pipefail
cd "$(dirname "$0")/../../.."
# Check the links from release gates to their evidence before compiling fixtures.
python3 -B - <<'PY'
from pathlib import Path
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
PY

examples=docs/planning/examples
mkdir -p target/evals
rustdoc +stable --edition 2024 --test docs/planning/rust-architecture.md
for name in guest_types composition context orchestration security environments external_actors profile_sync credential_grants; do
    echo "Testing $name"
    rustc +stable --edition 2024 --test -D warnings "$examples/$name.rs" -o "target/evals/$name"
    "target/evals/$name"
done
for name in native-guest rust-guest harness providers code-mode plugins tui replay protocol herdr; do
    cargo +stable test --locked --offline --manifest-path "$examples/$name/Cargo.toml" --target-dir "target/$name"
done
if [[ $(uname -s) == Linux ]]; then
    cargo +stable test --locked --offline --manifest-path "$examples/workspace-open/Cargo.toml" --target-dir target/workspace-open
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
