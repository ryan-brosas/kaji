"""Launch one named project agent in a parent with the matching sandbox."""
import argparse
import os
from pathlib import Path
import tomllib

ROOT = Path(__file__).resolve().parent
ROLES = ("scout", "explorer", "scoped_builder", "evidence_reviewer")


def command(role, task):
    if role not in ROLES:
        raise ValueError("unknown role")
    spec = tomllib.loads((ROOT / "agents" / f"{role}.toml").read_text())
    # Native child roles inherit permissions. Treat sandbox_mode as a launcher
    # requirement and reject accidental write access on any review role.
    sandbox = "workspace-write" if role == "scoped_builder" else "read-only"
    if spec["name"] != role or spec["sandbox_mode"] != sandbox:
        raise ValueError(f"expected {role} with {sandbox} sandbox")
    prompt = (
        f"Spawn exactly one native {role} agent using agent_type={role}. "
        "Wait for its result and report it. Do not perform the task yourself, "
        "substitute another role or request elevated permissions. If unavailable, "
        f"report the failure. The agent's task is:\n{task}"
    )
    return ["codex", "-a", "never", "exec", "--ephemeral", "-s", sandbox, "--", prompt]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("role", choices=ROLES)
    parser.add_argument("task")
    args = parser.parse_args()
    os.chdir(ROOT.parent)
    os.execvp("codex", command(args.role, args.task))
