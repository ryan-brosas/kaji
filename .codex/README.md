# Codex tools for Kaji

Kaji uses native Codex Cloud orchestration. A main session owns one task at a time and can call on four specialized roles. The first usable workflow is a read-only check with a verifiable handoff.

This project includes the [codex-cloud snapshot](https://github.com/ryan-brosas/codex-cloud/tree/b12e7db6ecf40c90da53d93496747db17e7d620e). The 218 skills, four roles, config, guides and licenses live under `.codex/`. The repository root holds the [project instructions](../AGENTS.md). Resolve skills directly from `.codex/skills/`. The following guides describe the upstream fleet. Check model availability in your environment. Kaji does not install the upstream schedule.

**Upstream status** — An hourly [cloud health check](docs/fleet.md#continuous-dispatch) monitors the private GitHub catalog. Engineering jobs still start on request. Cloning this repo does not install a schedule.

## Use in Codex Cloud

Open Kaji as the Cloud checkout and try the [read-only check](docs/runbook.md#first-run). The main session can dispatch [four roles](docs/runbook.md#check-cloud-orchestration) without a separate Codex CLI login.

| Native location | Purpose |
|---|---|
| [AGENTS.md](../AGENTS.md) | Operating instructions |
| [.codex/skills/](skills/) | Skills, invocation policies and reference material |
| [.codex/config.toml](config.toml) | Main model and delegation limits |
| [.codex/agents/](agents/) | Four [role configurations](docs/fleet.md#ownership) |

For another project, [bring the native files into its checkout](docs/runbook.md#another-project). The [documentation index](docs/README.md) and [catalog](skills/engineering/poteto-mode/references/catalog.tsv) support navigation and routing. Eight skills are eligible for automatic invocation and 210 are manual. The picker shows what the host exposes. The catalog records the project files and their policies. When the checkout is accessible, find a missing picker entry in the catalog and read its project file as needed.

## Engineering principles

For nontrivial engineering or planning and active engineering goals, the [project instructions](../AGENTS.md) require the main session to read [Poteto Mode](skills/engineering/poteto-mode/SKILL.md) by path and follow its routing guidance. Simple tasks stay direct. Poteto Mode can select from [22 playbooks](skills/engineering/poteto-mode/playbooks/). Principles can also be requested by name, such as `$principle-fix-root-causes` or `$principle-prove-it-works`.

| Decision | Cursor pstack principles |
|---|---|
| Scope | [Laziness Protocol](skills/engineering/principle-laziness-protocol/SKILL.md) · [Subtract Before You Add](skills/engineering/principle-subtract-before-you-add/SKILL.md) · [Minimize Reader Load](skills/engineering/principle-minimize-reader-load/SKILL.md) |
| Design | [Foundational Thinking](skills/engineering/principle-foundational-thinking/SKILL.md) · [Redesign From First Principles](skills/engineering/principle-redesign-from-first-principles/SKILL.md) · [Model the Domain](skills/engineering/principle-model-the-domain/SKILL.md) |
| Explore | [Experience First](skills/engineering/principle-experience-first/SKILL.md) · [Exhaust the Design Space](skills/engineering/principle-exhaust-the-design-space/SKILL.md) · [Attack the Premise](skills/engineering/principle-attack-the-premise/SKILL.md) |
| Boundaries | [Boundary Discipline](skills/engineering/principle-boundary-discipline/SKILL.md) · [Type System Discipline](skills/engineering/principle-type-system-discipline/SKILL.md) · [Migrate Callers Then Delete Legacy APIs](skills/engineering/principle-migrate-callers-then-delete-legacy-apis/SKILL.md) |
| Reliability | [Make Operations Idempotent](skills/engineering/principle-make-operations-idempotent/SKILL.md) · [Separate Before Serializing Shared State](skills/engineering/principle-separate-before-serializing-shared-state/SKILL.md) · [Fix Root Causes](skills/engineering/principle-fix-root-causes/SKILL.md) |
| Execution | [Outcome-Oriented Execution](skills/engineering/principle-outcome-oriented-execution/SKILL.md) · [Sequence work into verifiable units](skills/engineering/principle-sequence-verifiable-units/SKILL.md) · [Build the Lever](skills/engineering/principle-build-the-lever/SKILL.md) |
| Verification | [Prove It Works](skills/engineering/principle-prove-it-works/SKILL.md) · [Test Behavior, Not Implementation](skills/engineering/principle-test-behavior-not-implementation/SKILL.md) · [Explain the Number](skills/engineering/principle-explain-the-number/SKILL.md) |
| Collaboration | [Guard the Context Window](skills/engineering/principle-guard-the-context-window/SKILL.md) · [Never Block on the Human](skills/engineering/principle-never-block-on-the-human/SKILL.md) · [Encode Lessons in Structure](skills/engineering/principle-encode-lessons-in-structure/SKILL.md) |

### Engineering lessons from OpenViking and MEGA

Use [fleet-triage](skills/engineering/fleet-triage/SKILL.md) for a missing or stalled run. It reads available evidence without changing the queue.

Use [retrieval triage](skills/engineering/retrieval-triage/SKILL.md) to locate missing search evidence and [rate limits](skills/engineering/principle-rate-limits/SKILL.md) to pace API calls across workers.

Use [harness-audit](skills/engineering/harness-audit/SKILL.md) to check startup context and [replan-change](skills/engineering/replan-change/SKILL.md) when requirements shift mid-build. Apply [fast feedback](skills/engineering/principle-fast-feedback/SKILL.md) during edits and [deterministic controls](skills/engineering/principle-deterministic-controls/SKILL.md) when building agent workflows.

[Verify effects](skills/engineering/principle-verify-effects/SKILL.md) checks what changed after an operation. [Workflow replay](skills/engineering/workflow-replay/SKILL.md) compares the original failure, a normal case and a retry in isolation. Poteto Mode routes to each when applicable. See [source notes](docs/principles.md).

## Installed sources

[Engineering skills](skills/engineering/) include Poteto Mode, all 28 principles, fleet orchestration, architecture, implementation, verification and delivery. Commands keep their names in every category.

| Folder | Skills | Purpose |
|---|---:|---|
| [Engineering](skills/engineering/) | 182 | Poteto Mode, principles, implementation and delivery |
| [Design](skills/design/) | 7 | Visual systems, mockups, motion and design review |
| [Product](skills/product/) | 6 | Discovery, interviews and strategy |
| [Writing](skills/writing/) | 5 | Drafting, clarification and PDF publishing |
| [Browser](skills/browser/) | 6 | Browser control and web data extraction |
| [Knowledge](skills/knowledge/) | 6 | Research, teaching and project memory |
| [Tools](skills/tools/) | 6 | Skill authoring, gstack and assistant utilities |

Search by the source label in clients that show display names, or type the exact command, such as `$takeover`. All [skills](skills/) use native Codex entry points. The [catalog](skills/engineering/poteto-mode/references/catalog.tsv) records each source and invocation policy.

| Source | Total | Eligible for automatic selection |
|---|---:|---|
| Cursor pstack | 60 | [`$architect`](skills/engineering/architect/SKILL.md), [`$poteto-mode`](skills/engineering/poteto-mode/SKILL.md) |
| Cursor Team Kit | 18 | [`$verify-this`](skills/engineering/verify-this/SKILL.md) |
| Matt Pocock | 39 | [`$codebase-design`](skills/engineering/codebase-design/SKILL.md) |
| Garry Tan gstack | 63 | [`$office-hours`](skills/product/office-hours/SKILL.md) |
| T3 tstack | 10 | [`$takeover`](skills/engineering/takeover/SKILL.md) |
| Apollo GraphQL | 15 | [`$rust-best-practices`](skills/engineering/rust-best-practices/SKILL.md) |
| Local | 13 | [`$fleet-run`](skills/engineering/fleet-run/SKILL.md) |

## How Poteto Mode routes work

The [route index](skills/engineering/poteto-mode/references/catalog.tsv) groups 218 commands by 37 decisions. Its columns are policy, command, source, group and use case. Search a single group and read the matching skill. The index ships with Poteto Mode so another checkout needs no extra catalog.

- **Architecture** separates new system design from improving an existing module.
- **Verification** keeps the general evidence check visible. Specialized tests, browser checks and individual principles load when needed.
- **PR work** separates taking ownership, drafting, filing, monitoring and landing. Selecting a workflow grants no additional permissions.
- **Handoffs** distinguish a queued fleet run, a task taken over from another contributor and a summary written for later.

## Manual entry points

Try [`$gstack`](skills/tools/gstack/SKILL.md) for routing, [`$plan-ceo-review`](skills/product/plan-ceo-review/SKILL.md) for strategy, [`$ask-matt`](skills/engineering/ask-matt/SKILL.md) for Matt’s workflows and [`$graphql-schema`](skills/engineering/graphql-schema/SKILL.md) for Apollo schema design.

Distinct workflows with overlapping names use `$gstack-modernize`, `$matt-tdd`, `$matt-teach`, `$matt-retro` and `$apollo-skill-creator`. Existing commands keep their original meanings.

## Default context

Eight project skills are eligible for automatic selection. The other 210 use `allow_implicit_invocation: false` and remain callable by name. These counts exclude system skills and plugins. Automatic eligibility does not guarantee host picker visibility. Some imported workflows require host-specific tools.

## Provenance

[sources.tsv](sources.tsv) records Git URLs, exact revisions, base directories and selections. An asterisk selects immediate skill directories. Matt Pocock’s two-level selection includes the nine in-progress skills. For gstack, run `bun scripts/gen-skill-docs.ts --host codex --out-dir <temporary-directory>` at the pinned revision. Use the generated Codex skills, excluding unrelated host variants and fixtures. Keep the existing office-hours adaptation. Include gstack’s shared bin, lib, browse and review support files once under `.codex/skills/tools/gstack/`. Update generated project paths to use the tools folder. Preserve the [upstream notices](skills/tools/gstack/NOTICE.md).

The skill list includes specialized workflows for other tools and platforms. Browser builds, external services, Capy and platform-specific dependencies are optional and are not provisioned by this checkout.

To refresh, check out the recorded commits in clean clones, compare selected directories with .codex/skills/, and review changes before updating the pins and [licenses](licenses). Preserve Codex metadata and local edits.

Cursor pstack supplies the principles, playbooks and engineering skills. Team Kit supplies verification. T3 supplies PR and takeover workflows. Matt Pocock supplies design and decomposition. Apollo supplies Rust guidance. The office-hours entry uses gstack discovery sections with a local introduction, omitting generator templates and setup.

Active metadata is normalized. The Poteto entry and model routing are adapted for Codex. Imported material can still mention Cursor, vendor tools, external services or optional scripts. Apply AGENTS.md first. Some imported workflows require their own optional tools.
