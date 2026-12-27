---
name: replan-change
description: Use when an accepted requirement changes after implementation or ticketing has begun.
---

# Replan a changed requirement

State the old and new acceptance checks side by side. If only the implementation approach changed, keep the existing contract. Resolve any ambiguity that changes what users will see before replacing a requirement.

Inspect delivered behavior, tests and in-flight work. For each affected slice, record what still passes, what needs revision and what became obsolete. Flag dependent work that would now ship the wrong behavior. Preserve unrelated edits and completed history.

Update the owning spec within scope or propose a precise edit. Use [to-tickets](../to-tickets/SKILL.md) only when the remaining gap needs splitting. Link replacements to affected tickets and repair dependency order. Leave tracker changes and cancellations for explicit authorization.

Finish when every new acceptance check maps to existing evidence or one remaining task and no active dependency relies on obsolete work. Report unresolved owners or decisions.

Example — export changes from CSV only to selectable CSV or JSON. Keep the CSV tests, revise the format selector task, and add a JSON round-trip check. A ticket to remove CSV now conflicts with the spec.
