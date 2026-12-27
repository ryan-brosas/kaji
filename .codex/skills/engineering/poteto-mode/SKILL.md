---
name: poteto-mode
description: Start here for substantial engineering in ordinary chat or goals, including read-only design, refactoring, debugging and planning. Route new subsystems to architect and existing module changes to codebase-design. Skip simple lookups.
---

# Poteto Mode

Identify the requested outcome, boundaries and smallest observable check. Work directly on simple tasks. If the session started above the target checkout, locate its root and read its `AGENTS.md` before choosing a route. When using an installed copy, prefer the checkout's Poteto Mode instructions, catalog and specialist files if present. Switch to that copy once. Use the current project instructions and Codex permissions throughout.

## Pick one path

For a named skill, follow that skill directly. For an architecture question about a new subsystem, use architect. Reserve multi-phase-plan for a requested delivery sequence or PR breakdown. For a broad task, open just the matching file under `playbooks/<name>.md`.

- Understand or diagnose — investigation, bug-fix, perf-issue, trace-forensics, runtime-forensics
- Design or build — prototype, feature, refactoring, visual-parity, authoring-a-skill
- Measure or plan — eval, hillclimb, multi-phase-plan
- Manage changes — opening-a-pr, babysit, shipping, worktree-cleanup
- Continue work — session-pickup, pause-safely, autonomous-run, autopilot-stack, autopilot-full

Use [the route index](references/catalog.tsv) to find a specialist or principle. Search by task words or command, then filter the matching group. Fields are invocation policy, exact skill name, source, group and when to use it. For example, from this skill directory run `grep -w 'pull-request' references/catalog.tsv`. Resolve the chosen command with `../../*/<name>/SKILL.md` using its exact name. Resolve paths relative to this file. The index includes this router for inventory only. Never recurse into another router or load a whole group.

## Resolve overlaps

- Start product discovery with office-hours. For new system structure use architect. For existing module seams use codebase-design. Split an agreed plan with to-tickets.
- Use how for behavior and why for history. Trace faults to their cause. Before changing a contract, pin observable behavior. For Rust, open only the applicable rust-best-practices chapter.
- Use verify-this for disputed claims. For a write, check principle-verify-effects before retrying. For duplicate or missing outcomes use workflow-replay in isolation.
- Use fleet-run for one queued job, takeover for inherited ownership and handoff for a portable summary. Draft with pr, publish with file-pr only when requested and monitor with babysit-pr only within scope.
- Prefer the first matching workflow in a group. Select another only for its distinct output or an explicit request. Manual entries stay out of automatic host discovery. Use the selected project guidance by exact path when routing a task, including when the picker omits it. Do not launch an unrelated workflow.

## Codex boundaries

Main owns integration and verification. For substantial tasks with a useful independent check or bounded implementation, follow the root delegation instructions in ordinary sessions as well as goals. Choose scout, explorer, scoped_builder or evidence_reviewer for the relevant work when permitted. Honor project model assignments and concurrency limits. No recursive delegation. Treat vendor model names, forced panels, background workers and automated publishing as optional upstream conventions.

Use native questions and available tools. Require the relevant runtime for host-specific work. Skip onboarding, telemetry, external agents and setup unless separately requested. Never infer permission for writes, messages, history rewrites, merges or deployment from a workflow. Stop at the verified outcome and report remaining uncertainty.
