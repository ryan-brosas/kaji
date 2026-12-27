---
name: fleet-triage
description: Diagnose a missed schedule, growing backlog, stalled Codex worker or unverified fleet completion from existing records. Read-only.
---

# Fleet triage

Trace one expected run. Use authorized records only. Never claim, restart, acknowledge, cancel or repair a job during diagnosis.

1. Establish the repository, trigger, expected time and time zone, allowed delay and observation time. Confirm the trigger was enabled for that interval. If the only evidence is a proposed schedule, report activation unknown.
2. Match the event ID and target revision across delivery, queue, claim, attempt, step result, verification and acknowledgement. Separate attempts. Compare with one nearby successful run if available. Record the last confirmed transition and the first missing or contradictory observation.
3. Use the narrowest finding supported by the evidence.

| Observation | Finding and next check |
|---|---|
| Due time plus allowance passed, no event in complete trigger history | Missed trigger. Check schedule changes and delivery history. |
| Event queued, no claim | Waiting. Check oldest pending age, capacity and explicit holds such as exhausted budget. |
| Step deadline passed without a result or declared wait | Suspected stall. Compare worker status, latest step and any declared wait. Heartbeats alone cannot prove progress. |
| Explicit error or cancellation | Report that terminal result and the last verified step. Check for later attempts. |
| Success reported, evidence missing or for another revision | Unverified. Locate the matching artifact and acceptance result. |
| Verified effect, acknowledgement missing | Check the authoritative receipt using [verify effects](../principle-verify-effects/SKILL.md) before considering recovery. |

Missing access, truncated history or conflicting timestamps leave the affected transition unknown. An expired claim cannot prove a worker stopped. For a backlog, sample the oldest affected event and a recent success. Keep unrelated jobs separate.

Return the event and attempt, observation window, last verified progress, finding, evidence pointer and next read-only check. Omit payloads and private logs. Leave any authorized recovery to [fleet-run](../fleet-run/SKILL.md) after ownership and effects are settled.
