Avoid overengineering. Start with the smallest change that satisfies the request. Prefer native Codex capabilities and existing project tools. Before adding a script, dependency, service or abstraction, name the concrete gap it fills. Ask “Is this script really necessary?” Remove unnecessary scripts you introduced. Skip speculative infrastructure and duplicate workflows. Apply KISS, YAGNI and DRY. Fix root causes and preserve user changes.

## Native Cloud delegation

Handle simple tasks directly. For substantial engineering or planning work, delegate an independent part to a native Cloud subagent when useful and permitted, including in ordinary sessions outside goal mode. For example, ask Explorer to trace an existing protocol while the main session designs its extension, or ask Evidence Reviewer to check a proposed change against the acceptance criteria. Respect user limits. Only the main session delegates, integrates changes and independently verifies the outcome.

Read the matching `.codex/agents/<role>.toml` before dispatch. Pass the role instructions, exact scope and acceptance check to the worker. Use its model and effort when supported and report any substitutions. Keep Scout (discovery), Explorer (focused questions) and Evidence Reviewer (independent review) read-only. Assign bounded edits only to Scoped Builder. Workers must not delegate. Cloud determines actual permissions. Report any required isolation the host cannot provide.

Count the main session against the host concurrency limit. Reuse an idle role for follow-up work or queue it until a slot opens. If delegation is unavailable, report the limitation and complete the work directly.

## Skill routing in ordinary sessions and goals

At the start of substantial engineering, debugging, design or planning work, read [Poteto Mode](.codex/skills/engineering/poteto-mode/SKILL.md) and follow its routing guidance. This applies in normal chat and for active engineering goals (`/goal` or Persistent mode). A named skill takes priority. For a simple direct request, skip orchestration unless requested.

Use the checkout's [route index](.codex/skills/engineering/poteto-mode/references/catalog.tsv) to select the narrowest matching skill. Read its actual `.codex/skills/<category>/<name>/SKILL.md` even when the host picker omits it. For a new subsystem, start with `architect`. For an existing module boundary, use `codebase-design`. Read only the relevant playbook and references. Re-evaluate the route when the user changes the task. Briefly state the selected skill and any delegated scope when starting that work.

For a write or retry, verify the resulting state before claiming success. For interrupted fleet work, compare the last evidence with the current revision before resuming.

Follow project and host permissions over imported playbooks. Ignore upstream model assignments, mandatory fan-out, vendor setup and telemetry. Never infer authorization to publish, message, merge or deploy. Update the owning guide when behavior changes. Keep run evidence in the task record. Report gaps and stop when the requested outcome is verified.
