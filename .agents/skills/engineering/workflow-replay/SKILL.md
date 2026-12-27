---
name: workflow-replay
description: Reproduce an agent workflow failure in isolation and compare effects across a normal run, an interrupted run and a repeat delivery.
---

# Replay a workflow

Use a disposable fixture, a read-only trace or an existing dry-run facility. Never replay a real external write to find out whether it worked. If isolation is unavailable, inspect recorded evidence and state what remains unknown.

1. Reduce the incident to one input, starting state, authorized actions and expected end state. Preserve the original request ID across retries. Remove private content.
2. Pick the affected case and one nearby case that already works. Define pass conditions before running either. Allow different wording and tool order if the contract allows them.
3. Start each independent case from the same clean baseline. For a retry, preserve the first attempt's state. Interrupt after the effect but before acknowledgement, then deliver the same input again. When approval matters, add a withheld-approval case.
4. Apply [Verify effects](../principle-verify-effects/SKILL.md). Compare the actual records and the final explanation separately. Locate the first divergent decision. If a fix is in scope, change one cause and rerun both the failing case and the control.
5. Report case, revision, expected and observed effects, verdict and evidence pointer. Separate simulated results from live observations. Add a regression case to the existing suite when it catches a real failure. Stop when the cases pass or the evidence runs out.

Example for a queued task with ID 17. A normal delivery completes task 17 once. An interruption after completion followed by redelivery must leave one completion for 17 and none for 18. A withheld approval must leave both unchanged.
