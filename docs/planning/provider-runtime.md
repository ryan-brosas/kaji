# Custom model providers for the Rust harness

Design proposal · [Agent loop](providers.md) · [Routing](provider-routing.md) · [DeepSeek](deepseek-provider.md) · [Prompt cache](prompt-cache.md) · [Fabric compaction](cache-compaction.md)

**Let an operator add a compatible API through configuration.** Keep a native DeepSeek adapter for behavior that needs protocol-specific handling. Both routes use the same agent loop, accounting and memory. A session should be able to move from a public API to an approved company endpoint without replaying a completed edit.

## What an operator configures

The following TOML sketches trusted operator settings. A route names a deployment. A model alias refers to an entry on that route. The actor's binding uses `route/alias`, so model names containing slashes stay inside `wire_id`. The private model limits are illustrative.

```toml
[providers.deepseek]
adapter = "deepseek-chat"
base_url = "https://api.deepseek.com"
credential_ref = "team/deepseek"
cache = "automatic-prefix"

[providers.deepseek.models.code]
wire_id = "deepseek-v4-flash"
capabilities_from = "pinned-deepseek-catalog"

[providers.company]
adapter = "openai-chat"
base_url = "https://gateway.example.com/v1"
credential_ref = "team/company"
cache = "unknown"

[providers.company.compat]
instruction_role = "system"
output_limit_field = "max_tokens"
stream_usage = false

[providers.company.models.review]
wire_id = "internal/code-review-v2"
context_tokens = 65536
max_output_tokens = 8192
features = ["stream", "tools"]

[actors.builder.model]
primary = "deepseek/code"
alternatives = ["company/review"]
required = ["stream", "tools"]
automatic_switch = false
```

A local model server can use another `openai-chat` route. Allow a keyless connection only through an explicit trusted local policy. Resolve loopback relative to the process sending the model request. After migration, a worker's `localhost` can point to a completely different service. Keep inference at the authorized gateway unless a new binding passes the same checks.

## Two ways to add a provider

| Design | Adding a new deployment | Where behavior lives |
|---|---|---|
| One adapter per endpoint | Implement another adapter even for the same protocol | Each deployment owns its own conversion and streaming code |
| Typed protocol adapters plus route profiles | Register a profile for supported protocols. Add a Rust adapter only for new wire semantics | Adapter owns protocol translation. Profile owns endpoint, compatibility flags and catalog |

Choose the second approach. DSH exposes [a native DeepSeek route](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-deepseek/README.md) alongside [configured Pi AI profiles](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-pi-ai/README.md). Keep the independent route IDs and explicit compatibility settings. Translate behavior and fixtures into Rust. The local harness should run without a TypeScript service.

Reuse [Kaji's existing ModelAdapter boundary](providers.md#runtime-contracts). Start with compiled component factories. A new protocol implements request preparation, event translation, usage normalization and any required continuation handling. Keep SDK-specific response types inside the adapter. An endpoint change never loads executable code from the workspace.

## Resolve one attempt

1. **Validate a catalog revision.** Reject duplicate IDs, unsupported protocols, unknown compatibility fields, ambiguous path joins and missing model limits. Resolve a model against a pinned catalog or explicit entry. Unknown capabilities cannot satisfy required features. Keep the last valid revision active if a reload fails.
2. **Resolve the route.** [Select an eligible binding](provider-routing.md), then pin endpoint identity, protocol version, account scope, model revision, data policy and pricing revision. Resolve secrets only inside the credential broker. Reject redirects to unapproved origins. Repository configuration can select an allowed alias but cannot introduce a new credential destination.
3. **Prepare the view.** Read the branch and policy at a consistent cursor. Ask the [Fabric-style compactor](cache-compaction.md) for a legal view if necessary. Render the selected tool schemas and provider-specific messages. Count the encoded request, including attachments, response reserve and required continuation fields.
4. **Stream once.** Emit indexed deltas and a terminal outcome through a bounded channel. Preserve the distinction between a complete message, a refused request and an interrupted attempt. Accumulate tool arguments until the whole assistant response validates. The driver alone decides dispatch and retries.
5. **Commit evidence.** Record requested and served model, profile revision, source manifest, tool correlations, usage and binding revision. Keep credentials and private continuation material out of visible messages and diagnostic dumps.

A generic route can override known protocol differences such as the instruction role, output-limit field, streamed usage support and tool-ID restrictions. A gateway requiring a different authentication exchange, nonstandard event framing or novel continuation semantics needs a reviewed adapter. Keep model discovery advisory. A model list proves neither feature support nor permission to transfer project data.

## Delivery sequence

| Slice | Acceptance check |
|---|---|
| Profiles and catalog | Load two routes with the same model name but different credentials and schemas. An invalid reload leaves both previous bindings intact |
| Generic adapter | Exercise a mock OpenAI-compatible server with a custom base path, absent usage, split tool arguments, cancellation and a rejected compatibility setting |
| Native DeepSeek | Run [protocol cases](deepseek-provider.md) and compare cache accounting against known usage records |
| Context and routing | Compact twice, change models and resume. Preserve one receipt for the original edit and prove that no route receives private material from its predecessor |

The [existing Rust provider exercise](examples/providers/src/lib.rs) supplies normalized event and decision cases. Extend its coverage before advertising these profiles as usable CLI configuration.
