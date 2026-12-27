---
name: harness-audit
description: Use when Codex startup context grows or a project skill is unexpectedly visible, missing or listed twice.
---

# Harness audit

1. Record the working directory, Codex version, active profile and project trust. In this fleet, read the first two columns of [the catalog](../poteto-mode/references/catalog.tsv) for expected policies and names. Elsewhere use the project’s declared defaults.
2. Compare three inventories by exact command name. Check files on disk, entries exposed by the host's skill list and the skills advertised at the start of a fresh ordinary Cloud session. Keep only names, counts and source paths. Keep raw prompts private. Report unavailable measurements as unknown.
3. For duplicates, compare resolved paths across project and user roots before proposing removal. For missing registrations, check frontmatter and discovery errors. For unexpected automatic entries, inspect `agents/openai.yaml` and the loaded copy. A manual skill in the picker is expected.
4. If authorized, change one cause and repeat under the same conditions. Report added, missing and duplicate names, and verify a manual command still resolves. Keep system and plugin counts separate.

Use the catalog’s auto rows as positive controls, including `poteto-mode` when marked auto. If the host lists a user installation, compare that copy's policy, skill text and catalog with the checkout. Count symlinks to the same directory once.

Test execution separately. Start a new top-level session in the target checkout with an ordinary design request that names no skills or roles. Check the router and specialist reads, a real worker assignment for independent work, and how the main session checked the result. In another new session a simple lookup should stay direct even if the router is advertised. An explicitly requested dispatch or a worker's own skill choice cannot establish automatic delegation.
