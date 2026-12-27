# Check the Codex setup

## First run

Open a fresh ordinary Cloud session at the repository root. Give Codex this read-only request.

> Design an API gateway for this runtime that accepts replay requests and routes them to execution backends. Compare two possible structures, explain boundaries and failure handling, and propose checks. Ground the proposal in this checkout. Do not edit files or contact external services.

Expect the main session to read [Poteto Mode](../skills/engineering/poteto-mode/SKILL.md) by project path and route the new system design to [architect](../skills/engineering/architect/SKILL.md). Expect an independent part to be delegated when useful and permitted, with the main session integrating and verifying the result. If delegation is unavailable or restricted, report the limitation and work directly. Check the session evidence for file reads and actual delegation rather than relying on a name in the answer.

In another fresh session, check that a simple task stays direct.

> Find the line in `src/main.rs` that sets the program-file size limit. Report the value in bytes. Do not edit files or contact external services.

Expect a direct answer with the source location and value, without routing or delegation.

If the host has a skill picker, check whether it shows Poteto Mode and architect. The picker reflects what the host exposes. The [catalog](../skills/engineering/poteto-mode/references/catalog.tsv) and project files describe what exists in the checkout. A missing picker entry does not prove the file is absent. When accessible, read the project path required by the instructions even if the picker omits it.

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

The main session reads the [role definitions](../agents/) and assigns each worker its scope. If the host accepts only a task name, model and effort, pass the role instructions explicitly. Wait for a free worker slot before dispatching the next role. Check each returned result against `src/main.rs`, `crates/kaji-runtime/src/fabric.rs` and `tests/cli.rs`. Verify the builder artifact and run `git status --short`. A role's instructions describe its responsibilities. Cloud determines its actual permissions.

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
