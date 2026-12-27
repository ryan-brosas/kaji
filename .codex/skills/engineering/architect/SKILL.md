---
name: architect
description: Choose the shape of a new subsystem before implementation. Use codebase-design for an existing module.
---

# Architect

Before writing code, trace every system the change touches, then sketch two different shapes for it (types, signatures, module boundaries) and pick the one where each piece of state has one owner, each task has one way to do it, and callers need to know least. Redesign instead of patching if workarounds repeat.

For contested designs compare options directly. Use arena only when competing implementations are requested.
