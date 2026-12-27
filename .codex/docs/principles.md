# Why these workflows are small

These are local design choices derived from personal course resources. The materials stay in their original collections. Running the fleet does not require access to them.

| Resource and locator | Applied principle | Where to check |
|---|---|---|
| OpenViking course imports, Mega Dev S01E03, Building Knowledge Systems | Start with an exact path or symbol. Broaden retrieval when the first result lacks decision-relevant evidence. | [Knowledge index](README.md) |
| OpenViking course imports, Mega Dev S01E05, Building Workflows, Not Tool Stacks | Define a narrow outcome and repeatable check before introducing new tooling. | [First run](runbook.md#first-run) |
| OpenViking course imports, Mega Dev S02E01, Agentic Primitives | Give each run explicit state, capabilities and a stopping condition. | [Run contract](../skills/engineering/fleet-run/SKILL.md) |
| MEGA downloads, Mega Dev S02E05, Agent Reliability | Grade observed state and the explanation separately. Compare an incident with a known working case. | [Verify effects](../skills/engineering/principle-verify-effects/SKILL.md) |
| MEGA downloads, Mega Dev S04E03, Orchestrating Autonomous Agent Teams | Keep task ownership with the main session and ask supporting roles for scoped evidence. | [Roles](fleet.md#ownership) |
| MEGA downloads, Mega Dev S04E05, Building Self-Improving Engineering Systems | Keep a counterexample that can disprove the fix when familiar cases pass. | [Workflow replay](../skills/engineering/workflow-replay/SKILL.md) |
| MEGA downloads, Mega Dev S04E04, Automating Work Beyond Code | Resume from durable progress and keep observation separate from repair. | [Dispatch design](fleet.md#continuous-dispatch) |
| MEGA downloads, Matt Pocock AI Coding Crash Course 043 and AI Coding for Real Engineers 035 | At phase boundaries carry the decision, evidence and next check into a fresh context. | [Recovery](runbook.md#recovery) |
| OpenViking course imports, Mega Dev S02E02, Building an Agent | Let the model interpret intent. Let code check which actions are legal. | [Deterministic controls](../skills/engineering/principle-deterministic-controls/SKILL.md) |
| MEGA downloads, Matt Pocock AI Coding Crash Course 028–030, Starting Context and Killing Bloat | Measure actual startup visibility before changing what is installed. | [Harness audit](../skills/engineering/harness-audit/SKILL.md) |
| MEGA downloads, Matt Pocock AI Coding Crash Course 066, Rerouting | Rebuild the remaining plan from current behavior and the revised outcome. | [Replan a changed requirement](../skills/engineering/replan-change/SKILL.md) |
| MEGA downloads, Matt Pocock AI Coding for Real Engineers 047, Steering Agents to Use Feedback Loops | Choose a local check that catches the specific mistake before paying for a wider run. | [Fast feedback](../skills/engineering/principle-fast-feedback/SKILL.md) |
| OpenViking imports, Nate Herk n8n Masterclass, module 5 lesson 6 | Check whether the retrieved records can answer the whole question. | [Retrieval triage](../skills/engineering/retrieval-triage/SKILL.md) |
| OpenViking imports, Nate Herk n8n Masterclass, module 6 lesson 2 | Pace batches against the quota shared by all workers. | [Rate limits](../skills/engineering/principle-rate-limits/SKILL.md) |
| OpenViking imports, Nate Herk n8n Masterclass, module 6 lesson 5 | Score independent output fields separately. | [Eval](../skills/engineering/poteto-mode/playbooks/eval.md) |
| MEGA, Tactical Agentic Coding, tac-7/adws/README.md | Isolate runtime resources as well as files for parallel runs. | [Parallel worktrees](../skills/engineering/principle-separate-before-serializing-shared-state/SKILL.md) |
| MEGA, Software Factories for Real Engineers 007–010 | Check stale terms and retain the history of reversed decisions. | [Domain modeling](../skills/engineering/domain-modeling/SKILL.md) |
| MEGA, AI Coding for Real Engineers 068 | Separate work with a mechanical check from decisions requiring human judgment. | [Autonomous run](../skills/engineering/poteto-mode/playbooks/autonomous-run.md) |
| MEGA downloads, Tactical Agentic Coding, tac-12 and tac-14 READMEs, Mega Dev S04E02 and S04E04 | Trace one event through step records and separate observed failures from gaps in evidence. | [Fleet triage](../skills/engineering/fleet-triage/SKILL.md) |
| MEGA downloads, Tactical Agentic Coding, tac-14 AI Developer Workflows, Mega Dev S04E03 and S04E05 | Gate each transition on its output and enforce budgets across attempts. | [Step contracts](../skills/engineering/principle-deterministic-controls/SKILL.md) |
| MEGA downloads, Tactical Agentic Coding, tac-13 Agent Experts | Recheck saved knowledge against the current revision. | [Session pickup](../skills/engineering/poteto-mode/playbooks/session-pickup.md) |
| MEGA downloads, Mega Dev S04E05, Building Self-Improving Engineering Systems | Separate practice from held-out checks and report unavailable checks explicitly. | [Held-out evaluation](../skills/engineering/poteto-mode/playbooks/eval.md) |

The local universal-template informed the short project overview and docs index. Keep project facts here and promote only transferable decisions into skills.
