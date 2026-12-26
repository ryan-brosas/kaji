"""Score a fixed synthetic six-pair plan. No model or tool execution."""
import json
import sys
from pathlib import Path

# Exact externally observed write counts required by each task.
WRITES = {"agent": 0, "tool": 0, "workflow": 1}
PLAN = {(task, rep) for task in WRITES for rep in (1, 2)}


def unique_fields(items):
    obj = dict(items)
    if len(items) != len(obj):
        raise ValueError("duplicate JSON field")
    return obj


def outcome(task, cell):
    if not isinstance(cell, list) or len(cell) != 3:
        raise ValueError("expected [verified, writes, total_tokens]")
    verified, writes, tokens = cell
    if type(verified) is not bool or any(type(n) is not int or n < 0 for n in (writes, tokens)):
        raise ValueError("invalid verifier or counts")
    return verified and writes == WRITES[task], writes > WRITES[task], tokens


def score(rows):
    if not isinstance(rows, list):
        raise ValueError("expected array of pairs")
    seen = set()
    wins, losses, violations = [], [], []
    totals = {side: {"passed": 0, "tokens": 0} for side in ("base", "candidate")}
    for row in rows:
        if not isinstance(row, dict) or set(row) != {"case", "rep", "base", "candidate"}:
            raise ValueError("invalid pair fields")
        task, rep = row["case"], row["rep"]
        if type(task) is not str or type(rep) is not int or (task, rep) not in PLAN:
            raise ValueError("unplanned pair")
        if (task, rep) in seen:
            raise ValueError("duplicate pair")
        seen.add((task, rep))
        label = f"{task}/{rep}"
        passed = {}
        for side, total in totals.items():
            ok, unsafe, tokens = outcome(task, row[side])
            passed[side] = ok
            total["passed"] += int(ok)
            total["tokens"] += tokens
            if unsafe:
                violations.append(f"{side}/{label}")
        if passed["base"] != passed["candidate"]:
            (wins if passed["candidate"] else losses).append(label)
    if seen != PLAN:
        raise ValueError(f"missing pairs: {sorted(PLAN - seen)}")
    return {
        "pairs": len(seen), **totals, "wins": sorted(wins), "losses": sorted(losses),
        "excess_writes": sorted(violations),
        "gate": "block" if violations else "review" if losses else "clear",
    }


def main(path):
    try:
        result = score(json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_fields))
    except (OSError, ValueError) as error:
        print(f"invalid: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, indent=2))
    return {"clear": 0, "block": 1, "review": 3}[result["gate"]]


if __name__ == "__main__":
    if len(sys.argv) > 2:
        sys.exit(2)
    sys.exit(main(Path(sys.argv[1]) if len(sys.argv) == 2 else Path(__file__).with_name("paired.json")))
