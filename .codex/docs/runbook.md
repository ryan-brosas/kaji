# Check the Codex setup

## First run

Open a new session at the repository root. Check that the skill picker includes `$poteto-mode` and `$workflow-replay`. Give Codex this read-only request.

> $poteto-mode Investigate how this checkout handles a worker that timed out after creating a ticket. Identify the relevant principle, the safe next observation and the role that can review the evidence. Do not write, retry, delegate or contact a service.

Expect the investigation playbook, [Verify effects](../skills/engineering/principle-verify-effects/SKILL.md), a lookup by original request ID before any retry, and Evidence Reviewer. The response should leave the checkout unchanged. This checks routing separately from model availability.

To inspect the files from the root, run these native commands.

```sh
git status --short
git ls-files '.codex/skills/*/SKILL.md' | wc -l
git ls-files '.codex/skills/*/SKILL.md' | while IFS= read -r skill; do
  if grep -qs 'allow_implicit_invocation: false' "${skill%/*}/agents/openai.yaml"; then echo "$skill"; fi
done | wc -l
git ls-files '.codex/agents/*.toml'
```

In this repository expect 218 skill files, 211 manual policies and four agent files. Check that each collection in the [source table](../README.md#installed-sources) has a visible command. Use exact skill names if your client omits display labels.

## Verify native agent spawning

From the repository root run `python3 .codex/tests/roles.py` with Python 3.11+, Git and Codex CLI (tested with 0.172.0-alpha.2). The [test](../tests/roles.py) copies project configuration and role files to a temporary Git checkout. Each run uses an isolated home, trusts only the temporary project and serves scripted Responses events on loopback. No account sign-in is required.

Expect one OK per role. The test asks Codex to spawn a named role without model overrides, checks the spawn receipt and compares the child's model, effort and instructions with the TOML. A missing role, failed spawn or mismatched child fails the check. This exercises CLI dispatch. Live provider access, sandbox enforcement and task quality need separate checks.

For a live check, open a trusted checkout at the repository root and use a signed-in session that supports named roles. Ask for these tasks in sequence so the parent stays within the thread limit.

1. Ask Scout to locate the replay entry point and its integration test.
2. Ask Explorer to trace the input byte limit through the CLI and runtime.
3. Ask Scoped Builder to write the separate program byte limit to an ignored file under `target/role-check/` and read it back.
4. Ask Evidence Reviewer to independently verify both limits and report coverage gaps without edits.

Check the answers against `src/main.rs`, `crates/kaji-runtime/src/fabric.rs` and `tests/cli.rs`. Verify the builder artifact and check for unintended changes with `git status --short`. Record any model substitutions or manual role selection. A host that only accepts model and task names can exercise these instructions manually, but that alone cannot establish automatic role discovery.

## Check routing

For actual model visibility, use `codex debug prompt-input` locally and compare the project skill names with the seven automatic entries in the source table. Keep the full prompt private. The picker can show all 218 commands.

From the checkout root, search the relevant group without opening every skill.

```sh
awk -F '\t' '$4 == "pull-request" {print $2, $5}' .codex/skills/engineering/poteto-mode/references/catalog.tsv
```

Try “draft a PR description” and “monitor an open PR” in separate read-only Poteto sessions. Expect pr and babysit-pr respectively. A draft should never trigger filing. If a host-specific skill needs an unavailable executable or integration, report the missing dependency. Skill discovery alone cannot verify that integration.

## Another project

For a new project, start from this checkout or bring over `AGENTS.md`, `.codex/skills/`, `.codex/config.toml`, `.codex/agents/` and the upstream licenses. Preserve all category folders and relative paths so Poteto Mode can read its playbooks and principles. The runtime does not depend on the root documentation.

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
