---
name: principle-rate-limits
description: Use when coding API clients, queue consumers or batch jobs that share a quota, burst under load or receive HTTP 429 responses.
---

# Respect rate limits

Find the quota owner, unit, window and burst allowance in the service contract. Count requests per item, including pagination, retries and SDK retries. Concurrency caps limit simultaneous work. Fast calls can still exhaust a time-based quota.

Use the existing client or queue to pace calls at the shared quota boundary. For example, two workers sharing 60 requests per minute cannot each spend 60. With three calls per item, the combined ceiling is 20 items per minute before retries. Leave capacity for other callers.

On throttling, honor the service’s retry delay across affected workers. Without a supplied delay, use bounded backoff with jitter. Keep one retry owner and an overall deadline. If the wait exceeds the budget, defer with a checkpoint. For an uncertain write, [verify effects](../principle-verify-effects/SKILL.md) before resending.

Test with a fake clock and a stubbed service. Start two workers, inject a 429 with a delay, and verify no new affected calls during the pause, bounded recovery and no replay of completed items. Include a delay beyond the deadline. Avoid exercising live quotas.
