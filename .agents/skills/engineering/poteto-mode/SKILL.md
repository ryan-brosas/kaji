---
name: poteto-mode
description: Explicit Codex engineering orchestrator. Select a playbook and route to the narrowest relevant skill.
---

# Poteto Mode

Identify the requested outcome, boundaries and smallest observable check. Work directly on simple tasks. Use the current project instructions and Codex permissions throughout.

## Pick one path

For a clear command, follow that skill directly. For a broad task, open just the matching file under `playbooks/<name>.md`.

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
- Prefer the first matching workflow in a group. Select another only for its distinct output or an explicit request. Manual entries stay out of automatic discovery. Explicit Poteto requests may consult relevant guidance by path.

## Codex boundaries

Main owns integration and verification. Use scout, explorer, scoped_builder or evidence_reviewer only when authorized and useful. Honor project model assignments and concurrency limits. No recursive delegation. Treat vendor model names, forced panels, background workers and automated publishing as optional upstream conventions.

Use native questions and available tools. Require the relevant runtime for host-specific work. Skip onboarding, telemetry, external agents and setup unless separately requested. Never infer permission for writes, messages, history rewrites, merges or deployment from a workflow. Stop at the verified outcome and report remaining uncertainty.
