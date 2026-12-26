---
name: check-replay
description: Check a captured delivery trace for repeated event IDs.
disable-model-invocation: true
---

Inspect only the trace attached to the task. Call the duplicates tool once.
Report the trace handle and each repeated ID. A repeated delivery alone
does not prove that the application applied its effects twice.
