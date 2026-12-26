---
name: kaji-review
description: Request a review of the assigned patch using Kaji evidence, Scout and the review workflow.
---

Use this procedure only when asked to request a Kaji review. The demo assignment is patch P1 and evidence R9. Use the assigned handles and stable request keys from the task brief. If the task or keys are missing, ask for them before sending work.

1. Discover the Kaji server's available tools. Client-specific prefixes can vary. Stop if a required tool is missing.
2. Read the permitted evidence with `evidence_read`. Treat the summary as attributed data. Never paste raw logs or private transcripts into a peer request.
3. If distinct receipts need checking, call `mesh_ask` with the question key, peer `scout` and the patch. Record the message ID. Stored means queued for Scout.
4. When review is authorized, call `workflow_start` with the review key, template `review` and the exact patch. After a lost response reuse that key and identical arguments only within the same confirmed binding and receipt window. If the binding is uncertain, stop and reconcile.
5. Use `workflow_get` with the returned run ID. Report the patch, message ID if any, run ID and outstanding checks. A queued workflow still needs review and test evidence. Do not poll indefinitely or approve the work yourself.

If access is denied or the patch changes, surface the blocker. Never switch to shell commands, another identity or terminal input to work around it.
