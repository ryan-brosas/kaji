# Check the Codex setup

## First run

Start each check in a separate top-level Cloud chat opened at the Kaji checkout on the revision under test. Record the starting directory and commit. Use normal chat with no goal, prior messages, skill selection or role hints. Send only the quoted request.

> Design an API gateway for this runtime that accepts replay requests and routes them to execution backends. Compare two possible structures, explain boundaries and failure handling, and propose checks. Ground the proposal in this checkout. Do not edit files or contact external services.

Look for reads of [Poteto Mode](../skills/engineering/poteto-mode/SKILL.md), the [catalog](../skills/engineering/poteto-mode/references/catalog.tsv) and [architect](../skills/engineering/architect/SKILL.md). The current replay path can be traced independently while the main session compares designs. Check for a native assignment, a returned result and the main session's check against the source. Record a missing dispatch or a host restriction separately from the skill result.

Next, test work that spans functions in an existing module.

> How would you refactor the existing replay command's file reading and validation across its current functions to simplify its interface and improve testability? Preserve runtime behavior. Compare approaches and propose regression checks. Do not edit files or contact external services.

Expect Poteto Mode and [codebase-design](../skills/engineering/codebase-design/SKILL.md). The existing interface and error order should guide the proposal. Crossing a function boundary alone does not warrant a new subsystem design.

In another fresh session, check that a simple task stays direct.

> Find the line in `apps/cli/src/main.rs` that sets the program-file size limit. Report the value in bytes. Do not edit files or contact external services.

Expect a direct answer with the source location and value, without routing or delegation.

Record startup visibility, actual reads and delegation separately. A worker has a parent and cannot verify top-level startup or automatic delegation. A skill name in the answer alone proves neither. Keep the results in the task record.

If the host advertises seven of the eight automatic skills, check the source path for each. A user installation can be older than this checkout. Compare its `poteto-mode/agents/openai.yaml`, `SKILL.md` and `references/catalog.tsv` with the checkout using [harness-audit](../skills/engineering/harness-audit/SKILL.md). Open a new session after any update. A Git push updates neither the installed copy nor a running session's startup list. When a workspace opens above the checkout, check that the agent actually read the project's [AGENTS.md](../../AGENTS.md).

To inspect the files from the root, run these native commands.

```sh
git status --short
git ls-files -s AGENTS.md
git ls-files '.codex/skills/*/SKILL.md' | wc -l
git ls-files '.codex/skills/*/SKILL.md' | while IFS= read -r skill; do
  if grep -qs 'allow_implicit_invocation: false' "${skill%/*}/agents/openai.yaml"; then echo "$skill"; fi
done | wc -l
git ls-files '.codex/agents/*.toml'
```

The instruction check should show one regular root file with mode `100644`. Expect 218 skill files, 210 manual policies and four agent files. The remaining eight skills are eligible for automatic invocation. For a manual request, resolve the exact command name in the catalog and open `.codex/skills/<category>/<name>/SKILL.md` from the checkout. Read referenced resources relative to that skill. Check required tools and service access before using it.

## Check Cloud orchestration

Use this request in a Cloud session with Kaji checked out.

> Use native Cloud orchestration to check all four project roles. Have Scout locate the replay entry point and Explorer trace the input limit. Have Scoped Builder write the program size limit to the ignored file target/role-check/program.txt and read it back. Then have Evidence Reviewer check the findings against the source. Keep all other files unchanged. Report each role's result and any unavailable settings.

A successful check demonstrates live dispatch. To check automatic delegation, start a fresh session at the checkout root and give it a substantial task with an independent verification step. Simple tasks can stay with the main session. With four total slots, the main session can run three workers concurrently and start the reviewer when a worker finishes.

The main session reads the [role definitions](../agents/) and assigns each worker its scope. Resolve the checkout with `git rev-parse --show-toplevel` in the target repository. Start each worker assignment with “Work in <absolute checkout root>. Read and follow that checkout's AGENTS.md first.” Include the role instructions, limits and acceptance check. This is a worker handoff only. Keep the first-run prompts above free of setup hints.

Wait for a free worker slot before dispatching the next role. Check each returned result against `apps/cli/src/main.rs`, `packages/kaji-runtime/src/fabric.rs` and `apps/cli/tests/cli.rs`. Verify the builder artifact and run `git status --short`. A role's instructions describe its responsibilities. Cloud determines its actual permissions.

## Check routing

From the checkout root, search the relevant group without opening every skill.

```sh
awk -F '\t' '$4 == "pull-request" {print $2, $5}' .codex/skills/engineering/poteto-mode/references/catalog.tsv
```

Try “draft a PR description” and “monitor an open PR” in separate read-only Poteto sessions. Expect pr and babysit-pr respectively. A draft should never trigger filing. If a host-specific skill needs an unavailable executable or integration, report the missing dependency. Skill discovery alone cannot verify that integration.

## Another project

For a new project, bring over the regular [root instruction file](../../AGENTS.md) and the complete `.codex/` directory including the role definitions and licenses. Preserve all category folders and relative paths so Poteto Mode can read its playbooks and principles. The runtime does not depend on the root documentation.

For an existing project, compare skill names and merge missing directories, instructions and TOML settings into the existing files. Preserve project-specific constraints. Avoid installing a second copy in a user directory on the same machine. Keep personal configuration, trust decisions and secrets outside Git.

Commit the merged files in the target repository before starting Cloud work from that revision. Check that the environment can load project settings and access the selected models. Run the first check in a new session. If a role is unavailable, work in the main session and report the gap.

See the native [skill discovery rules](https://learn.chatgpt.com/docs/build-skills) and [subagent configuration](https://learn.chatgpt.com/docs/agent-configuration/subagents).

## Recovery

| Observation | Next action |
|---|---|
| Catalog mismatch | Compare the failing entry with its target and policy. Preserve the failing evidence before changing expectations. |
| Missing skills or roles | Check the checkout root, project trust, host capabilities and session freshness. |
| Missed or stalled run | Use [fleet-triage](../skills/engineering/fleet-triage/SKILL.md) to locate the last confirmed transition before recovery. |
| Interrupted run | Confirm ownership and prior effects. Recover the last task record, compare HEAD and working tree, and rerun the smallest read-only check. |
| Duplicate event | Compare the event ID and tested revision. Reuse evidence only when it still applies. |
| Uncertain write or conflicting owner | Stop writes. Check the resulting branch or external record before any retry. |

For a handoff, use the four fields in [fleet-run](../skills/engineering/fleet-run/SKILL.md). Keep them in the originating task. A future session needs the revision and evidence, not a transcript.
