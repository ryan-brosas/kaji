# Plugins, extensions and skills

[Planning index](README.md) · [Component lifecycle](components.md) · [Tool execution](code-mode.md) · [Terminal](tui.md) · [Example package](examples/plugins/plugin.json) · [Security and permissions](security.md) · [Agent gateway](gateway.md) · [Profile sync](profile-sync.md)

**A developer should be able to share a specialist by committing a few files.** For example, a team investigating duplicate completions can give Kaji a trace inspector, an instruction sheet and a panel showing repeated IDs. A second team can reuse the same tool in a headless workflow. Neither needs to fork the agent loop.

The [Linux skill catalog](../releases/skills.md) ships behind `profiles`.
The standalone Rust experiment below explores the proposed plugin lifecycle.

## Choose what to build

| I want to… | Smallest useful extension | Who runs it |
|---|---|---|
| Teach the team a review procedure | A skill directory with `SKILL.md` and optional references | The context builder expands selected instructions |
| Give the procedure a dedicated worker | An actor template binding skills, tools, output contract and ceilings | The existing scheduler creates an actor on request |
| Combine existing operations | A checked program with a typed input and output | The existing code-mode worker under the caller's grants |
| Add a new primitive | A trusted Rust action or a binding to an approved MCP service | The dispatcher admits and records each call |
| Display domain evidence | A panel binding and a command, optionally a custom compiled renderer | Each attached client projects authorized data |
| Ship several of these together | A versioned plugin package with an explicit list of contributions | The supervisor validates and mounts each contribution in its scope |

A **plugin** is the unit of distribution and upgrade. An **extension** is one contribution to a host slot. A **component** is a mounted implementation with a lifetime. A **skill** is versioned instructional content. One package can own all four kinds of contribution in the example, and a skill can also stand alone.

## Try the trace inspector

From the repo root, with stable Rust and dependencies available locally or via Cargo, run

```sh
forge run --no-llvm-fallback --locked --manifest-path docs/planning/examples/plugins/Cargo.toml --target-dir target/plugins
forge test --no-llvm-fallback --locked --manifest-path docs/planning/examples/plugins/Cargo.toml --target-dir target/plugins
```

Read the [manifest](examples/plugins/plugin.json), [skill](examples/plugins/skills/check-replay/SKILL.md) and [host](examples/plugins/src/main.rs) together. The fixture simulates an operator starting `example.replay.inspector` on trace T9. Its compiled handler counts distinct repeated event IDs in `[41, 42, 42, 43]`. The panel prints `[task.evidence] T9 | repeated IDs (1) | [42]`. This establishes repeated delivery. Determining whether the application applied the same change twice requires separate evidence.

Try changing the panel source to `missing`. Activation fails before publishing any tool. Restore the file before rerunning the tests. They cover failed replacements, operator-only invocation, argument and target overrides, and revocation between calls.

The executable embeds one package at build time. It accepts one fixed frontmatter layout, uses an in-memory task, simulates an actor call and renders one text line. The operator flag is fixture input. A live host must derive identity from the authenticated command. The [local Inspector](#delivery-gates) runs through the session driver. Package discovery and isolation of third-party code remain open.

## From author files to a running package

Use the example's JSON names for a first experiment. For the general schema, replace singular contribution fields with lists, give each entry a local ID and tag its kind. Qualify references by package and kind. A tool and panel may share a display label. Commands and shortcuts must resolve unambiguously in their active scope.

| Record | Required information |
|---|---|
| Package | Stable publisher and package ID, release version, host API range, exact exports, dependencies, license and supported targets |
| Tool | Factory or approved service binding, input and output schema references, maximum effects, resource limits, cancellation behavior |
| Actor | Template revision, role, required and optional tools and skills, model policy, budget, placement, child limit and result schema |
| Skill | Directory, public name, description, invocation policy, supported kernel, referenced resources and content digest |
| View | Stable slot, supported evidence schema versions, renderer, dimensions, fallback text and permitted command IDs |
| Lock entry | Source and immutable revision, package digest, resolved dependencies, selected variants, host API and factory versions |

The operator owns the allowlist and grants separately from the lock. Validate declared effects against trusted factory descriptors. A package cannot relabel a writer as a reader. A change to code, requested effects, external destination or instructions appears in the review diff even when the version string stays the same.

### Proposed command flow

```text
kaji plugin inspect ./packages/replay
kaji plugin enable example.replay --project
kaji doctor --explain example.replay.duplicates
/skill:check-replay T9
/actors  →  Inspector  →  Inspect evidence
kaji plugin disable example.replay --drain
```

1. **Discover.** Look in explicitly configured roots and approved user packages. A project can recommend a package. On first open display its source, digest, instructions and requested resources. Skip installation scripts, executable discovery and automatic activation. Treat standalone skills as content packages internally.
2. **Resolve.** Parse bounded data, reject unknown required features and incompatible dependencies, detect cycles, and explain the chain. Resolve bundled files relative to the verified root. Reject path escapes, unsafe archive entries and links outside the package. Copy reviewed bytes into an immutable store so a later checkout change cannot alter an active skill.
3. **Stage.** Resolve the target profile, selected kernel and available factories. Type-check references across the entire package. Validate tool result schema against the panel and actor result contract. Stage subscriptions and actions privately. A missing optional panel on a headless host is fine. A missing required action prevents activation.
4. **Publish.** Commit one generation after validation. Derive actor-specific catalogs, commands and client views from it. On failure drop staged resources in reverse dependency order. Report package, field, target and fix while keeping the previous generation live.
5. **Explain.** Show why a contribution is missing. For example, “Inspector requires trace.read on box-7. Task 17 grants access only on vps-2.” Offer eligible placement or a scoped grant request. Avoid automatic permission expansion.

## Implement the extension points in Rust

Keep typed factories in the [composition root](components.md). Give package authors a small staging API. The following illustrates the intended shape for trusted Rust authors. Names and signatures remain provisional.

```rust
fn mount_replay(stage: &mut Stage, deps: TraceDeps) -> Result<()> {
    let tool = stage.action::<Duplicates>(DuplicateReader::new(deps.traces))?;
    let guide = stage.skill("skills/check-replay/SKILL.md")?;
    stage.actor(Inspector::template().requires(tool.key()).uses(guide.key()))?;
    stage.panel(TaskEvidence::slot(), DuplicateList::for_output(tool.schema()))?;
    stage.command(OpenEvidence::for_tool(tool.key()))?;
    Ok(())
}
```

A data-only manifest selects already registered factories to produce the same staged records. Start with typed fields and a small set of slots. Keep the Rust API within a shared build. A separately distributed executable should speak a versioned, bounded protocol. Loading a native library from a repository would give it the host process's privileges.

### Tool contract

For `duplicates` the input is one opaque trace handle. The host binds project, task, caller and worker. The handler receives a scoped trace reader. Reject extra fields and handles outside the assigned snapshot. Return the handle, repeated IDs, total count and truncation flag. Include a reference to the full authorized evidence if the inline result is capped.

- Publish one descriptor to direct model calls, `fabric_exec` discovery and typed clients. All routes use the same [dispatcher](code-mode.md). Charge repeated nested calls to the same budget.
- Pin the schema and handler generation for a turn. Recheck grants at admission and evidence read. A previously visible action can become denied.
- Classify progress as transient. Commit a bounded validated result or typed failure under a stable call ID. Reconcile unknown writes before retry. A renderer failure cannot change the outcome.
- Use an approved MCP binding for an existing external service. If a third party needs custom executable code, require an isolated worker with explicit filesystem, network, time and memory bounds. A subprocess alone supplies no such guarantee. Defer arbitrary third-party execution until isolation tests pass.

### Actor contract

Registering Inspector adds a **template** to the roster. Starting it resolves a distinct identity, mailbox, task lease and [context projection](context.md). For this example select one trace, read-only tools, no children, one result and a short deadline. Preview cost and destination before admission. A long-lived inspector opts into a durable identity and explicit wake rules.

Compute effective access as the intersection of host policy, operator grants, task scope, delegator authority, template limits and worker capability. Resolve required skills by visible name. Show an unavailable reason for missing requirements. Drop optional skills with a diagnostic. A user-only skill can accompany an explicitly approved launch for this task. A child cannot silently invoke it again or forward it to grandchildren.

Validate the typed result before updating the [board](orchestration.md). A finding may propose a follow-up or attach evidence. The workflow owns the join, the reviewer owns their assessment and the operator owns any approval. Installing a plugin never starts a background actor.

### TUI and Hub contract

Use stable slots such as `task.evidence`, `actor.detail` and `status.summary`. Each client receives a redacted model containing an evidence handle, schema version, authorized preview and available intents. The local renderer gets dimensions and theme tokens. It returns bounded rows and semantic actions. It receives no raw terminal handle, credentials or direct scheduler reference.

For Inspector, render `1 repeated ID · 42` in a narrow row. On expansion show the trace ID and links to the relevant events. Enter emits `OpenEvidence(T9, 42)`. The host checks access again. A phone with no custom renderer uses the text summary and the same evidence link. Headless JSON preserves structured output.

Mount views only while visible. Release subscriptions and restore focus on close or replacement. Prevent extensions from shadowing approval dialogs, intercepting global input or changing the active actor through a preview. Reject conflicting command aliases, explain shortcut conflicts and keep qualified actions in the palette. Fall back to trusted plain text on unsupported schema, oversized output or renderer error. A client closing a panel leaves its associated task running.

## Skills and context cost

Support the portable subset of Pi-style `SKILL.md` directories. Parse bounded YAML frontmatter with a unique name and a required description. Honor `disable-model-invocation: true`. Preserve unfamiliar metadata for inspection and flag unsupported execution assumptions. Scripts shipped beside instructions stay inert until exposed through a separately authorized tool.

| Stage | What enters context |
|---|---|
| Discovery | Eligible names and short descriptions within the actor's budget. Keep advanced orchestration behind explicit user commands by default |
| Selection | One pinned body, the invoker and scoped arguments. Separate argument data from the instructions. Resolve bundled references by verified resource ID |
| Execution | Load mandatory references before the relevant step, conditional ones only on the chosen branch and optional material on demand. Deduplicate by digest and record token cost |
| Delegation | Share the minimum explicit subset and selected evidence. A fresh child starts with its own budget |
| Resume | Rehydrate by digest and invocation record. If missing, show the unavailable version and request a reviewed migration |

Keep one compact execution reference visible for the selected language. A Python skill must never silently substitute for a TypeScript one. An explicit operator command can select a larger workflow. Enforce user-only invocation at the host command boundary, including nested requests from a model or another skill. Hiding a description does not protect files the actor can already read. Keep restricted content outside its workspace and scope the resource reader.

When two packages export `check-replay`, present qualified choices and require an explicit alias selection. Never change the meaning of a stored invocation after an update. If the required body exceeds the available context, show the cost and defer execution instead of truncating critical steps.

## Events, upgrades and remote workers

Offer narrow observation hooks such as `turn.finished`, `task.changed` and `evidence.ready`. Each receives a scoped projection, stable event ID and origin. Limit queues, deduplicate redelivery and cap recursion. A slow observer can recover by cursor. A requested follow-up returns through the command dispatcher with its own authorization. Keep mandatory policy checks in the host. Observer failures must never imply approval.

Consider replacing Inspector v1 while its task is still running on a VPS.

| Event | Host behavior |
|---|---|
| Install v2 | Compare lock entries, content and grants. Prepare a new generation. New admissions can use v2 after commit |
| v1 finishes late | Match the attempt, lease and pinned result schema. Retain v1 resources until its last lease closes. Display an older result through a compatible renderer or plain text |
| Move to a disposable box | Negotiate supported API, factory IDs, package and skill digests, isolation and grants. Transfer authorized immutable resources only. Block placement if a required binding is absent |
| Detach and reconnect from a phone | Replay accepted commands and evidence. Use the phone's supported view formats. Do not reinstall the worker package in the browser |
| Disable normally | Stop new admissions, drain active calls, unsubscribe views and release owned resources. Keep historical evidence within retention policy |
| Revoke urgently | Invalidate access immediately, signal cancellation and reconcile in-flight effects. A pinned generation confers no continuing permission |
| Roll back | Activate a previously verified digest under current policy. Preserve newer evidence and refuse incompatible state migration |

Namespace private state by project, package and schema revision. Stage migrations against a copy with an explicit rollback plan. Keep domain facts in the shared journal so disabling an extension cannot erase task history. See [session continuity](continuity.md) for ownership transfer.

## What to reuse from Pi and Fabric

Both inspected roots carry MIT licenses. Follow the [reuse ledger](upstream.md) for notices and exceptions. These are pinned design references. The experiment uses original Rust and example content.

| Reference | Reuse in Kaji | Compatibility boundary |
|---|---|---|
| Pi [extension types](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/extensions/types.ts) | Tool registration, commands, shortcuts, widgets and result renderers as separate slots | Adapt callbacks into typed contributions and scoped intents. No promise of running TypeScript extension modules |
| Pi [package documentation](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/packages.md) and [skill loader](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/skills.ts) | Reuse compatible Markdown and references directly after review. Build fixtures for invalid descriptions, duplicates and user-only flags | Import content explicitly. Flag package scripts, Pi-specific commands and unsupported paths during inspection |
| Fabric [skills](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/skills.md) and [kernel selection](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/core/kernel-skills.ts) | One active execution guide, user-selected advanced procedures and references beside the skill | Check every referenced operation against Kaji's actual catalog. Reject a missing kernel variant |
| Fabric [child skills](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/agents/child-skills.ts) | Named parent-visible skills, required and optional entries, explicit preloading | Default Kaji children to a selected subset. Record the invocation authority and version |
| Fabric [durable extension](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/durable-extension.md) | Package the execution tool and matching prompt section together for a host that already has a loop | Keep execution usable without any TUI or Pi session |

Start upstream collaboration with shared behavioral fixtures for skill visibility, relative resources and child selection. Keep the Rust lifecycle and host authorization local. Record upstream revisions and expected differences so an upstream change produces a reviewable test diff.

## Delivery gates

Gate 1 works for the [documented content format](../releases/skill-format.md).
The [catalog](../../packages/kaji-runtime/src/skills.rs) pins local content.
[Process tests](../../apps/cli/tests/profile/skills.rs) cover qualified collisions,
edits, limits, links, and unsupported kernels. The
[MCP client test](../../apps/cli/tests/mcp/skills.rs) tries a valid private digest
and a false operator claim. Neither reveals the body. The
[recorded request test](../../packages/kaji-runtime/src/driver/streaming_tests.rs)
adds the model projection to a question. With 100 user-only skills the
request bytes match the empty catalog. One public skill increases the size.
This measures the local request, without provider billing or automatic
prompt insertion.

Gate 2 works for the [built-in Inspector](../releases/inspect.md#grant-one-report-to-a-rust-session)
in local Rust sessions. A host grants one verified list of observations.
The [session tests](../../packages/kaji-runtime/tests/inspector.rs) compare
direct and guest results, denied batches, correction after an invalid call,
and recovery. Both modes use the [same handler](../../packages/kaji-runtime/src/actions/dispatch.rs).
Each repeated event has a local ID equal to its first observation number.
The private tool result includes no raw cursor or file citation.

The [installation tests](../../packages/kaji-runtime/src/inspector/tests.rs)
reject replacement after each contribution and call the previous handler.
Existing sessions keep their grant across replacement. The host can
revoke that grant separately. The [example](examples/plugins/src/main.rs)
still simulates the actor, command, and panel.

For gate 3, a Rust host can [show and expand one report](../releases/inspect.md#expand-a-repeated-event-in-a-rust-host).
The [client tests](../../packages/kaji-runtime/tests/inspector_view.rs)
cover JSON, reconnect, and access checks. The
[grant tests](../../packages/kaji-runtime/src/inspector/tests.rs)
cover replacement and revocation during expansion. The local
[terminal command](../releases/inspect.md#inspect-repeated-events-in-the-terminal)
shows the same report in a panel, plain text, or JSON. The
[keyboard test](../../apps/cli/tests/inspect/terminal.py) checks selection recovery
and closing a focused panel. The [Hub](../releases/hub.md) opens an
optional Inspector report for one viewer. The [socket tests](../../apps/cli/tests/inspect/hub.rs)
check the report handle and revoke the grant with SIGHUP. Connected
browsers drop the panel details on refresh. Replacing a report requires
a restart. Live replacement and coordinated revocation across independent
hosts remain open.
Gate 4 still needs distribution under a live lease.

1. **Content only.** Discover explicitly enabled skills, inspect provenance and expand by digest. Test duplicate aliases, path escapes, excessive size, unsupported kernels and invocation through a child. Measure prompt cost with 100 user-only skills installed.
2. **Trusted package.** Run Inspector in a real session through direct and code mode. Compare schema, grant denial and journal outcome. Fail staging after each contribution and verify the old generation still serves calls.
3. **Multiple clients.** Render one captured result in TUI, Hub and JSON. Unload while focused, revoke access during expansion and reconnect from a client without the renderer. Verify focus recovery and zero duplicate task executions.
4. **Distribution.** Exercise pinned placement, incompatible remote hosts, rollback and draining with a live lease. Test cancellation and uncertain writes before enabling executable packages from outside the build. Defer a public registry until provenance and recovery work end to end.
