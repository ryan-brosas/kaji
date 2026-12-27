---
name: principle-verify-effects
description: Check actual state when an agent or automation claims a write, retries an action or resumes after interruption.
---

# Verify effects

Before a write, name the record, the expected change and what must stay untouched. Afterward, read the authoritative state independently. Compare identifiers and counts as well as values. A successful response can describe the wrong record.

- **No effect expected** — If approval is absent or work was cancelled, verify no change occurred.
- **One effect expected** — Match the original request to exactly one result. Check adjacent records for accidental writes.
- **Completion unknown** — Reconcile the original operation before retrying. If state cannot be observed, report the uncertainty and stop writes.

For example, a worker can report one ticket while a retry has opened two. Read the tracker by the original request ID before accepting the claim. Keep private details out of the report.
