# Engineering knowledge index

Read the row for the current question. Open the named file and verify its claims against the live checkout before acting.

| Question | Read first | Authoritative evidence |
|---|---|---|
| What is in scope? | [Project overview](../README.md) | Current task and [project instructions](../../AGENTS.md) |
| Which role can write? | [Fleet architecture](fleet.md#ownership) | [Agent definitions](../agents/) and [limits](../config.toml) |
| How do I run or resume work? | [Runbook](runbook.md) | [Fleet skill](../skills/engineering/fleet-run/SKILL.md) and latest task evidence |
| What would run continuously? | [Dispatch design](fleet.md#continuous-dispatch) | Scheduler configuration and run history when provisioned |
| Which engineering principles apply? | [Engineering principles](../README.md#engineering-principles) | [Poteto Mode](../skills/engineering/poteto-mode/SKILL.md) |
| Which skills are discoverable? | [Catalog](../skills/engineering/poteto-mode/references/catalog.tsv) | [Discovery paths](../skills/) and per-skill policy |
| Where did a skill come from? | [Upstream pins](../sources.tsv) or [local principles](principles.md) | Skill directory and source revision |
| How do I check an installation? | [First run](runbook.md#first-run) | Current checkout and Codex skill list |

## Writing for the next agent

Give each guide one question to answer. Put the answer and operational status first. Use stable headings, exact paths, commands with a working directory, expected results and a failure branch. Link to the definition instead of copying configuration. Keep the index short enough to scan without loading every guide.

| New information | Durable home | Update when |
|---|---|---|
| Working behavior or recovery steps | Runbook | A verified command, prerequisite or failure mode changes |
| Architectural tradeoff | Fleet architecture | A decision changes a responsibility or boundary |
| Repeatable judgment across projects | A narrow skill | Repetition shows an existing skill misses a decision |
| In-progress work or one-off result | Task thread or authorized tracker | A run stops or hands off |

Before merging a behavior change, find stale references with Git search, update the owning paragraph, run the documented check and verify links. Give a future agent the smallest reproducible observation. Keep personal files and source transcripts outside the repository.
