---
name: principle-deterministic-controls
description: Use when a model chooses actions in a coding agent or tool workflow and a decision depends on exact state, permissions or limits.
---

# Deterministic controls

For each decision, ask whether the same inputs should always produce the same result. Put those decisions in the existing controller. Give the model only the ambiguous part, such as classifying a failure from a log.

- Define the smallest result the model can return. Include an unknown case. Reject malformed or unsupported proposals before calling a tool.
- Check current state, authorization and remaining attempts at the point of action. Derive the target from trusted job state. A model response cannot grant permission or replenish a budget.
- Exercise the boundary with fixed proposals. Check the recorded calls as well as the returned status.

For example, a model may label a CI failure transient. With an authorized job and one attempt left, the controller may retry that job once. Replay the same label with zero attempts or a completed job and assert zero new calls. Test classification quality separately using representative logs.

For multi-step fleet jobs, define each step’s required input, output and acceptance check. Advance only with evidence for the current inputs and revision. A failed review blocks dependent steps even when the process exits successfully.

Enforce configured time, attempt and spend limits across retries. Charge concurrent work against the same authorized budget before dispatch. If remaining capacity cannot be established, defer the affected work. Preserve completed results and allow independent work with separate budgets to continue.
