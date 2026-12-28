## Start here in ordinary sessions and goals

Answer simple lookups directly. Honor explicit skill requests. For substantial engineering work, including read-only design, refactoring, debugging and planning, first read [Poteto Mode](.codex/skills/engineering/poteto-mode/SKILL.md) from this checkout. Do this in normal chat as well as active goals. A missing picker entry or a different user installation does not change the project route.

Look up the outcome in the [route index](.codex/skills/engineering/poteto-mode/references/catalog.tsv) and read the selected `.codex/skills/<category>/<name>/SKILL.md`. Use `architect` for a new subsystem and `codebase-design` for an existing module boundary. Read only relevant references. Briefly state the selected skill and any delegated scope when starting that work. Re-evaluate when the task changes.

## Native Cloud delegation

In the main session, delegate useful independent work to a native Cloud subagent as soon as the scope is clear. This applies to ordinary sessions, including read-only planning. For example, have Explorer trace an existing protocol while you design its extension, or have Evidence Reviewer check a proposed change against acceptance criteria. Keep tightly coupled work local. Respect user limits. Only the main session delegates, integrates changes and independently verifies the outcome.

Read the matching `.codex/agents/<role>.toml` before dispatch. Give the worker the absolute checkout root and tell it to read and follow that checkout's `AGENTS.md` first. Workers can start above the repository without the parent's project instructions. Pass the role instructions, exact scope and acceptance check. Use its model and effort when supported and report any substitutions.

Keep Scout (discovery), Explorer (focused questions) and Evidence Reviewer (independent review) read-only. Assign bounded edits only to Scoped Builder. Workers must not delegate. Cloud determines actual permissions. Report any required isolation the host cannot provide.

Count the main session against the host concurrency limit. Reuse an idle role for follow-up work or queue it until a slot opens. If delegation is unavailable, report the limitation and complete the work directly.

## Implementation and verification

Use [Prism Forge](README.md#run-locally) for Rust builds, tests and checks.
Run `forge doctor` first and set `FORGE_NO_LLVM_FALLBACK=1` for verification.
If the plugin or compiler does not match, fix the installation before building.

Avoid overengineering. Start with the smallest change that satisfies the request. Prefer native Codex capabilities and existing project tools. Before adding a script, dependency, service or abstraction, name the concrete gap it fills. Ask “Is this script really necessary?” Remove unnecessary scripts you introduced. Skip speculative infrastructure and duplicate workflows. Apply KISS, YAGNI and DRY. Fix root causes and preserve user changes.

For a write or retry, verify the resulting state before claiming success. For interrupted fleet work, compare the last evidence with the current revision before resuming.

Follow project and host permissions over imported playbooks. Ignore upstream model assignments, mandatory fan-out, vendor setup and telemetry. Never infer authorization to publish, message, merge or deploy. Update the owning guide when behavior changes. Keep run evidence in the task record. Report gaps and stop when the requested outcome is verified.
