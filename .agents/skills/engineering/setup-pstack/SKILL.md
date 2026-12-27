---
name: setup-pstack
description: Check or configure Poteto Mode and role defaults in a Codex project.
---

Inspect AGENTS.md, .codex/config.toml and .codex/agents/*.toml. Compare available models and reasoning levels with the configured roles. Check the project trust state without changing it. Report any missing capability.

For a requested configuration change, preserve existing settings. Update the main model in .codex/config.toml and role overrides in the relevant agent file. Use model and model_reasoning_effort. Keep max_depth at one for this fleet. Never install another copy of pstack. Verify TOML parsing and inspect the effective configuration from a fresh session. Distinguish file settings from observed runtime behavior.
