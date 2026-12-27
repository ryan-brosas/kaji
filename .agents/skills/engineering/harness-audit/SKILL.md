---
name: harness-audit
description: Use when Codex startup context grows or a project skill is unexpectedly visible, missing or listed twice.
---

# Harness audit

1. Record the working directory, Codex version, active profile and project trust. In this fleet, read the first two columns of [the catalog](../poteto-mode/references/catalog.tsv) for expected policies and names. Elsewhere use the project’s declared defaults.
2. Compare three inventories by exact command name. Check files on disk, enabled entries in the skill picker or app-server `skills/list`, and the skills section of a fresh neutral prompt using `codex debug prompt-input 'Describe the project.'` where available. Filter locally to names and counts. Keep raw prompts private. Report unavailable measurements as unknown.
3. For duplicates, compare resolved paths across project and user roots before proposing removal. For missing registrations, check frontmatter and discovery errors. For unexpected automatic entries, inspect `agents/openai.yaml` and the loaded copy. A manual skill in the picker is expected.
4. If authorized, change one cause and repeat under the same conditions. Report added, missing and duplicate names, and verify a manual command still resolves. Keep system and plugin counts separate.

In this fleet, poteto-mode should be selectable by name and absent from the neutral prompt. Use the catalog’s auto rows as positive controls.
