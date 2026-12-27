# How the fleet operates

## Ownership

Today a user starts a session in a checkout. The main session defines the outcome, chooses any authorized assistance, integrates changes and verifies them. A role is a capability available during that session. The [thread limit](../config.toml) constrains concurrency even when more roles are defined.

| Role | Model | Reasoning | Responsibility |
|---|---|---|---|
| [Main](../config.toml) | Astra 6.3 | medium | Own the task, integrate and verify |
| [Scout](../agents/scout.toml) | Luna 6 | max | Map unfamiliar code read-only |
| [Explorer](../agents/explorer.toml) | Luna 6 | max | Answer one focused question read-only |
| [Scoped Builder](../agents/scoped_builder.toml) | Terra 6.1 | max | Implement and test within assigned paths |
| [Evidence Reviewer](../agents/evidence_reviewer.toml) | Sol 6.1 | high | Check evidence and report gaps read-only |

These are project defaults for hosts that load the configuration and offer the selected models. Check model availability in each environment before delegating.

Use [native Cloud orchestration](runbook.md#check-cloud-orchestration). If the host does not load a named role, give the worker its TOML instructions, scope and acceptance check. Select the requested model and effort where supported and report any substitution. [Codex subagents](https://learn.chatgpt.com/docs/agent-configuration/subagents) inherit the parent sandbox. Treat read-only instructions as task limits unless the host enforces them. If stronger isolation is required, stop and report the limitation.

Workers return to the main session. Keep simple work there from the start. Delegate an independent part of substantial work when useful and permitted. For example, one session can check the skill catalog directly. A change to discovery across multiple projects may justify a Scout mapping callers before a Builder touches files.

The [fleet skill](../skills/engineering/fleet-run/SKILL.md) handles one run and its handoff. For nontrivial engineering or planning and active engineering goals, [AGENTS.md](../../AGENTS.md) requires the main session to read [Poteto Mode](../skills/engineering/poteto-mode/SKILL.md) by path and follow its routing guidance. Simple tasks stay with main.

In a fresh project session with goal support, try this request.

> /goal Investigate how the fleet handles a missing acknowledgement. Use an evidence_reviewer to check the conclusion independently. Cite the exact recovery rule. Keep the checkout read-only and make no external calls.

Check that the answer cites the rule and reports independent findings or explains why the role was unavailable. A goal applies to its thread. The hourly catalog check is separate.

## Continuous dispatch

**Read-only pilot.** The personal cloud automation **Check Codex fleet health** runs hourly through the GitHub connector. Each check pins `main` to one SHA, reads the project instructions and fleet skill, then checks catalog structure, unique command names and invocation policies. It alerts on mismatches or blocked checks. It cannot establish runtime skill visibility or run builds.

Use the automation’s run history to confirm execution or pause the schedule. A quiet inbox alone does not prove success. Change the expected automatic set there when intentionally changing the default skills.

### Future write-enabled dispatch

Keep each job finite. Use the following checks before allowing unattended changes.

1. A trigger identifies the repository, event ID, revision, acceptance check, allowed actions and time limit. Reject unregistered repositories or incomplete requests.
2. A dispatcher checks the durable record keyed by repository, event ID and revision. Skip a verified duplicate. An in-flight duplicate waits. A new revision needs a fresh check.
3. One owner takes a time-limited claim before writes. Use a separate checkout per task. If the backing service cannot guarantee exclusive ownership, restrict the pilot to read-only work.
4. A fresh session performs one [bounded run](runbook.md). Save evidence before acknowledging the event. Advance a polling cursor only through consecutively completed events. Leave blocked work visible for review.
5. After interruption, verify the old worker has stopped and reconcile partial effects before reassigning. A stale claim alone cannot establish that a write failed. Stop on ambiguous outcomes.

### Read-only rehearsal

Use [fleet-triage](../skills/engineering/fleet-triage/SKILL.md) for a read-only rehearsal. For a 10:00 UTC run with five minutes of grace, inspect the following independent scenarios at 10:10 UTC.

| Fixture | Expected finding |
|---|---|
| Enabled schedule, complete trigger history, no event | Missed trigger |
| Event delivered at 10:01, queued behind a budget hold | Waiting for budget |
| Step due at 10:05, heartbeat at 10:09, no step result or declared wait | Suspected stall, check worker status |
| Worker reports success on revision B, evidence covers only A | Unverified completion |
| Trigger history unavailable | Unknown delivery |

None of these observations authorizes a retry.

### Activation criteria

Choose a cloud-capable trigger with access to the private checkout, an owner, a budget and a reporting destination. Verify delivery with the local machine offline. Compare the scheduled time, actual start, tested SHA, outcome and last successful completion. Treat a missed interval separately from a failed check.

Before enabling writes, demonstrate duplicate delivery, a changed HEAD, interruption after a write, a denied permission and a disabled trigger. Confirm no duplicate effects and no action outside the authorized repository. Pause intake on repeated failures, reconcile existing runs and resume with one read-only check. Keep merge, deployment and external messaging outside the pilot.
