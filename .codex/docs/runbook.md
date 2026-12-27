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

Expect one OK per role. The provider scripts the spawn and shell requests. Codex loads the actual role, starts the child and executes the command in its sandbox. The check requires a spawn receipt, matching model, reasoning effort and instructions, a successful read and explicit filesystem results corroborated by the parent. Sandbox startup errors fail the check. Run on a host that supports the Codex sandbox. A nested sandbox can mask the app-server socket directory. Leave its permissions intact.

| Role | Read test input | Create workspace file | Create file under `.git` |
|---|---|---|---|
| Scout, Explorer, Evidence Reviewer | Allow | Deny | Deny |
| Scoped Builder | Allow | Allow | Deny |

This test covers filesystem behavior on the tested host. It does not measure network isolation, provider availability or live model behavior.

## Live CLI sign-in and dispatch

Start in the Kaji checkout. Review the project configuration and trust the checkout in Codex before using project roles. The launcher never grants trust. If Codex warns that project settings are disabled, resolve trust before interpreting the results.

```sh
codex login status
codex exec --ephemeral -s read-only 'Reply READY without using tools.'
```

A saved login can still fail the second check. For a ChatGPT refresh failure or HTTP 401, run `codex login --device-auth` in the same terminal and finish the official account sign-in. Use `codex login` on a supported interactive desktop if device login is unavailable. Keep codes and credentials private. Repeat the READY check before testing roles. Authentication belongs to the CLI user and remains outside Git.

Run the following separately. Each command starts a fresh parent because native child agents inherit its sandbox. The launcher requests the named role through the parent model. Verify the actual spawn and completion in the CLI events. A parent answer alone is insufficient.

```sh
python3 .codex/role.py scout 'Locate the offline replay entry point and integration test.'
python3 .codex/role.py explorer 'Trace the input byte limit through the CLI and runtime.'
python3 .codex/role.py scoped_builder 'Write the program byte limit to target/role-check/program.txt only, then read it back.'
python3 .codex/role.py evidence_reviewer 'Independently verify both size limits and report coverage gaps without edits.'
```

Compare the answers with `src/main.rs`, `crates/kaji-runtime/src/fabric.rs` and `tests/cli.rs`. Verify the builder artifact and check for unintended changes with `git status --short`.

## Check routing

For actual model visibility, use `codex debug prompt-input` locally and compare the project skill names with the seven automatic entries in the source table. Keep the full prompt private. The picker can show all 218 commands.

From the checkout root, search the relevant group without opening every skill.

```sh
awk -F '\t' '$4 == "pull-request" {print $2, $5}' .codex/skills/engineering/poteto-mode/references/catalog.tsv
```

Try “draft a PR description” and “monitor an open PR” in separate read-only Poteto sessions. Expect pr and babysit-pr respectively. A draft should never trigger filing. If a host-specific skill needs an unavailable executable or integration, report the missing dependency. Skill discovery alone cannot verify that integration.

## Another project

For a new project, bring over the root `AGENTS.md` link and the complete `.codex/` directory including the launcher and licenses. Preserve all category folders and relative paths so Poteto Mode can read its playbooks and principles. The runtime does not depend on the root documentation.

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
