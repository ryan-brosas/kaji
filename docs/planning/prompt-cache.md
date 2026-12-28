# Stable prompts and cache accounting

Design proposal · [Provider runtime](provider-runtime.md) · [DeepSeek](deepseek-provider.md) · [Compaction](cache-compaction.md) · [Routing](provider-routing.md)

**Preserve the longest correct prefix of each request.** The provider decides which tokens it can reuse. Kaji can control request construction, measure actual reuse and explain where two requests diverge. All model calls must remain correct when the remote cache is cold.

## Separate the caches

| Layer | What may be reused | What invalidates it |
|---|---|---|
| Provider prefix | Provider-managed processing of matching input tokens | Provider eviction or the first changed token. Model, account and deployment changes may also prevent reuse |
| Local assembly | Immutable authorized blocks and encoded schemas | Changed source, policy, prompt, catalog, schema or adapter revision |
| Token estimates | Counts for an exact representation | New tokenizer, model, framing, media transformation or estimator |
| Attachments | Approved bytes or a provider-local file reference | Changed digest, transformation, audience, endpoint, account, expiry or deletion |
| Memory projection | Deterministic view and recall index | Branch, correction, lineage, permission, retention or compactor changes |

Keep account affinity in the route planner. A warm prefix never substitutes for a fresh assistant response, approval, tool receipt or authorization check. Begin with deterministic assembly and measurements. Add local caching only where profiling justifies the retained data and invalidation cost.

## Assemble one request

The [context builder](context.md#building-one-model-request) freezes the branch and authorized inputs. The adapter then serializes them in its supported order. In this example, each tool step extends the previous request.

```text
A   instructions | tools | project | earlier turns | user
B   instructions | tools | project | earlier turns | user | call 1 | result 1
C   instructions | tools | project | earlier turns | user | call 1 | result 1 | reply | follow-up
```

1. Render fixed instructions from versioned templates. Keep trace IDs, timestamps, latency and worker health outside model-visible text unless required for the decision.
2. Select authorized tools first. Order them by stable ID and use deterministic structured serialization. Preserve array order, message order, original tool arguments and protocol-required identifiers. Never sort free text, move a user correction earlier or retain a revoked tool for a hit.
3. Pin relevant project guidance and the active fold. Append settled assistant and tool records as complete groups. Keep volatile deltas near the current request when allowed by role semantics. The actual API may render tools before messages.
4. Freeze attachment variants and tool-result previews. Reuse committed bounded output. If a live file changes, append an explicit new observation and invalidate any claim that depended on the old revision.
5. Validate the final wire shape and window. A model switch, permission downgrade or [Fabric fold](cache-compaction.md) can legitimately change an earlier segment. Start a new comparison baseline when its scope changes.

For code mode, expose a small, stable guest execution schema and a versioned, permission-filtered capability catalog. Avoid embedding a new roster of actors or every MCP description in the system prompt on each tool call. A change to actual capability visibility must take effect immediately.

## Explain the first change

Retain a restricted manifest of ordered segment IDs, source versions, scoped digests, estimated counts, serializer version and adapter-owned continuation presence. Partition comparisons by project incarnation, audience, binding, endpoint, account scope and model revision. Require fresh authorization even on local cache hits. Keep private replay data, credentials and raw prompts out of observability events.

Compare ordered segments until the first difference. Report an explanation such as `tool schema changed`, `history folded`, `attachment renewed`, `binding changed` or `stable extension`. This is a debugging estimate. Provider tokenization and internal chat templates can change the actual common prefix. Never equate matching JSON bytes with a billed hit.

A branch can reuse authorized immutable parts of its ancestry. A fork does not gain access to siblings. After a move, restore the segment manifest only when approved and recompute the current request. A changed workspace or account can require a new baseline. No checkpoint ever includes the provider's own cache.

## Measure without double counting

The [DeepSeek adapter](../../packages/kaji-runtime/src/model/deepseek/sse/wire.rs)
preserves cache claims on validated usage, including failed attempts.
The [shared reducer](../../packages/kaji-runtime/src/session/cache.rs) derives
a missing component only when all supplied counters agree. [Session
usage](../releases/inspect.md#check-session-usage) and [work usage](../releases/work.md#check-work-usage)
partition reported input. The [checkpoint test](../../packages/kaji-runtime/src/journal/writer.rs)
mixes 50 reports with zeros, omissions, partial splits, duplicates and
disputes. The 5,000 input tokens split into 1,400 cached, 1,600 uncached
and 2,000 unclassified. Thirty reports were classified. Ten disagreed.
The [loopback tests](../../packages/kaji-runtime/src/model/deepseek/tests.rs)
also preserve contradictory counters across truncation and cost rejection.
This provides offline accounting evidence. Segment manifests, live hit
rates and invoice comparisons remain open.

Normalize each receipt into disjoint input categories and preserve missing data. Some providers include hits in total input and others expose writes separately. The adapter translates the provider's documented definitions. If usage is absent, mark it unknown. Do not report zero hits or assume a discount.

```text
known_input = uncached_input + cache_read + separately_billed_cache_write
read_share  = sum(cache_read) / sum(known_input)
actual_cost = sum(category_tokens × matching_price_per_token)
```

Compute the ratio only across comparable requests with known input and hit counts. Show the fraction of attempts covered. Use a single pricing revision per receipt and checked fixed-point units. Show estimated savings only when an uncached comparison price exists for the same route. Account for write premiums, failed attempts and retries. Count all input against the context window.

Example for two DeepSeek receipts with 10,000 and 2,000 prompt tokens and 8,000 and 0 hits respectively. Combined cache-read share is 8,000 / 12,000, or 66.7%. Averaging the per-request percentages would give a misleading 40%. A third request with no usage changes coverage to two out of three and leaves the measured ratio unchanged.

## Evidence

Adapt DSH's [multi-turn cache check](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/core/agent-loop/tests/request-cache.e2e.ts). In offline tests, compare the rendered request before and after a tool call, follow-up, new permission, compaction and provider change. Inject receipts with known hits, zero hits, contradictory counts and missing fields.

For a separately authorized live evaluation, compare workload-matched runs with stable and intentionally varied prefixes on synthetic data. Record hit tokens, first-token latency, billed cost, model revision and tool correctness. Do not require a hit on every call. [DeepSeek documents best-effort caching](https://api-docs.deepseek.com/guides/kv_cache).
