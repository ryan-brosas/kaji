# Agent loop and model providers

Design proposal · [Planning index](README.md) · [Context](context.md) · [Tool execution](code-mode.md) · [Offline Rust fixture](examples/providers/src/lib.rs) · [Credentials](credentials.md) · [Core harness](harness.md) · [Agent loop](agent-loop.md)

**Give every actor one durable conversation and make each provider request an identifiable attempt.** A user should be able to see which model is answering, stop it, change models and continue from the last completed work. The provider adapter translates requests and responses. The driver decides what happens next.

The [Rust provider runtime](provider-runtime.md) connects [custom routing](provider-routing.md), [native DeepSeek support](deepseek-provider.md) and [prompt caching](prompt-cache.md) to [Fabric-style compaction and memory](cache-compaction.md).

## A concrete failure and recovery

The lead is investigating duplicate reconnect events. Its first response requests a checked program. The program edits a test and returns receipt R7. During the next inference the provider rate-limits the request. The user is watching from a phone.

| Step | Durable state | What the user sees |
|---|---|---|
| 1 | Session S, turn 14, attempt A commits a tool call C | “Inspecting reconnect tests” and a live activity row |
| 2 | Dispatcher settles C against workspace W. Commit R7, the patch reference and tool result together | One completed change with an inspectable diff |
| 3 | Turn 15, attempt B receives a confirmed 429 before output. Persist failure, usage disposition and the retry decision | “Rate limited. Retry scheduled in 8 seconds.” The user can stop or switch |
| 4 | User selects an approved alternative. Cancel the timer, resolve the destination and rebuild the request from S through R7 | Preview account label, data destination, price and capability differences |
| 5 | Turn 15, attempt C sends the converted conversation including C and R7. B's late timer cannot submit another request | A new model badge and one continuous transcript. The test edit is never replayed |
| 6 | C finishes with an answer. Persist final usage and release the reservation | One final answer, cost across all attempts and an explanation of the switch |

If B had already streamed a sentence, keep that draft visibly interrupted. Ask before starting a replacement by default. The replacement gets a fresh draft and the committed history. Never splice two providers' prose together. A request whose acceptance or billing is unknown needs reconciliation or an explicit budget decision.

## Runtime contracts

A **run** processes one user request and its continuations. A **turn** produces one accepted assistant message and settles its tool batch, if present. An **attempt** is one outbound model operation for that turn. A tool call has its own stable ID, independent of a provider's wire ID. These IDs let us answer whether we are retrying inference, resuming an existing operation or dispatching a new effect.

| Component | Owns | Important restriction |
|---|---|---|
| Session driver | Single-writer state transitions, input queues, cancellation, next operation | Only the active driver epoch advances a session |
| Model catalog | Versioned route, protocol, model, limits, prices and capabilities | A display name alone never selects an endpoint |
| Route planner | Required capabilities, authorized alternatives, price and residency filters | Cannot widen project or actor grants |
| Account pool | Eligible accounts within a route, affinity, health, lease and cooldown | Account selection cannot silently change the model or organization |
| Credential broker | Credential resolution, refresh, revocation and authenticated transport | No secret in a guest, transcript, model request body or UI event |
| Protocol adapter | Convert history, encode request, parse frames, normalize terminal status and usage | One request attempt. No hidden failover or tool dispatch |
| Attempt reducer | Assemble ordered blocks, validate the terminal message and reject late events | Only a complete validated batch can produce dispatch intents |
| Retry policy | Classify a closed attempt and propose wait, repair, switch or stop | One budget shared across all retries and routes |
| Journal and outbox | Transactional events, next action, receipts and usage settlement | No network call inside a database transaction |

Use the existing [component model](components.md). Start with typed Rust factories for a replay adapter and one real protocol. Use a bounded Tokio channel for normalized events and a cancellation token per attempt. Keep protocol-specific types in the adapter. A possible object-safe interface follows. The type names illustrate responsibilities.

```rust
trait ModelAdapter: Send + Sync {
    fn prepare(&self, input: &TurnView, route: &Binding)
        -> Result<PreparedRequest, PrepareError>;

    fn stream<'a>(&'a self, request: PreparedRequest,
        transport: ScopedTransport, events: EventSink, cancel: CancellationToken)
        -> BoxFuture<'a, Result<(), TransportError>>;
}
```

`prepare` is pure and produces a request without credentials. `ScopedTransport` is bound to one approved endpoint and account. The driver associates the sink with a specific attempt. A successful stream must emit a terminal event. A transport error or channel close without one becomes an interrupted attempt. The reducer accepts only the first terminal transition.

## The driver loop

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Prepare: prompt or queued follow-up
    Prepare --> Streaming: reserve and record attempt
    Streaming --> Validate: authoritative final message
    Streaming --> Recover: error or unexpected EOF
    Validate --> Recover: incomplete or invalid batch
    Validate --> Tools: commit calls and intents
    Tools --> Waiting: needs approval or reconciliation
    Waiting --> Tools: authorized or resolved
    Tools --> Prepare: results committed
    Validate --> Idle: answer committed
    Recover --> Prepare: eligible retry or switch
    Recover --> Waiting: user decision required
    Waiting --> Prepare: authorized replan
    Streaming --> Stopping: cancel
    Tools --> Stopping: cancel
    Stopping --> Idle: effects accounted for
```

1. **Take input.** Deduplicate commands by caller and command ID. Serialize turns for each actor. Keep steering, follow-up, stop and model-change commands distinct. The CLI and Hub issue the same commands.
2. **Prepare.** Resolve the active branch, current grants, task requirements, actor binding and [context budget](context.md). Check affordability, acquire an eligible account and reserve the attempt's worst permitted cost. Persist the attempt ID, route revision, request manifest and next action before sending.
3. **Stream.** Publish provisional display events while accumulating typed blocks. A UI disconnect only detaches that subscriber. A stop command cancels the operation. Bound connection time, time to first meaningful event, idle interval and total wall time separately. Keepalives do not extend the hard deadline.
4. **Commit.** Compare the active attempt, session head and driver epoch. Atomically append the accepted assistant message, usage record and ordered tool intents or completion. A late terminal event loses this comparison. Keep aborted drafts out of future prompt reconstruction.
5. **Settle tools.** Dispatch only through the [host action path](code-mode.md). Independent reads may overlap. Match results to internal call IDs and project them in original call order. A failed tool is a result for the model. An uncertain external effect pauses conflicting work. A model retry cannot clear a tool intent.
6. **Continue.** Apply pending model changes and steering at the next safe boundary after the current batch. Steering arriving during long context preparation invalidates the unsent request. Check follow-ups only when the loop would go idle. A stop cancels waiting timers and blocks further admissions immediately.
7. **Recover.** On restart inspect the recorded next action. Pending tool receipts resume settlement. An unfinished inference needs an attempt decision. A completed answer needs only notification delivery. Never infer the next operation from the last text line.

If the user and provider finish simultaneously, serialize stop and commit against the same expected revision. If stop wins, late output cannot start tools. If the message committed first, cancel any undispatched intents and record explicit cancelled results. Reconcile already-started work before resuming.

## Streaming without premature execution

Normalize transport bytes in stages. Handle split UTF-8 characters and transport frames before parsing JSON. For SSE, handle multi-line data, blank-line boundaries, comments and protocol-specific terminal markers. Treat local JSON lines and streaming HTTP as distinct codecs. Cap frame bytes, accumulated block size, count of open calls and overall response size.

| Normalized event | Reducer behavior |
|---|---|
| Start | Bind transport request ID, actual model if known and response ID to the attempt |
| Text start, delta, end | Track a block by output index and content index. Coalesce display updates. Use the adapter's authoritative final text |
| Call start | Associate an item index with a provider call ID and tool name. If IDs arrive late, keep the provisional index private until resolved |
| Argument delta | Append to that call's bounded buffer. Partial parsing is optional for preview only |
| Call end | Freeze the complete arguments. Reconcile final snapshots without appending a second copy of accumulated deltas |
| Usage | Normalize cumulative versus incremental counters once per adapter. Preserve absent fields as unknown |
| Complete | Validate the entire response, its stop reason and every call against the pinned catalog |
| Failed, cancelled, incomplete or deferred | Record the reason. Dispatch nothing from this incomplete turn. A resumable deferred operation requires an authenticated provider locator |

The [DeepSeek adapter](../../packages/kaji-runtime/src/model/deepseek.rs)
checks the configured model and passes a digest of the first response ID
to the inspect owner. The owner commits [the response reference](../releases/inspect.md#match-a-provider-response-to-an-attempt)
against the prepared attempt before acknowledging it. The adapter holds
previews from that read until confirmation. Native streams can lack an ID.
Zro requires one. A separate transport request ID and a provider lookup
for deferred work remain open. The standalone editor has its own journal.

For example, `A.start → A.delta → B.start → B.end → A.end` still produces calls in A, B order. If A fails validation after B closes, neither runs. Even valid-looking JSON before a length stop is insufficient. Reject duplicate call IDs, conflicting final values and unsupported required blocks. Keep raw argument fragments bounded and private. Repeated provider events are deduplicated only by stable event identity. Identical text fragments can be intentional.

Use separate channels for lossy presentation and reliable state transitions. A slow phone may skip text frames and refresh from a draft snapshot. It must never miss a final result, approval or cancellation receipt. The Hub reconnect cursor is independent of a provider stream cursor. Do not issue another model request to repair a UI connection.

## Provider routes and authentication

Keep five selections distinct. For example a deployment can use an OpenAI-compatible protocol, a private endpoint, a particular model revision, a named team account and a regional data policy. Sharing a wire format does not imply the same capabilities, trust or billing.

Proposed profile shape, using symbolic IDs. Endpoint definitions and account enrollment live in trusted operator settings.

```toml
[actors.builder.model]
primary = "approved-a/code"
alternatives = ["approved-b/code"]
required = ["stream", "tools", "parallel_calls"]
automatic_switch = false
max_attempts = 3
max_wait_seconds = 30

[actors.reviewer.model]
primary = "private/review"
pin = "exact"
alternatives = []
```

The catalog binds provider, API family, endpoint identity, model ID and revision, context and response limits, input modalities, tool/schema support, cancellation, prices, cache accounting and replay restrictions. Unknown capabilities do not satisfy a hard requirement. A discovery response cannot extend the trusted endpoint allowlist. Record requested and actually served model separately. Reject an unapproved substitution before dispatching its proposed tools.

### Credential lifecycle

- **Enrollment.** Start with one explicit API-key reference from the trusted launcher or an OS credential store. Later add supported OAuth authorization-code flows with PKCE or device authorization using maintained libraries. Display account label, provider, tenant, scopes and expiry. Keep tokens out of project files and Hub payloads.
- **Resolution.** Bind the request to an authorized account before credential lookup. Resolve its configured source only. An explicit missing credential produces a targeted sign-in error. Never silently use another shell variable, another tenant or a repository-provided endpoint. Provide a redacted explanation of the selected source.
- **Refresh.** Coalesce refreshes per issuer, tenant and account. Re-read the credential generation after acquiring the lock. Replace rotated credentials atomically only if the generation still matches. A concurrent logout wins over a late refresh. On invalid grant pause for reauthorization. A confirmed expired credential permits one refresh and a fresh, budgeted attempt only if the provider rejected the original request before work began.
- **Transport.** Scope authentication to the configured origin, prevent credential forwarding on redirects and redact headers, provider bodies and endpoint query parameters from diagnostics. An SSH tools worker receives no model credentials. A remote driver uses its own broker binding or an explicitly approved hosted account.
- **Multi-account.** Lease one eligible account for the complete attempt, preserve affinity where required for continuation, and settle its outcome once. Track throttling at the level actually affected. A tenant-wide quota applies to the whole tenant. Never rotate accounts to evade provider limits. Changes of account, tenant or billing owner need an allowed policy and a compatible transcript.
- **Revocation.** Remove the account from new admissions immediately. Cancel outstanding requests where possible, invalidate account-bound cached continuations and retain only redacted audit facts. Never treat logout as proof that an external request stopped.

## Switch models without losing the session

A user may change one actor, future children or the profile default. Show that scope explicitly. Existing children retain their bindings unless addressed separately. An exact pin forbids automated substitution. A manual change supersedes the pin only after an authorized command. The proposed `/model` control and Hub picker use the same operation.

1. **Choose a boundary.** Queue a switch during inference or a tool batch. Show when it will take effect. “Stop and switch” explicitly interrupts the current request and settles its effects. Invalidate stale backoff timers by revision. Never change providers inside an open stream.
2. **Check the destination.** Verify endpoint, account, model capabilities, remaining budget, context size, required data classifications, regional restrictions and reviewer independence. Preview provider-visible data and price changes. Sending previously local code to an external API requires explicit permission under the project policy.
3. **Reconstruct from canonical entries.** Persist role, ordered visible blocks, stable call IDs, typed outcomes, artifact references and original provenance. Keep any permitted provider-native replay metadata in a separate versioned envelope bound to the account, protocol and model. Never expose private reasoning or opaque continuation data to another provider, actor or UI.
4. **Convert without editing history.** Remap call IDs consistently for the target, including result references. Preserve correlations across multiple calls. Reuse provider-specific response handles only within their documented scope. If a call lacks a result, recover the receipt or record a real cancellation. Never invent a successful result to satisfy a wire format.
5. **Rebudget.** Count the target's wire representation, including tool schemas and media. Fold optional history using the [context rules](context.md). If required evidence or modalities cannot be represented, offer a compatible model or an explicit alternative brief. Do not quietly drop screenshots, user restrictions or required attachments.
6. **Commit and continue.** Atomically record the new binding revision and conversion manifest after preflight succeeds. Preserve the session, leaf and active task. On preparation failure retain the prior binding and report why. The next attempt receives a fresh request ID. Recheck all tool permissions even when a previous provider already suggested the call.

A model switch does not move a workspace. A [workspace move](continuity.md) does not authorize a provider change. The Hub should show both dimensions. A history fork may also select a new model, but it remains a separate conversation.

## Retry and fallback policy

For an uncertain inspect request, the operator can
[review a replacement](../releases/inspect.md#review-a-replacement).
The same route and account remain pinned. Approval keeps the original
cost reservation and requires room for a fresh one. The
[loopback tests](../../packages/kaji-runtime/src/model/deepseek/tests/replacement.rs)
count native and Zro requests. They cover a second charge within the
limit and refusal at the limit. They cannot confirm provider billing.

The inspect driver retains a validated usage report when a stop or session
shutdown interrupts a DeepSeek stream. It commits the counts and the
reconciliation request together. The native and Zro
[loopback cases](../../packages/kaji-runtime/src/model/deepseek/tests.rs)
hold the stream open after the first preview. They check cache counts,
reported zeros and missing reports. Crash recovery still depends on
which revision reached disk.

An operator can [record late usage](../releases/inspect.md#record-late-usage)
against the original reservation. The journal checks the session cursor,
turn, attempt and report digest. [Replay tests](../../packages/kaji-runtime/src/journal/writer.rs)
check the receipt and totals across a checkpoint. The digest detects
reuse within one session. Authenticating a provider record and settling
the charge still require independent evidence.

The [inspect adapter](../../packages/kaji-runtime/src/model/deepseek.rs)
records HTTP 429 and a single numeric delay in the
[outstanding request](../releases/inspect.md#check-an-outstanding-request).
[Loopback tests](../../packages/kaji-runtime/src/model/deepseek/tests.rs)
check one POST per native and Zro case. A 503 with the same header leaves
the request uncertain without a 429 observation. A positive numeric
delay sets the earliest time for explicit replacement of that attempt.
The [owner test](../../packages/kaji-runtime/src/model/deepseek/tests/replacement.rs)
checks that early approval leaves the hold intact and sends no second
request. The [journal tests](../../packages/kaji-runtime/src/journal/writer.rs)
check the time boundary after reopen and preserve older approvals across
a checkpoint. Kaji relies on the host clock. No timer sends a request.
Provider rejection evidence, shared account limits, automatic wakeups
and approved fallback remain open.

Retry means another attempt on the same binding. Account failover changes the authorized account. Model fallback changes the model or endpoint. Each step requires a separately eligible candidate. The adapter reports typed facts such as response status, request acceptance, output observed, retry delay and usage certainty. The driver owns the decision, so SDK retries must be disabled or explicitly accounted for.

| Observation | Default action |
|---|---|
| Failed connection before any request was sent | Retry with bounded jitter if the deadline and budget permit |
| Confirmed rate limit before output | Honor a valid Retry-After. Persist a wake time. If beyond the wait budget, pause or consider a separately permitted alternative |
| Provider overload or 5xx | Retry automatically only with evidence of safe rejection or supported idempotent recovery. A 5xx alone does not prove non-acceptance |
| Expired credential, 401 | Attempt one supported refresh under the conditions above. Otherwise ask for sign-in |
| Permission denial, 403, exhausted quota or policy refusal | Stop and surface the cause. Do not route around a refusal or change billing identities |
| Context overflow | Rebuild once with a smaller optional projection after confirmed rejection. If required content cannot fit, ask for a compatible model |
| Invalid tool schema or malformed request | Report the adapter/configuration error. Do not retry identical bytes or weaken required validation |
| Length stop, invalid arguments or empty completion | No calls from that batch. If allowed, create a separately bounded correction attempt with a diagnostic. Never treat missing arguments as an empty object |
| Partial text then disconnect | Mark the draft interrupted. Resume only with a supported cursor and verified event continuity. Otherwise offer regeneration with cost disclosure |
| Provider accepted request but response lost | Query the provider locator if supported. Hold the reservation until reconciled. No blind retry |
| User stop or revoked access | Cancel remaining work and timers. No automatic fallback |
| Tool already dispatched | Resolve the recorded outcome through the dispatcher. Inference fallback cannot reissue that operation |

**Proposed starting defaults.** Three total attempts per turn including the first request, repairs and alternative routes. A 30-second aggregate automatic wait budget. Without an explicit server delay, draw uniformly from zero to the smaller of eight seconds and `500 ms × 2^retry_index`, starting at index zero. Persist the chosen wake time and next attempt ordinal before sleeping. Never shorten a provider's requested wait to fit a local cap. Apply the earlier root deadline and reserve cost before each send. A restart must not reset these limits.

Automatic model fallback starts disabled. When enabled, use a finite ordered list and require all of the following.

- The actor has no exact pin. The failure is eligible and there is no unreconciled operation, refusal, partial output or stop request.
- The destination is already authorized for the data, tenant, price limit and operator policy. Required capabilities and independence constraints hold.
- The converted request fits with response headroom. Required evidence and tool history survive conversion.
- The route is healthy, has not already failed in this chain and has capacity. The root attempt and spend budgets allow another request.

If no route qualifies, show a concrete reason per candidate and let the operator decide. Persist the selected route, trigger and whether the override lasts for one turn or the session. A one-turn override should not permanently rewrite a profile. For recurring outages, maintain bounded cooldowns by route and account. Permit a limited recovery probe only from authorized work.

### Usage and observability

Record usage by actor, turn and attempt, including interrupted and failed attempts. Distinguish input, output, cache reads, cache writes and provider-specific subsets. Avoid charging reasoning or cached tokens twice when a protocol includes them in totals. Track actual, estimated and unknown separately. Store the pricing revision and currency. Release unused budget only when the receipt permits it.

For the Hub expose current model, redacted account alias, time to first text or call, most recent useful progress, retry countdown, cancellation status, fallback explanation and cumulative cost. Keep raw provider frames out of normal telemetry. Debug captures require explicit opt-in, bounded retention and redaction.

## Reuse map

| Pinned source | Reuse in Rust | Decision for Kaji |
|---|---|---|
| Pi AI [event and usage types](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/ai/src/types.ts), [Responses assembler](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/ai/src/api/openai-responses-shared.ts) and [stream tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/ai/test/event-stream.test.ts) | Port indexed block, final snapshot, usage and termination examples into sanitized fixtures | Require a successful response boundary before dispatch |
| Pi [agent loop](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/src/agent-loop.ts) and [tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/test/agent-loop.test.ts) | Steering, follow-ups, tool batches and length-stop behavior | Persist next actions and fence stale attempts with session ownership |
| Pi AI [message conversion](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/ai/src/api/transform-messages.ts) and [handoff tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/ai/test/cross-provider-handoff.test.ts) | Test model-specific blocks, call ID mapping and unsupported media | Preserve the original transcript. Resolve missing results from recorded state before conversion |
| Pi AI [auth resolution](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/ai/src/auth/resolve.ts) and [OAuth tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/ai/test/oauth-auth.test.ts) | Credential types, explicit sources and renewal fixtures | Host-owned broker with scope checks and logout fencing |
| DSH [Pi AI adapter](https://github.com/ryan-brosas/deepseek-harness/tree/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-pi-ai/src) and [mock server](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-pi-ai/tests/mock-server.ts) | Separate catalog, auth, conversion, stream and replay responsibilities. Adapt provider fixtures | Keep the versioned replay envelope separate from canonical visible messages |
| DSH [retry policy](https://github.com/ryan-brosas/deepseek-harness/tree/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-retry) and [credential sources](https://github.com/ryan-brosas/deepseek-harness/tree/31156978c1a7188c458fe4d560c7699e07af1edf/packages/credentials/credentials-local) | Closed-attempt retry decisions, durable backoff and observable credential precedence | No unbounded retry mode or implicit project credential selection |
| [DSH Multiprovider companion](https://github.com/monotykamary/dsh-multiprovider/tree/6ef17bf537da23ddd5054c1505e0e00341da5e43/src) and [service tests](https://github.com/monotykamary/dsh-multiprovider/blob/6ef17bf537da23ddd5054c1505e0e00341da5e43/tests/service.spec.ts) | Account leases, affinity, failure classification, cooldown and settlement | Keep account selection separate from model routing. Restrict alternatives to authorized pools |

These are TypeScript references. Prefer porting behavior tests and comparing normalized traces. Keep Pi AI as an optional development reference for the same sanitized fixtures. A temporary adapter process could extend coverage during evaluation, but the first native Rust path should work without Node. Follow the [upstream import policy](upstream.md) before copying code or test material.

## Implementation sequence and evidence

The [Responses recording reader](../releases/recordings.md) covers the
offline part of step 2. [Loopback HTTP tests](../../packages/kaji-runtime/tests/responses.rs)
split a Unicode response and deliver each body byte separately. Direct
and guest fixtures require the same exact excerpt and verify reported
usage. [Decoder tests](../../packages/kaji-runtime/src/model/responses/tests.rs)
exercise strict prefixes, reverse completion, cancellation and conflicting
snapshots. Live transport and credential handling for this protocol remain open.

The [Messages reader](../releases/recordings.md#replay-anthropic-messages)
covers part of step 3. [Decoder tests](../../packages/kaji-runtime/src/model/messages/tests.rs)
split every byte boundary and reject broken sibling calls. The same
downstream tests alternate recorded Responses and Messages in both orders.
Each run settles a search and a read once, checks the exact excerpt and
its citation, and accounts for three attempts.

The [offline preview](../releases/inspect.md#preview-a-provider-request-format)
renders the resulting question, tools and complete call groups in either
request format. The tests check the cited text, tool names, pairing and
repeatable bytes after the loopback server stops. Each preview assigns
IDs by group and position. It leaves the original journal and attempt
count unchanged. [Renderer tests](../../packages/kaji-runtime/src/context/project/preview.rs)
cover sibling results arriving out of order, reused IDs, failed calls
and byte limits. [Branch tests](../../packages/kaji-runtime/tests/context.rs)
check earlier answers and isolate a new branch from sibling questions
and stale evidence. Foreign cursors fail. Images, provider-only metadata,
live submission, authentication and retry recovery remain open.

1. **Replay first.** Define the canonical entry types and reducer, then test recorded normalized events, steering and cancellation with a fake clock. Use the same driver for terminal, JSON and Hub.
2. **One native protocol.** Start with OpenAI Responses as the proposed fixture target. Use a local HTTP server that splits UTF-8, SSE frames and JSON across arbitrary boundaries. Exercise final snapshots, missing terminals, cancellation and usage before an opt-in live call with an authorized account.
3. **Second protocol.** Add Anthropic Messages to force a real cross-protocol conversion. Test A → B → A with a completed tool batch, image, edited branch and provider-only metadata. Require stable canonical IDs and zero duplicate dispatches.
4. **Authentication and switching.** Simulate twenty actors refreshing one expired credential, then logout during refresh. Require one refresh operation, no credential resurrection and no secret in logs. Race stop against completion and manual switching against a retry timer.
5. **Fault recovery.** Crash after request intent, after provider acceptance, after tool intent and after receipt. Exercise partial output, duplicate terminal events, quota exhaustion and smaller destination windows. Assert spend reconciliation, no stale dispatch and one logical answer.
6. **Expand coverage.** Add compatible endpoints and local models using a tested capability matrix. Measure time to first event, time to useful answer, successful tool batches, switch failures, rate-limit waits, total spend and repeated effects. Enable automatic fallback only after negative policy cases and real cross-provider conversions pass.

Run the [offline fixture](examples/providers/src/lib.rs) from the repository root.

```sh
forge test --no-llvm-fallback --locked --manifest-path docs/planning/examples/providers/Cargo.toml --target-dir target/providers
```

The fixture assembles normalized events and returns raw argument strings in declaration order on a successful finish. The caller validates the complete batch before dispatch. Tests cover interleaving, bounds, invalid siblings, duplicate IDs, interrupted and late events, required capabilities and restricted fallback. The [complete loop experiment](complete-loop.md#run-the-experiment) uses the same assembler with a SQLite journal and checked Rust calls. Real SSE decoding, credential refresh and live inference still require separate qualification.
