# Kaji • a composable Rust coding harness

Design proposal for the standalone product. Based on Kaji main at `bf64b56`. No runtime described below has shipped in that baseline.

**Start with one useful coding agent. Let a user turn a conversation into a team and move work between machines without changing the way they give instructions.** A developer opens `kaji` in a repository. They can ask a question, interrupt a long search, inspect evidence, delegate a fix, and accept a patch. They should never need to write a workflow file to do that.

[Component architecture](components.md) · [Mobile and web hub](hub.md) · [Session continuity](continuity.md) · [Delivery and tests](delivery.md) · [Upstream reuse and evidence](upstream.md)

## The experience to design for

> “The CLI sometimes prints a result twice after reconnect. Have a reviewer trace it, reproduce it in a clean environment, then show me the smallest fix. Leave my checkout alone.”

1. The lead records the base Git object and shows whether local changes are excluded. It proposes one read-only reviewer and one isolated reproduction. The user sees any proposed upload, machine, spend limit and write scope before approval.
2. The reviewer searches the same snapshot locally. The reproducer receives a clean disposable checkout and a test command. Both have separate conversations. The user can inspect either and steer the reproducer with “also simulate a disconnect after the server accepts the job.”
3. The reviewer sends a finding directly to the reproducer. The lead sees a durable task update. The reproducer attaches a failing test and a bounded log. The lead requests an implementation in a separate writable checkout, with the failing test as input.
4. A verifier runs the same test against the original and candidate snapshots. The lead shows the diff, failures, commands, environment identity, cost and unresolved questions. Only an explicit apply changes the user's checkout. A changed base triggers a new comparison.
5. If the terminal closes, attached work stops or reports uncertainty. Work explicitly started as durable continues under a supervisor. Reopening the session recovers statuses, pending approvals and evidence without repeating a chargeable run.

This is an acceptance scenario, not a mandatory sequence. A one-line explanation should use one session and zero children. A simple edit needs no team.

## What each project contributes

| Source | Behavior Kaji should preserve | Deliberate boundary |
|---|---|---|
| Pi | Fast interactive loop, streaming, queue steering and follow-ups, session tree, skills, provider switching, headless use | Rust API and versioned events. No promise of loading arbitrary Pi extensions or reading live Pi state |
| Fabric | One checked program can compose host tools, MCP, agents and shared state. Intermediate results stay out of model context. Calls remain individually observable | Host enforces permissions even for nested calls. Guest language is replaceable |
| DSH / Cordis | Product features are replaceable components with owned effects. Profiles assemble a distribution | Start with compiled Rust factories. No arbitrary native plugin loading from a checkout |
| OpenCode | Named profiles, primary and child roles, fresh child context, background reporting | The same profile can be used for a teammate when allowed |
| Claude Code teams | Team lead, independent teammates, peer messaging, claimable dependent tasks, plan review, shutdown | Team behavior is a composition over actor, mailbox and task services |

## What belongs in the kernel

The kernel knows **how to assemble, constrain and stop components**. It has no concept of a particular model, terminal, Git command, JavaScript engine, team role or cloud vendor. Keep the CLI and `kaji-runtime` as the two Cargo packages until an actual external dependency or second consumer warrants a split.

```mermaid
flowchart TB
  UI["Terminal · print · JSON/RPC · Hub"] --> S["Session driver and context builder"]
  S <--> M["Streaming model adapter"]
  S --> P["Program executor or direct tool adapter"]
  P --> G["Host action dispatch and authorization"]
  G --> W["Workspace services · files · processes · MCP"]
  G --> A["Actors · tasks · mailboxes · decisions"]
  A --> S
  W --> E["Local worktree · SSH · disposable sandbox"]
  A --> R["Attached or durable runner"]
  S --> J["Session journal and activity"]
  G --> J
  A --> J
```

The arrows show calls during a run. To avoid a boot cycle, the actor supervisor accepts launch requests through a queue. A worker resolves the session factory when it consumes a request. No session constructor recursively creates another session.

**Three distinct interfaces**

- A **service** is a typed Rust interface used by trusted components. Examples include `ModelStream`, `SessionStore`, `Workspace` and `Runner`. A component receives only its declared service handles. Internal storage and credential services are never model actions.
- An **action** is a versioned, schema-described operation callable by a model or guest. Its descriptor names its effects, limits, input and output, handler and owner. Multiple actions can use one service. The model can request an action, never grant itself the underlying service.
- An **event** reports a fact. Durable facts have a sequence and support catch-up. Live deltas may be coalesced. A listener cannot veto dispatch by racing another listener. A veto belongs in a guard before the effect.

### A worked component swap

Register `workspace.local` and `workspace.ssh` as alternative factories for `Workspace/v1`. Each supplies one bound set of files, commands, cwd, path rules and cancellation for a workspace ID. A search component requires that interface and exports `pi.grep`. Rebinding the workspace moves search and shell together. The grep handler never opens a local file behind the adapter's back. A second integration test mounts a fake workspace that records every call and rejects all other paths.

| Replaceable owner | Consumes | Supplies |
|---|---|---|
| Model adapter | Credential handle, transport | Text and tool deltas, completion reason, usage |
| Conversation driver | Model, history, context, dispatch | Prompt, steer, follow-up, cancel, fork |
| Context builder | Journal, skills, budgets | Model-visible branch and compaction boundaries |
| Program executor | Checked catalog and scoped call handle | A program result and structured diagnostics |
| Workspace tools | Workspace and artifact store | Read, find, search, edit, write, run |
| Team coordinator | Actor handles, task store, mailbox | Assign, claim, plan review, peer messages, shutdown |
| UI and RPC | Commands and event subscriptions | Interaction and presentation |

The trusted host always enforces identity, grant ceilings, deadlines, revocation and audit. A configurable policy can narrow access or ask for approval within those ceilings. It cannot bypass them. In-process Rust extensions are trusted code. Third-party code needs a separate process or sandbox with a capability protocol.

### Composition and lifetime

1. Resolve a shipped profile, user overrides, explicitly trusted project settings and command-line selections. Display the origin of each binding in `kaji doctor`. Never auto-install code or grant authority from repository text. Validate exact service versions, missing dependencies, cycles and duplicate exclusive bindings before any startup effect.
2. Activate in dependency order. Each activation receives its own cancellation scope and registers cleanup for tasks, subscriptions, timers, subprocesses and temporary resources. Stage action schemas, prompt guidance and handlers together. On failure unwind in reverse order and identify the failing dependency path.
3. Publish one immutable catalog generation. A turn pins the same descriptors for model advertisement, type checking and dispatch. Recheck live permissions on every call. A retained generation cannot override revocation.
4. Start with restart-based changes. Later, stage a full replacement beside the old generation, switch new turns atomically and drain old leases. Reject late callbacks from retired generations. Quarantine and report failed cleanup. Exclusive resources that cannot coexist require a restart.

The first proof of composition is swapping both the model and workspace in tests with zero conditionals in the driver. The second is removing the team bundle and seeing its actions, guidance and UI disappear together.

See [context engineering and memory](context.md) for the per-turn budget, evidence selection and compaction rules.

## One conversation, two execution paths

See [code mode and tool execution](code-mode.md) for the checked guest, sandbox, MCP lifecycle and dispatch protocol.

The [agent loop and provider plan](providers.md) defines attempt identity, authentication, streaming, model transitions and fallback policy.

A session has a single writer. A prompt creates a turn, the context builder selects a branch, and the provider streams deltas. Buffer tool arguments by call ID. Dispatch only after a complete, successful model message. Truncation or malformed arguments produce a repairable error with zero effects. Persist each call and matching result before the next model request. Drain steering at the next safe boundary. Follow-ups wait until the loop would otherwise finish. Cancellation propagates immediately to provider, guest, subprocess tree and attached children.

**Full code mode** is the proposed default for capable models. Advertise one `fabric_exec` tool. Generate its available functions from the scoped catalog. Direct mode exposes selected individual tools for simpler models and diagnostics. Both routes call the same dispatcher. MCP and child actors obey the same path. Never advertise both copies accidentally.

Example model-written program, proposed guest API only.

```ts
const files = await pi.find({ pattern: "**/*.rs", limit: 40 })
const hits = await Promise.all(files.map(path =>
  pi.grep({ path, pattern: "completion_id", limit: 3 })
))
return hits.flat().slice(0, 6)
```

One model call can express data-dependent work. The host caps concurrent reads even if the guest requests forty. The user sees progress for every search. The model sees the program and six hits, with a truncation indicator when applicable. Raw traces have separate access and retention rules.

**Language decision remains open.** Prototype checked TypeScript for familiarity with Fabric. Compare a packaged checker and isolated QuickJS worker with a smaller embedded alternative using identical programs. Parsing or stripping types is insufficient. Require diagnostics before effects, bounded heap, real interrupt, no ambient filesystem, network or process access, and no automatic unsafe fallback. Measure cold start, binary size and model repair rate. Keep Rust responsible for session, scheduling, policy, persistence and tools regardless of guest choice.

**Dispatch sequence** — resolve the pinned action → validate and normalize arguments → resolve target workspace → run narrowing guards → obtain any decision bound to exact arguments and target → recheck authority and budget → journal intent → execute → record outcome → redact, cap and return. A changed target or argument invalidates approval. A program is not a transaction. If step three fails after two writes, show both committed effects and never silently rerun the program. Independent reads may overlap. Serialize competing edits and reject stale file versions.

## Actors and teams

The [orchestration plan](orchestration.md) follows a reconnect fix from a single prompt through team formation, task claims, peer communication, revision and operator review.

Keep five things separate. A **profile** describes how to work. An **actor** owns identity, conversation and inbox. A **task** describes a desired outcome and dependencies. A **run** is one attempt with a budget. A **workspace** is where its tools act. Reassigning a task must not transfer the previous actor's private transcript or authority.

| User intent | Composition | Completion |
|---|---|---|
| “Ask @reviewer about this diff” | One child session with a snapshot, goal and evidence links | One report in the parent inbox. User can reopen the child |
| “Keep @reviewer around” | Persistent actor with a mailbox and explicit wake rules | Sleeps when idle, retains its own branch and cursor |
| “Have API and CLI coordinate” | A lead plus peers sharing a task board, direct messages and artifacts | Lead reconciles results and unresolved work. Shutdown is explicit |
| “Run tests on the VPS” | A process job on a workspace | Exit status and bounded logs. No extra model call |

A project profile may suggest a prompt, preferred model, allowed actions, permitted child profiles and a default location. The host intersects those requests with the parent scope, operator policy and actual environment. The default child gets a task brief and selected evidence. Passing additional conversation history is explicit. Depth, parallelism, time and total spend are enforced across descendants. Reserve child budgets atomically before launch and return unused reservations on settlement.

- **Messages.** Persist sender, destination, message ID and sequence before acknowledging. Redelivery is allowed. Deduplicate by ID and advance the consumer cursor with the durable inbox update. Peer messages are data, never approvals. A sleeping teammate wakes on addressed work, without polling a model.
- **Tasks.** Store dependencies separately from ownership. Reject cycles. A blocked task can be assigned but cannot start. Atomically claim a ready task using a revision and lease epoch. Fence stale writers on reassignment. Expiry alone never proves an external job stopped. Reconcile that job before a second attempt.
- **Reviews.** A plan-only actor can submit a scoped plan. A lead can accept the plan within existing authority. Only the operator or a preauthorized policy can grant broader execution rights. Writers produce separate patches. A reviewer receives immutable candidate evidence. Completion requires the configured evidence or records an explicit unresolved state.
- **Control.** Support inspect, send, steer, wait, stop and shutdown. A wait timeout leaves work running. A stop request remains pending until confirmed. Graceful shutdown collects pending patches and messages. Forced termination records incomplete work. No hidden background workers in a one-shot invocation.

## Placement and durability

Treat *where the tools run* and *where the agent loop lives* as separate choices. Start with the model connection and credentials on the trusted host. Move file and process operations as a unit. For runs that must outlive the client, add a resident Rust supervisor or a provider-owned hosted runner. A remote shell alone gives no such guarantee.

| Placement | Provisioning and isolation | Recovery |
|---|---|---|
| Local | Explicit current checkout or per-writer Git worktree. A worktree isolates changes, not hostile processes | Reopen by workspace ID, keep dirty work for review |
| Named VPS | Operator-configured SSH destination, verified host identity, per-run directory, restricted account and explicit process controls | Reconnect to a resident job by locator. Plain SSH loss may leave outcome unknown |
| Disposable | Provider creates a sandbox from a pinned image with quota, expiry and egress policy | Export evidence before release. Independent expiry and cleanup retries handle host crashes |
| Hosted coding service | Adapter negotiates submit, inspect, logs, cancel and patch export | Reattach by provider task ID. Disable unsupported controls and report unknown outcomes |

Codex Cloud is a product reference for disposable tasks. A specific integration requires a supported API, account permissions and a tested lifecycle. No provider is assumed available.

**Handoff protocol**

1. Resolve a base commit and explicit overlay. Preview uncommitted files, submodules, destination, expected cost and lifetime. Exclude credentials, ignored files and local state by default. Never send a whole home directory or forward an SSH agent. First remote milestone accepts only clean, approved snapshots.
2. Persist a run ID, attempt, scope, snapshot digest, deadline and idempotency key before provisioning. Store a deterministic lookup key before submit and the provider locator as soon as returned. If submit loses its reply, query by key. Without reliable lookup, report uncertainty and require reconciliation.
3. Verify the prepared snapshot remotely. Stream sequenced events with bounded backpressure. Separate setup from task execution and record both. Keep model keys local for remote tools. If a remote loop needs a model, use a separately scoped broker or a provider-managed credential.
4. Return the base, patch digest, changed paths, test report, exit status, logs and usage. Treat remote artifacts as untrusted. Check paths, symlinks, sizes and base, then preview in an isolated checkout. Reverify before applying. Never auto-push a remote patch.
5. Persist the result before cleanup. Track release independently of task success. Surface orphaned or billable work until deletion is confirmed. Disconnect, cancel requested, cancellation confirmed and lost are distinct states. Never fall back from isolated execution to the developer's machine.

## State and recovery

Start with one local SQLite writer behind a store interface, plus bounded artifact files in user-owned storage outside the repository. The remote worker never mounts that database. Store append-only session entries with parent IDs, run attempts, decisions, task revisions, message cursors and an outbox. Commit each state change and its notification together. Index by project and session. Live token deltas can drop under pressure. Outcomes, decisions and cancellation records cannot.

Derive model context from the active branch. Keep tool calls paired with results, preserve pending decisions and recent user corrections, and link folded ranges to originals. Forking history does not rewind files or external actions. Resume reconstructs state without reissuing effects. A journal gap after intent but before outcome requires reconciliation. Redact before storage, bound artifact retention and provide an explicit purge operation. A full disk must prevent new effects if their intents cannot be recorded.
