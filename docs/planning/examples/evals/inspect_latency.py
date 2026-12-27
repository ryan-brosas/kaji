"""Measure two trusted, installed Linux inspect binaries against the A1 fixture."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

FIXTURE = Path(__file__).resolve().parents[4] / "tests/fixtures/inspect/repo"
MAIN = ("src/main.rs", 84, 87)
EXTRA = ("tests/cli.rs", 28, 30)
INVALID = ("tests/cli.rs", 40, 44)
CASES = [
    ("independent", "Where does this CLI reject extra arguments, and which test covers it?", [MAIN, EXTRA]),
    ("dependent", "Does rejects_extra_arguments check stderr or only the exit code?", [EXTRA]),
    ("ambiguous", "Which test checks invalid input?", [EXTRA, INVALID]),
]


ANSWERS = {
    (MAIN, EXTRA): "The wildcard arm in main rejects extra arguments with exit code 2. "
                   "The rejects_extra_arguments test checks that code for --help extra.",
    (EXTRA,): "rejects_extra_arguments checks only exit code 2 for --help extra. "
              "It makes no assertion about stderr.",
    (EXTRA, INVALID): "It depends on the input. rejects_extra_arguments checks exit code 2 "
                      "for extra CLI arguments. rejects_invalid_program checks exit code 1 "
                      "and empty stdout for a bad replay program.",
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def files(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}


def trial(binary, mode, root, question, expected):
    with tempfile.TemporaryDirectory(dir=root.parent) as state:
        command = [binary, "ask", question, "--mode", mode, "--profile", "scripted",
                   "--state-dir", state, "--json"]
        events = []
        with subprocess.Popen(command, cwd=root, env={"HOME": str(root.parent)},
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT) as child:
            for line in child.stdout:
                timestamp = time.monotonic_ns()
                events.append((timestamp, line))
            _, status, stats = os.wait4(child.pid, 0)
            end = time.monotonic_ns()
            child.returncode = os.waitstatus_to_exitcode(status)
            require(child.returncode == 0, "scripted command failed")

    # Keep decoding and citation verification outside the measured interval.
    marker = (FIXTURE / "notes/unrelated.txt").read_bytes().strip()
    require(all(marker not in line for _, line in events), "withheld marker in output")
    rows = [(ts, json.loads(line)) for ts, line in events]
    require(all(row["v"] == 1 for _, row in rows), "unexpected format")
    require(len({row["session"] for _, row in rows}) == 1, "inconsistent session")
    require(rows[-1][1]["payload"]["status"] == "finished", "unfinished session")

    def records(kind):
        return [(ts, row["payload"]) for ts, row in rows if row["kind"] == kind]

    [(start, _)] = records("accepted")
    [(answer_at, answer)] = records("answer")
    require(answer["text"] == ANSWERS[tuple(expected)], "wrong scripted answer")
    sources = records("source")
    require(all(start < ts <= answer_at for ts, _ in sources), "out-of-order evidence")
    require(len({p["evidence"] for _, p in sources}) == len(expected), "duplicate source")
    settled = [p["evidence"] for _, p in records("tool_settled")]
    require(len(set(settled)) == len(settled) == 2 * len(expected), "invalid tool settlements")
    require(all(p["evidence"] in settled and p["revision"] for _, p in sources),
            "source lacks settlement or revision")
    spans = [(p["path"], p["first"], p["last"]) for _, p in sources]
    require(sorted(spans) == sorted(expected), "wrong source span")
    require(sorted(answer["cites"]) == sorted(p["evidence"] for _, p in sources), "wrong citations")
    for _, payload in sources:
        lines = (root / payload["path"]).read_bytes().splitlines(keepends=True)
        start_byte = sum(map(len, lines[:payload["first"] - 1]))
        end_byte = sum(map(len, lines[:payload["last"]]))
        require((payload["start"], payload["end"]) == (start_byte, end_byte), "wrong byte range")
    first = sources[0][0]
    if mode == "guest":
        lanes = sorted(p["ordinal"] for _, p in records("guest_settled"))
        require(lanes == list(range(2 * len(expected))), "duplicate or missing guest settlement")
        charges = [p["charged"] for _, p in records("guest_waiting")]
        require(charges == ([1, 2] if len(expected) == 1 else [1, 2, 4]), "wrong guest charges")
    attempts = len(records("reserved"))
    operations = len(records("tool_settled" if mode == "direct" else "guest_settled"))
    sizes = [p["bytes"] for _, p in records("prepared")]
    usage = [p for _, p in records("usage")]
    require(attempts == (3 if mode == "direct" else 2), "wrong attempt count")
    require(operations == 2 * len(expected), "wrong child charges")
    reservations = [int(p["attempt"]) for _, p in records("reserved")]
    require(reservations == list(range(1, attempts + 1)), "duplicate or missing attempt")
    require(len(usage) == len(sizes) == attempts and max(sizes) <= 6912, "bad accounting")
    return {
        "first_us": round((first - start) / 1000),
        "total_us": round((end - start) / 1000),
        "rss_kib": stats.ru_maxrss, "sizes": sizes, "usage": usage,
        "attempts": reservations, "operations": operations, "sources": spans,
    }


def verify(binary):
    """Exercise every recorded case once without imposing timing thresholds."""
    with tempfile.TemporaryDirectory() as home:
        root = shutil.copytree(FIXTURE, Path(home) / "repo")
        original = files(root)
        for case, question, expected in CASES:
            for mode in ("direct", "guest"):
                trial(binary, mode, root, question, expected)
                require(files(root) == original, "changed checkout")
                print(f"{case} {mode} passed", flush=True)


def compare(binaries):
    hashes = [hashlib.sha256(binary.read_bytes()).hexdigest() for binary in binaries]
    passed = True
    with tempfile.TemporaryDirectory() as home:
        root = shutil.copytree(FIXTURE, Path(home) / "repo")
        original = files(root)
        for case, question, expected in CASES:
            for mode in ["direct", "guest"]:
                samples = [[], []]
                for i in range(35):
                    for index in (i % 2, 1 - i % 2):
                        observation = trial(binaries[index], mode, root, question, expected)
                        require(files(root) == original, "changed checkout")
                        if i >= 5:
                            samples[index].append(observation)
                p95 = []
                for index, runs in enumerate(samples):
                    times = sorted(row["first_us"] for row in runs)
                    p95.append(times[28])
                    print(json.dumps({
                        "case": case, "mode": mode, "build": index, "sha256": hashes[index],
                        "median_us": statistics.median(times), "p95_us": times[28], "runs": runs,
                    }, separators=(",", ":")), flush=True)
                if p95[1] * 10 > p95[0] * 11:
                    print(case, mode, "p95 exceeded", p95, file=sys.stderr)
                    passed = False
    return passed


if __name__ == "__main__":
    if len(sys.argv) != 3 or not sys.platform.startswith("linux"):
        sys.exit("Linux usage: inspect_latency.py (BASELINE | --verify) CANDIDATE")
    if sys.argv[1] == "--verify":
        verify(Path(sys.argv[2]).resolve(strict=True))
        sys.exit(0)
    sys.exit(0 if compare([Path(p).resolve(strict=True) for p in sys.argv[1:]]) else 1)
