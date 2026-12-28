# Native DeepSeek adapter

Design proposal · [Custom providers](provider-runtime.md) · [Prompt caching](prompt-cache.md) · [Fabric compaction](cache-compaction.md) · [Routing](provider-routing.md)

**Use DeepSeek as the first native adapter for cache-sensitive tool loops.** Keep a generic compatible route available for approved proxies. Bind behavior to the configured protocol and model revision. An endpoint serving a similarly named model may implement different thinking, streaming or usage semantics.

## First supported slice

The [A7 binding and stream checks](read-path.md#stream-boundary) define the first qualification target. The synthetic framing test exercises the normalized boundary. The chosen live profile still needs to pass the checks below.

Support text, streaming chat completions, one complete validated tool batch, provider-reported prefix usage and cancellation. The [native DSH adapter](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-deepseek/README.md) is a behavioral reference. Use [the API contract](https://api-docs.deepseek.com/api/create-chat-completion) to verify fields for the pinned model before enabling a capability.

| Decision | Native behavior |
|---|---|
| Endpoint | Resolve the trusted route and append the chat-completions path exactly once. Resolve the key through the broker for this attempt |
| Thinking | Make the setting explicit when supported. Validate requested effort against the model profile. Reject unsupported combinations before dispatch |
| Tools | Generate one stable authorized schema snapshot. Preserve the provider call ID and its canonical Kaji mapping until every result is settled |
| Streaming | Request a usage-bearing stream when supported. Assemble content and tool deltas separately. Read usage alongside the last choice and its non-null finish reason before the terminal marker |
| Completion | Distinguish normal completion, tool request, length stop, refusal, interrupted stream and unknown outcome. Never execute partial tool arguments |
| Media | Start text-only. Require a separately qualified model, upload policy, byte budget and reference expiry handling before accepting images |

The streaming parser must handle a UTF-8 character split across reads, multiple SSE records per read, fragmented arguments and a final chunk with one choice and usage. The [DeepSeek API reference](https://api-docs.deepseek.com/api/create-chat-completion) puts usage on that last chunk before `data: [DONE]` even when earlier chunks omit it. Empty-choice usage tails belong to other compatibility profiles. Correlate deltas by choice and tool index. Parse each argument object once the call is complete. Reject duplicate IDs, missing names, oversized arguments or invalid sibling calls before committing a batch. Follow [the attempt reducer](providers.md#streaming-without-premature-execution) for cancellation and late frames.

## Tool-mode continuation

The [Zro loopback test](../../packages/kaji-runtime/src/model/deepseek/tests.rs)
uses the adapter's correction policy in both inspect modes. After a successful
lookup, an unissued handle or a correctable guest compilation error rejects
the entire batch. The next request pairs each original call with feedback.
Malformed JSON ends the turn with `invalid_call` after recording validated
usage. Neither batch dispatches a sibling. This synthetic exchange leaves
native DeepSeek qualification and reviewed capture replay open.

The [DeepSeek thinking guide](https://api-docs.deepseek.com/guides/thinking_mode) distinguishes requests that include `tools` from those that omit it. Under the documented thinking contract, a request carrying tools must return the full `reasoning_content` from earlier reasoned turns in that conversation, including turns that did not call a tool. Without tools the guide says the field can be omitted. This distinction affects context budgeting and whether an existing conversation can continue.

Treat required provider-native continuation fields as private adapter data. Keep visible assistant text, tool calls and results in the canonical journal. When the protocol requires private passback, scope it to the originating binding and the exact conversation lineage. Restrict retention to the approved mechanism and lifetime. Exclude it from shared memory, summaries, logs, guest values, phone views and cross-provider exports. The context planner needs a size estimate and an availability flag, never the underlying text.

If the operator disallows the required retention, preflight a supported non-thinking tool profile or a shorter-lived session with an explicit recovery boundary. Do not start a workflow promising uninterrupted durable continuation when its required state cannot survive restart.

## Compaction and switching

1. **Same binding, intact history.** Append committed tool results and replay all required protocol fields in their original positions. Measure the complete converted request before sending it.
2. **History folded.** Test whether the retained suffix is a legal conversation under the pinned contract. If it is, retain every required field for that suffix. If the continuation is indivisible, start a fresh provider conversation from the authorized [Fabric reconstruction](cache-compaction.md), settled evidence and current user request. Preserve the Kaji session and operation receipts. Record the transition and expect a possible cache miss.
3. **Lost private state or new account.** Do not fabricate missing fields. Use an approved fresh conversation when it preserves required context and all calls are settled. Otherwise pause and explain which compatibility requirement failed.
4. **Different provider.** Reconstruct from canonical visible entries only. Apply destination permissions, tool format and window limits. A destination that cannot represent required evidence is ineligible.

For a reported missing-passback error, verify the binding and request manifest before any retry. Treat it as a conversion error. Repeating the unchanged payload, dropping tools midway or rerunning the last edit would not repair the conversation.

## Cache usage

[DeepSeek's context cache](https://api-docs.deepseek.com/guides/kv_cache) is automatic. A matching prefix can be reused after construction, but the provider controls residency. There is no need to prewarm the cache with billable dummy requests. A cache miss still yields a new inference.

```json
{
  "prompt_tokens": 12000,
  "prompt_cache_hit_tokens": 9600,
  "prompt_cache_miss_tokens": 2400,
  "completion_tokens": 800
}
```

Normalize this example to 9,600 cache reads, 2,400 uncached input and 800 output. Total input occupies 12,000 tokens. No separate write counter is reported. When the documented fields are present, require hits plus misses to match prompt total. If only the total and one valid component are present, derive the other and mark provenance. If a compatible route also returns `prompt_tokens_details.cached_tokens`, check agreement and count the tokens once. Preserve inconsistent receipts for investigation and mark the disputed split unknown.

Use the model's pricing revision for cache reads, misses and output. Any reasoning count already included in output is diagnostic. Avoid adding it a second time. Record usage for unsuccessful attempts whenever supplied. Compare [DSH's translation](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-deepseek/src/translate.ts) with [Kaji's normalization rules](prompt-cache.md#measure-without-double-counting).

## Qualification

Adapt DSH's [SSE](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-deepseek/tests/sse.spec.ts), [serialization](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-deepseek/tests/serialize.spec.ts) and [usage](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-deepseek/tests/translate.spec.ts) scenarios into original Rust fixtures.

- Exercise a tool turn, a plain answer and another tool-enabled turn. Verify continuation requirements by position using synthetic placeholders.
- Interrupt after a partial tool object and after a completed edit. The first case dispatches nothing. The second preserves exactly one receipt.
- Force a fold and switch to a generic endpoint. Verify that no private adapter fields cross the boundary.
- Compare no-hit, partial-hit, missing-usage and contradictory responses. Correctness must hold with the cache entirely cold.

The [stream tests](../../packages/kaji-runtime/src/model/deepseek/sse/tests.rs)
check how the decoder counts a response over 1 MiB. Complete usage records
within the limit survive even when the next byte arrives in the same read.
A record that ends past the limit contributes no counts. Either way, the
response fails and the reservation remains unresolved. The
[Responses tests](../../packages/kaji-runtime/src/model/responses/tests.rs)
check that the same limit prevents release of a completed tool batch.

### Replay a reviewed SSE response offline

The [manual test](../../packages/kaji-runtime/src/model/deepseek/tests/replay.rs)
checks one redacted response at a time. Prepare the file outside
the checkout. Use a reviewed response body from an authorized synthetic
task. Exclude HTTP headers, credentials, private content and identifying
values. Keep consistent replacements for IDs and text across fragments.
Preserve UTF-8, line endings, event order, usage and terminal framing.

The first line is a JSON expectation derived independently from the
reviewed response. The remaining bytes are the SSE body through its last
blank line. This example is **synthetic**.

```text
{"revision":"deepseek-v4.1-flash-1214","guest":false,"request_bound_microusd":40000,"text":"café","calls":[],"usage":[10,3]}
data: {"id":"test","model":"deepseek-v4.1-flash-1214","choices":[{"index":0,"delta":{"content":"café"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":3}}

data: [DONE]

```

Use the approved request bound for the original run. Supply each call as
`[id, name, raw_arguments_string]` in order. Supply input and output totals
once or `null` for missing usage. The revision selects the pinned Zro route
or the dated native profile. A file may contain up to 2 MiB including the
expectation. The decoder's 1 MiB body and 64 KiB record limits still apply.

For a failed response, include the expected `failure` code and set `tools`
to match whether the original request offered tools. Set `calls` to `[]`
and `text` to the preview received before failure. A successful fixture
defaults to `tools: true` when the field is absent.

To check the provider's raw cache counts, include `cache` with the reported
`hits`, `misses` and `cached_tokens` fields. Omit missing counters. Use
`{}` for a usage report with no cache counts. Omitting `cache` checks only
the totals. Preserve discrepancies between counters.

For example, this synthetic Zro stream reports a cost above the request
bound. The missing completion marker leaves the request unresolved.

```text
{"revision":"deepseek-v4.1-flash-1214","guest":true,"tools":true,"request_bound_microusd":40000,"text":"ok","calls":[],"usage":[10,3],"cache":{"cached_tokens":7},"failure":"interrupted"}
data: {"id":"test","model":"deepseek-v4.1-flash-1214","choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}]}

data: {"id":"test","model":"deepseek-v4.1-flash-1214","choices":[],"usage":{"prompt_tokens":10,"completion_tokens":3,"prompt_tokens_details":{"cached_tokens":7},"cost":0.05}}

```

Appending `data: [DONE]` and a blank line changes the expected failure
to `cost_limit`. An interruption must end at a record boundary after
decoder progress. Empty streams, unfinished records, malformed events and
model mismatches cannot qualify as expected interruptions.

```sh
forge test --no-llvm-fallback --locked --offline -p kaji-runtime --all-features --lib \
  model::deepseek::tests::replay::reviewed_response -- --exact --ignored \
  < "$REVIEWED_RESPONSE"
```

Require exactly one passing test. The test checks previews, the outcome,
ordered calls and usage with the whole body and again one byte at a time.
It uses the normal decoder and terminal validation without resolving a key,
sending a request or running tools. It cannot establish capture provenance
or reconcile billing. Keep the input private. Record only the revision,
route, mode, review reference and pass or failure code in the run record.
