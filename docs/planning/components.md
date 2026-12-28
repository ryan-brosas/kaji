# Component architecture for Kaji

Proposed Rust design · [System design](design.md) · [Hub components](hub.md) · [Runnable ownership example](examples/composition.rs) · [Plugin authoring](plugins.md)

**One host assembles components. One dispatcher executes actions.** The driver, model, session store, tools, agent scheduler, guest executor and terminal can each be selected by a profile. The part that stays fixed is the contract for resolving, constraining and disposing of them.

The most useful precedent is [dsh-fabric's adaptation report](https://github.com/monotykamary/dsh-fabric/blob/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/ADAPTATION_SWEEP.md). It explicitly leaves lifecycle to Cordis and tool execution to DSH. Its [bundle patch](https://github.com/monotykamary/dsh-fabric/blob/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/cordis.patch.yml) replaces the code runtime and compaction implementations. Model-facing mesh tools mount only in the Fabric preset. Kaji can capture this arrangement in Rust by composing implementations before a session starts.

## 1. What a component author writes

Consider a repository search tool. The author needs a workspace, a typed request and a place to register an action. They should never need to load the profile, find an SSH client, inspect a global service locator or implement shutdown ordering.

```rust
// Proposed author API. These signatures illustrate the design.
struct SearchDeps {
    workspace: Arc<dyn Workspace>,
}

fn mount_search(deps: SearchDeps, stage: &mut Stage) -> Result<()> {
    stage.action::<Grep>(Search::new(deps.workspace))?;
    stage.guide(Grep::KEY, "Use bounded search before reading whole files.")?;
    Ok(())
}
```

`Grep` declares stable name, version, argument and result schemas and effect class. `Search` implements the handler. `Stage` owns the unpublished registration. The supervisor derives model guidance, tool declarations, guest bindings and dispatch entries from that same registration. Duplicate names fail before publication. If a user disables search, its prompt text and callable surface disappear together.

Three distinct identifiers prevent a common design mistake.

| Identifier | Example | Purpose |
|---|---|---|
| Instance ID | `review.files` | Stable profile row for configuration, diagnostics and replacement |
| Service contract | `workspace/v1` in scope `review` | Internal dependency that provides typed Rust methods |
| Action reference | `pi.grep@1` | Operation made visible to approved callers, with wire schemas |

A service can exist without a public action. A scoped credential handle is an example. A component can contribute multiple actions without owning the dispatcher. A guest can request an action without obtaining the service that implements it.

## 2. Translate Cordis concepts deliberately

| Cordis or DSH mechanism | Rust realization | Rule |
|---|---|---|
| `ctx.plugin` and a fiber | A mounted instance with ID, activation epoch, cancellation token, children and cleanup stack | A component instance is a lifetime, not a thread or Tokio task |
| `inject` and `ctx.provide` | Typed constructor parameters and a profile-selected factory | Resolve required bindings before activation. Report the full dependency chain |
| `ctx.isolate` | An explicit scope ID on each binding, inherited or shadowed by a child | An isolated slot must never fall back to the parent when its provider fails |
| `ctx.intercept` | A typed decorator such as `MeteredModel` or `ReadOnlyWorkspace` | Apply to the consumer's binding. Never mutate a shared parent implementation |
| `ctx.effect`, listener disposal | Host-owned cleanup records, task supervision and explicit async close | Register cleanup as soon as a resource is acquired. Drop can signal cancellation but cannot await cleanup |
| `ctx.on`, `parallel`, `serial`, `waterfall` | Distinct observation, query and middleware contracts | Notification order cannot accidentally become authorization policy |
| Profile, bundle, patch | Data-only profile assembled from named compiled factories | Resolve config and validate it before effects. No executable YAML or arbitrary library paths |
| Fabric committed view | An immutable per-turn catalog and a lease on its resources | Visibility is stable for a turn. Permission can still be revoked |

### Prefer typed fields while the product is small

Start with a handwritten composition root. Each slot takes a factory for one trait. A profile selects `workspace.ssh` in a table of **workspace factories**. It cannot accidentally select a model adapter. Factories parse their own versioned config into typed structs and receive only the dependencies they need. The host constructs `SearchDeps` from the resolved workspace. This supports runtime selection of compiled components without a general-purpose dependency injection framework.

For heterogeneous collections, use a narrow object-safe boundary. A typed action has associated `Input` and `Output` types. A generic adapter validates and decodes a wire value, calls the typed handler, validates and encodes the result. Store `Arc<dyn ErasedAction + Send + Sync>` only in the catalog. Rust services continue to exchange native types. For dynamically dispatched async methods, use a boxed `Send` future with an explicit borrow lifetime or `async_trait` at this boundary. Keep static dispatch inside a component.

If independently authored bundles eventually introduce new service types, add a typed key trait with an associated interface. Internally index by `(ScopeId, TypeId::of::<Key>())` and downcast only inside the resolver to the stored `Arc<Key::Interface>`. Use distinct key types for two services with identical signatures. Expose a restricted dependency set to the factory. Never serialize `TypeId`, type names, pointers or Rust vtables. Use stable versioned strings and schemas for remote protocols. Defer this registry until there is a real service the typed fields cannot express.

## 3. Resolve two graphs

```text
Ownership tree                         Dependency graph (consumer → dependency)

host                                   search → workspace
  project                              shell → workspace
    lead session                       driver → model, context, dispatcher
      reviewer run                     context → session log, skills
        guest execution                team tools → scheduler → launch queue
    independent durable teammate       worker → session factory
```

The tree answers who cancels and disposes a resource. The graph answers what must be ready first and what must be rebuilt after a change. A child ending must not close a model pool shared with its parent. A durable teammate belongs to the resident supervisor from admission onward. A transcript link to the lead does not make it a child of the terminal's cancellation token.

**Example profile**, illustrative syntax only.

```toml
[profile.dev]
bundles = ["conversation", "workspace-tools", "fabric", "teams", "terminal"]
model = "model.primary"
workspace = "workspace.local"

[profile.reviewer]
extends = "dev"
remove = ["teams", "terminal"]
workspace = "workspace.ssh"
target = "review-box"
actions = ["pi.read", "pi.find", "pi.grep"]
```

Resolve the base first, apply explicit removals and replacements, then intersect action requests with parent grants and target capabilities. In this example `actions` lists allowed inner operations. The Fabric bundle supplies the outer program tool with only those bindings. The reviewer cannot launch another reviewer. SSH failure leaves the reviewer unavailable. The lead keeps its local workspace.

1. Expand trusted bundles in declared order. Reject inheritance cycles, unknown settings, duplicate IDs and implicit replacement of exclusive services. Ordered collections such as guards accept multiple contributors with deterministic tie-breaking by ID.
2. Resolve each service in its declared scope. Bind files and processes to the same workspace identity. Reject a long-lived component retaining a shorter-lived dependency. Inject a scoped factory when it must create a short-lived resource on demand.
3. Validate requirements and action collisions before setup. Reject required cycles in shipped profiles. Fabric can keep late-bound components waiting. For Kaji, reserve waiting for explicitly enabled dynamic discovery. Optional bindings resolve to a fixed `Option` for this activation.
4. Order activation by dependency. Record each instance's resolved configuration and dependency generations. The later reload implementation can rebuild only the changed instance and its transitive consumers. Start with complete per-scope reconstruction.
5. Expose a redacted `kaji doctor --explain pi.grep` showing profile, scope, owner, chosen workspace, grants, missing capability and configuration origin. A disabled action should be explainable even when it is absent from the model catalog.

### Compiled session bindings

The [local owner](../../packages/kaji-runtime/src/driver/mod.rs) resolves two
typed slots before starting the memory writer or acquiring the disk writer.
The driver needs a model and the model needs a workspace. The
[resolver](../../packages/kaji-runtime/src/composition.rs) reports a missing
slot with its path from the driver. A workspace that requires the model
would close the cycle `driver -> model -> workspace -> model`. These are
internal diagnostics. Session callers receive `Denied`.

The [repository path](../../packages/kaji-runtime/src/driver/effects.rs)
checks the requested model and file grants first. Recovery restores the
ledger before the owner publishes a handle. The
[public API test](../../packages/kaji-runtime/tests/open.rs) opens a recorded
direct session and a separate DeepSeek guest session with different
`OpenOptions`. Only the recorded owner receives a question. The guest
configuration check makes no provider request.

The [standalone example](examples/composition.rs) exercises pinned bindings,
publication and authorization. It does not resolve a graph of plugins.

### Explain the initial inspect catalog

The opt-in [doctor command](../releases/inspect.md#check-tool-visibility-before-an-ask)
checks the repository binding and uses the same
[initial tool list](../../packages/kaji-runtime/src/context/project.rs)
as the first model request. [CLI tests](../../apps/cli/tests/inspect.rs) compare
direct declarations, operations inside a guest, and a disabled guest
entry point. They also check redaction and mismatched provider modes.
This covers the fixed workspace and model pair. Arbitrary component
graphs, live replacement and per-turn policy explanations remain open.

## 4. Activation, replacement and shutdown

Use a single supervisor task for lifecycle decisions. It receives commands and completion messages. It must not await arbitrary plugin code while holding a registry lock or while blocking the only receiver a plugin needs for teardown. Give each activation an epoch and the IDs of its resolved dependencies.

| Transition | Supervisor responsibility |
|---|---|
| Planned → starting | Reserve names and create a private stage, cancellation token and cleanup owner |
| Starting → active | Check epoch and dependency revisions again. Publish services, handlers, descriptors and guidance as one view |
| Starting → failed | Stop child work and unwind registered cleanup in reverse order. Keep the old view intact |
| Starting → superseded | Discard the late result and clean up its private resources. Never publish it |
| Active → retiring | Prevent fresh leases. Allow already admitted turns to finish within deadlines unless revoked |
| Retiring → closed | Drain calls, stop children, remove subscriptions, join tasks and close resources before releasing dependencies |
| Cleanup failure → quarantined | Retain enough identity to diagnose or retry cleanup. Block conflicting replacement until reconciled |

**A concrete race.** Turn A pins generation 7 with a local workspace. Profile reload stages SSH as generation 8. If setup fails, generation 7 remains visible. If it succeeds, turn B sees SSH while A still uses its original workspace. If another reload has already advanced the generation, the older candidate loses even if its network connection finally succeeds. If the operator revoked local access, A's next call fails immediately. Already-running work receives cancellation and must report whether it actually stopped.

Keep a portable digest of descriptors separate from local binding identity. Two providers can expose identical schemas and have different resource lifetimes. Pin the effective target and generation in approvals. Never reuse an approval for a new machine merely because its schema matches.

**Rust ownership is necessary but insufficient.** A cloned `Arc` keeps memory alive. It cannot guarantee a subprocess exited, a lease was surrendered or a cloud bill stopped. In production, the supervisor owns async resources and issues counted turn and call leases. A lease destructor releases its count synchronously and signals the supervisor. Async shutdown always runs on an explicit path. Holding an untracked strong reference to a retired resource is a bug. Store weak back-references or message senders instead of cyclic owners.

Start with restart-only profile changes. Live replacement is justified when profiles must change under active sessions. Exclusive resources such as a single TTY or an unshareable database writer need a stable owner or a controlled restart. They cannot participate in arbitrary side-by-side staging.

## 5. Effects, calls and events

Fabric distinguishes `none`, `scoped`, `transactional` and `emission`. For Kaji's first release, allow only pure construction, private staged registrations and resources with explicit cleanup during activation. A component may register a mail sender during startup. It may not send a message merely because its factory ran. An irreversible external effect requires an authorized runtime action and a recorded outcome. Never describe a shell command or remote submission as reversible because the surrounding plugin can unload.

| Operation | Rust contract | Failure behavior |
|---|---|---|
| Live observation | Bounded broadcast of display deltas | Slow consumers resync from a snapshot |
| Durable fact | Transactional sequence plus catch-up cursor | Fail admission if required intent cannot be logged |
| Query or decision | Typed request with one authoritative responder and deadline | Missing approval handler denies the request |
| Argument transformation | Ordered typed middleware before final validation | Any change invalidates prior approval |
| Guard | Deny or abstain under an existing grant ceiling | A denial cannot be undone by a later plugin |
| Around handler | Middleware consuming a non-cloneable continuation by value | A wrapper cannot invoke the same continuation twice. Retrying a write requires explicit reconciliation |

Keep one path for a direct model call, a nested guest call, a saved program and an actor. Validate the final normalized request against the pinned descriptor. Check caller, target, deadline, remaining budget and live grants. Journal the intent and execute through the bound handler. Record the true outcome before presentation filters. A UI summarizer may shorten a result but cannot turn a failed write into success. Restrict event subscriptions to their scope and redact before fan-out.

A component has two kinds of work. A registration belongs to its activation. A tool invocation belongs to a run. Tie invocation cancellation to both the run and hard revocation of the provider. Ordinary replacement drains the old view. Forced revocation cancels it. External jobs that cannot confirm termination remain unresolved.

## 6. Reuse ledger

| Source and exact starting point | Reuse method and first test |
|---|---|
| DSH vendored Cordis [context](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/vendor/cordis/src/context.ts), [fiber](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/vendor/cordis/src/fiber.ts), [events](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/vendor/cordis/src/events.ts) | Port scope shadowing, dependency epochs and listener ownership. Verify replacing one dependency invalidates its consumers while a sibling scope stays intact. Omit JavaScript proxy interception |
| DSH [profile tests](https://github.com/ryan-brosas/deepseek-harness/tree/31156978c1a7188c458fe4d560c7699e07af1edf/packages/boot/app-boot/tests) and [E2B adapters](https://github.com/ryan-brosas/deepseek-harness/tree/31156978c1a7188c458fe4d560c7699e07af1edf/packages/e2b) | Translate profile patch cases to data fixtures. Exercise the same file and process consumers on two fake targets. Reject mixed workspace IDs |
| DSH [child setup registry](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/subagent/subagent/src/activation-setup-registry.ts) | A child-scoped installation depends on both child and contributor. Test both disposal orders and removal while setup is pending. Cleanup runs once |
| Fabric [component interfaces](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/components/types.ts), [supervisor tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/component-supervisor.test.ts) and [provider tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/provider-components.test.ts) | Highest-value test port. Translate stale activation, failed rollback, cleanup quarantine, self-retirement, guidance publication, old-call retention and teardown re-entry into Rust schedules with explicit barriers |
| DSH Fabric [QuickJS provider](https://github.com/monotykamary/dsh-fabric/tree/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/packages/code-runtime-quickjs/src) and [tests](https://github.com/monotykamary/dsh-fabric/tree/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/packages/code-runtime-quickjs/tests) | Reuse representative guest programs and checker diagnostics as fixtures. Evaluate extracting the checker into a separate worker. Do not embed DSH's tool runtime in Kaji or give a checker ambient execution authority |
| DSH Fabric [participant records](https://github.com/monotykamary/dsh-fabric/blob/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/packages/protocol/src/participant.ts) and [mesh tests](https://github.com/monotykamary/dsh-fabric/tree/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/packages/mesh/tests) | Adapt the read-only projection of sessions and actors. Derive supported controls from actual runner capabilities. Prove a read-only observer cannot acquire execution rights |

These sources are mostly TypeScript. The reusable assets are contracts, scenarios, guest programs and selected isolated helpers. Keep original notices and pinned provenance with any copied material, including fixtures. Follow [the reuse process](upstream.md) and [DSH Fabric's notices](https://github.com/monotykamary/dsh-fabric/blob/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/THIRD_PARTY_NOTICES.md). No upstream source has been vendored into this design.

## 7. What to build first

1. In `kaji-runtime` add `composition` for typed factories and profile validation, `scope` for cancellation and cleanup, and `actions::dispatch` for action contracts. Follow the [release A module layout](rust-architecture.md#source-layout). Keep the CLI responsible for selecting a profile and rendering events.
2. Prove `workspace.local` and a fake remote workspace serve one identical search action. Inspect the graph, remove search and verify both the declaration and guidance disappear. Exercise denial through direct and guest paths.
3. Add an asynchronous activation that opens a resource and then fails. Use barriers to force cancellation between acquisition and publication. Assert no leaked listener, task or resource. Inject cleanup failure and verify quarantine. Do this before exposing third-party providers.
4. Add the driver, actual model adapter and checked guest as independent factories. Keep the same dispatch contract for team tools later. Add hot replacement only after the restart-based graph meets these tests.

### Run the small ownership experiment

From the repo root, with a Rust 2024 compiler on a Unix-like system, run the following commands.

```sh
mkdir -p target
rustc --edition 2024 --test -D warnings docs/planning/examples/composition.rs -o target/composition-test
./target/composition-test
```

The example uses one synchronous action, explicit constructor injection and a read lock held only while cloning the current view. Tests cover retained bindings, failed and stale publication, and per-call authorization. It deliberately permits a caller-supplied fake policy in tests. A production dispatcher must obtain policy from the trusted host. The example has no async lifecycle, plugin loader, real VPS, sandbox or production authorization. Cargo does not discover this standalone file automatically.
