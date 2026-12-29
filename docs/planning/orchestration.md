# Agent orchestration

Design proposal · [Planning index](README.md) · [Runtime](design.md) · [Rust experiment](examples/orchestration.rs) · [Run inspection and replay](observability.md) · [External agent teams](external-agents.md) · [Cross-environment mesh](mesh.md)

A developer should be able to ask one agent a question, bring in a specialist, then keep both working together without rebuilding the conversation as a workflow. Kaji should make each escalation visible in terms of extra work, access and cost.

## Four responsibilities

| Primitive | Question it answers | Owns | Can exist independently |
|---|---|---|---|
| Actor | Who receives this work? | Stable identity, private session branch, mailbox, wake policy and current driver | A personal reviewer can answer questions across several tasks |
| Team | Who may collaborate and under what rules? | Membership revisions, roles, shared board access, delegation limits and budget policy | Two peers can investigate together without a predefined graph |
| Mesh | How do participants exchange information across sessions and hosts? | Addressing, durable delivery, subscriptions, presence and versioned shared records | An external test runner can report progress without calling a model |
| Workflow | What must happen before this outcome is accepted? | Versioned steps, dependency edges, input bindings, completion rules and failure policy | A test matrix can run entirely as process jobs |

A **task** records an outcome on the board. A workflow step creates or references a task. An **attempt** records one execution against frozen inputs, with a particular actor or process, workspace, budget and lease. The board is the single source of task status for both people and workflows. The graph references task IDs. It must never maintain a second writable copy of task status.

A team is a permission and collaboration boundary. A workflow can request work from several teams through explicit grants, but the first release keeps each workflow inside one project and one team. A local solo session can use the same services privately without creating a visible team.

## Walkthrough • fix duplicate completions after reconnect

> “Have someone reproduce this while you trace it. Get an independent review and run the regression on a clean machine. Ask me before applying anything.”

The user starts on a laptop. The lead keeps the original conversation. A resident Hub owns the workflow so the user can later respond from a phone. Names below refer to actors. The rectangular test step runs an ordinary process.

```mermaid
flowchart LR
    A["Lead pins base B"] --> B["Scout traces delivery"]
    A --> C["Reproducer records failing test F"]
    B --> D["Builder creates candidate P1"]
    C --> D
    D --> E["Clean box runs F against P1"]
    D --> F["Reviewer inspects B and P1"]
    E --> G{"Both accepted for P1?"}
    F --> G
    G -->|Yes| H["Operator reviews exact diff"]
    G -->|No| I["Lead requests revision or stops"]
```

| Moment | What happens in the runtime | What the developer sees |
|---|---|---|
| Plan | The lead proposes roles, two concurrent slots, allowed destinations, a total spend ceiling and a single writable builder checkout. The operator grants the required scope | A preview of machines, inputs, expected evidence and actions requiring approval |
| Investigate | Scout and Reproducer claim separate tasks at base B. Scout sends a direct hint about a lost acknowledgment. Reproducer attaches a failing test and a machine-readable report | Two live tasks. The hint is visible to authorized participants. Only the accepted reports satisfy dependencies |
| Build | The board accepts both prerequisites. Builder gets B, test F and the reports. It produces patch P1 in isolation | A diff linked to its base and a list of changed paths |
| Verify | A process runs F on B and on B + P1. Reviewer independently reads the candidate. Both pin P1 and the same test definition | A candidate can pass tests while review still requests changes |
| Revise | Reviewer finds an unhandled timeout. Lead appends a bounded revision to produce P2. The prior reports remain visible under P1. A fresh test and review must reference P2 | The Hub explains why the previous green check no longer counts |
| Decide | The acceptance rule opens a decision for B + P2. The phone submits it once. The dispatcher verifies the checkout and grants again before applying | An explicit approval, the resulting change or a conflict requiring review |

If the user asks to run another operating system from the phone, the Hub proposes a graph revision adding that check to the required join. It names the new machine and incremental cost. Once committed, it invalidates any outstanding apply approval based on the previous requirements. Already verified evidence remains usable when its exact inputs and policy still match.

## Choose the smallest useful composition

| User request | Runtime behavior |
|---|---|
| “Where is this handled?” | The lead calls search and read through the current workspace |
| “Ask @reviewer once” | Spawn a one-shot child with a fresh brief, wait or continue, and receive one correlated report |
| “Keep @reviewer available” | Retain its identity, branch and inbox. Wake on an addressed request. Keeping it available costs no idle model calls |
| “Let the backend and CLI owners coordinate” | Form a team, share a board and grant scoped peer messaging. Members can claim eligible tasks |
| “Try three hypotheses independently” | Fork separate contexts at the same verified checkpoint. Collect evidence before sharing conclusions to reduce anchoring |
| “Run these checks on every candidate” | Instantiate a versioned workflow template with process steps, bounded parallelism and an explicit join |

Escalation is incremental. A lead can turn two accepted reports into workflow inputs by reference. It need not rerun the investigation. A one-shot child can become a persistent teammate only through an explicit retention decision while its session is still available. A closed child remains a historical record. A new actor can receive an approved handoff from it.

## Actor behavior

The actor supervisor owns an actor ID, session ID, parent or root relationship, driver epoch, residency, profile revision, mailbox cursor and status. A machine address is transient. Agents and process jobs share the runner interface, but a process job has no conversation or model budget.

- **Creation.** Resolve the profile, target workspace and available actions. Effective authority is the intersection of operator grants, parent delegation, team role, actor profile, task scope and target support. Give the actor its goal, constraints, selected artifacts and evidence requirements. Private transcripts stay separate unless explicitly shared.
- **Delivery.** Serialize turns per actor. An idle actor can sleep without occupying a worker slot. Messages arriving during a turn queue for a safe boundary. A direct question may wake a sleeping actor. Progress broadcasts normally update the UI only. A durable stop request bypasses the normal inbox backlog.
- **Waiting.** A request expecting an answer has a correlation ID and deadline. Persist a continuation and release the execution slot while waiting. Do not hold a mailbox handler open while waiting for an actor that needs to call back. Reject circular waits or surface a dependency conflict. A timeout ends the wait and leaves the underlying task visible.
- **Ownership.** Session-bound actors stop with their parent unless explicitly transferred. Durable actors belong to the resident supervisor. Moving a driver increments its ownership epoch. Moving only a workspace changes the workspace binding. Neither operation implicitly reassigns a task. See [session continuity](continuity.md).
- **Retirement.** Stop new claims, settle or reconcile active attempts, acknowledge outstanding requests with a result or closure reason, preserve artifacts and remove subscriptions. Once closed, the same actor ID cannot be silently recycled.

The lead is a participant. It can plan, negotiate and summarize. Runtime correctness must survive its absence. If the lead stops, already approved deterministic checks may finish. Further discretionary changes wait for an authorized replacement. Transfer the lead role using a team revision check, preserve the audit history and rebuild its view from shared facts. A new lead gets no automatic access to the old lead's private session.

The [local board](../releases/team.md#transfer-a-local-board) now records a lead transfer in one revision. The operator names a fresh successor. [Replay tests](../../packages/kaji-runtime/src/fix/team/tests.rs) preserve an active verification and route the completion after handoff. [CLI tests](../../apps/cli/tests/fix/team.rs) cover retry, stale revisions, pending offers and direct mail. The operator still reconciles external jobs. Authenticated remote succession and automatic graph recovery remain open.

See [delegation and memory](context.md#what-crosses-a-delegation-boundary) for child seeds, selective sharing and the result returned to the parent.

## Teams and authority

| Role in the example | Allowed by default for this team | Requires separate authority |
|---|---|---|
| Lead | Propose steps, assign eligible members, summarize accepted outputs | Raising spend, adding destinations, widening file access |
| Scout | Inspect the approved snapshot and send findings | Writing files or launching descendants |
| Builder | Edit an isolated checkout, submit a patch | Editing another actor's checkout or applying to the user's branch |
| Reviewer | Inspect an immutable candidate and submit findings | Approving its own authored changes or overriding missing evidence |
| Operator | Grant or deny specific requests within project policy | Access outside the project's own grant ceiling |

These are configurable roles. Independence is checked against stable author and reviewer identities, not display names. The operator can require different identities, model families or human review for sensitive changes. If no eligible reviewer exists, show the unmet condition. Do not silently assign the builder.

Membership is revisioned. Removing a teammate blocks new sends, claims, reads and privileged calls. Revoke its active grants, request cancellation where needed and reconcile outstanding effects before reassigning work. A stale lease cannot authorize a new result. Information already delivered cannot be recalled. Keep secrets out of shared records and issue short-lived artifact access only on demand.

## Mesh delivery

Start with a project-scoped SQLite journal and durable outbox on the supervisor. Remote workers use the authenticated Hub protocol. They do not share an SQLite file over the network. Presence advertises availability and capabilities for placement. It does not prove authority, ownership or successful completion.

```json
{
  "id": "msg-81",
  "project": "kaji",
  "team": "reconnect",
  "workflow": "wf-42",
  "task": "reproduce",
  "from": "scout",
  "to": "reproducer",
  "kind": "finding",
  "correlation": "question-12",
  "artifact": "trace-7",
  "text": "Try disconnecting immediately after the server accepts the job."
}
```

The host derives the sender from authenticated identity and stamps sequence and time. Validate audience, schema, size, expiry and artifact grants before persisting. Use three delivery forms.

| Form | Semantics |
|---|---|
| Direct inbox | Ordered per recipient. Durable receipt means stored. Processing and answering have separate receipts |
| Topic | Ordered within a project stream by cursor. Each authorized subscription tracks its own offset. Reconnect from a snapshot if retention has expired |
| Shared record | Compare-and-swap by key and revision for small facts such as a hypothesis list. Fetch and reconcile on conflict |

One logical message may be delivered multiple times over the transport. Commit the inbox record and cursor together. The same sender and ID with identical payload returns the first receipt. Reuse with different content is an error. For a processed message, persist the resulting transition and outgoing events together. Deduplication of a message alone cannot guarantee an external command ran once.

A peer saying “approved” is text. A valid approval is a decision-service record bound to the exact operation and resource revisions. Mesh state cannot overwrite task ownership or approval records. Messages can request a transition. Only the owning service can commit it.

Bound fan-out by topic, subscriber count, message size, causal depth and per-workflow wake budget. Coalesce repeated progress updates, never decisions or terminal receipts. Pause a subscription that repeatedly fails, preserve its cursor and expose repair controls. Do not automatically turn every event into an LLM prompt.

## Workflows and scheduling

A short Fabric program can branch, loop, call helpers and return a compact result within a turn. For work that must survive the turn, submit a durable graph. A successful submission returns a workflow ID. The host records the graph, inputs and command receipt before acknowledging it. It never needs to replay the original guest program to rediscover its steps.

Illustrative guest API, subject to the [language decision](delivery.md). The team and approved snapshot already exist.

```ts
const { id } = await workflows.submit({
  team: "reconnect",
  commandId: "plan-42",
  inputs: { base: "B" },
  maxParallel: 2,
  steps: [
    { id: "trace", actor: "scout", goal: "Find the duplicate path" },
    { id: "repro", actor: "reproducer", goal: "Capture a failing test" },
    { id: "build", actor: "builder", needs: ["trace", "repro"],
      goal: "Produce an isolated patch" },
    { id: "test", job: "regression", needs: ["build", "repro"],
      candidate: "build.patch" },
    { id: "review", actor: "reviewer", needs: ["build"],
      candidate: "build.patch", independent: true },
    { id: "apply", decision: "operator", needs: ["test", "review"],
      candidate: "build.patch" }
  ]
})
return { id }
```

The final node requests a decision. A separate authorized operation applies the patch. The host resolves names to stable IDs and checks artifact types, cycle freedom, expected outputs, bounded recursion, permitted destinations and cost before admission. Derive the command namespace from the authenticated caller. Repeated submissions of the same request return the recorded ID. Changed content with the same key fails.

### Dependency rules

- **All required** is the default. Every incoming edge must have accepted evidence for the bound inputs. A failed prerequisite blocks dependents with a visible reason.
- **First acceptable** may select one candidate for exploration. Save the winner atomically. Stop or drain other attempts and account for their cost. A winning candidate still passes required verification.
- **Quorum** counts distinct eligible reviewers for the same artifact revision. Define threshold, required reviewers and veto conditions up front. Surface disagreement and fail when the remaining votes cannot reach the threshold.
- **Revisions** append a bounded generation of tasks. A request for changes creates new build and verification work with a maximum iteration count and total budget. Do not introduce a cycle into the committed graph. Preserve previous evidence and mark superseded work explicitly.

For the first implementation support only all-required joins and explicit operator-approved graph changes. Add races, quorum and automatic revision loops after the core recovery tests pass.

### Claim and settlement protocol

The [local board](../releases/team.md#assign-future-work) supports explicit
offers and claims. [Tests](../../packages/kaji-runtime/src/fix/team/tests.rs)
verify that assignment survives dependency completion without advancing the
epoch or charging the attempt. Launch, lease expiry and reconciliation of a
distributed graph remain separate gates.

| Task state | Entry condition | Exit |
|---|---|---|
| Blocked | Required inputs, grants or decisions are missing | Re-evaluate on relevant changes |
| Ready | All prerequisites match | Eligible claimant wins one atomic reservation |
| Claimed | Owner, epoch, attempt, input versions and budget are recorded | Start through a durable launch command or release after confirmed non-start |
| Running | A runner acknowledges this attempt | Submit evidence, report failure, request stop or enter uncertain state |
| Uncertain | Submission, stop or execution outcome cannot be established | Reconcile the original locator. No automatic duplicate launch |
| Submitted | Artifacts and receipts are durable | Validate and accept, reject or request a revision |
| Accepted, failed, cancelled or superseded | Coordinator records the terminal outcome for this task revision | Preserve history. A retry uses a fresh attempt under an explicit policy |

1. **Select.** Consider ready work by project, priority and age. Respect explicit assignments, eligibility, available capacity and locality. An assignment can name a future owner before dependencies resolve. It does not confer a lease.
2. **Reserve in one transaction.** Compare task and graph revisions, current membership and input versions. Check remaining root, team and workflow budgets, acquire a workspace lane, increment the task lease epoch, reserve capacity and persist the runner lookup key plus launch outbox entry. Losing claimants reserve nothing.
3. **Dispatch outside the transaction.** A worker rechecks current authority and submits using the attempt ID as its stable key. Never hold a database lock across network calls. Retry delivery only with a verified idempotency contract or after proof of non-start.
4. **Reconcile.** On missed heartbeats, hold conflicting work and funds. Query the original runner for live status and accepted effects. If it cannot confirm a stop, show uncertainty to the operator. A retry needs a fresh epoch. Late reports can supply audit evidence but cannot settle the replacement attempt.
5. **Settle.** Check the actor, owner epoch, lease, workspace, artifact digests, verification policy and required receipts. In one transaction record the result, charge actual usage once, release unused reservations, update dependent readiness and append completion events. Repeated settlement returns the prior receipt.
6. **Join.** Evaluate readiness against the current candidate. For the example, require a failing baseline, passing candidate with the same test definition, independent review acceptance and a live operator decision before apply. Recheck the destination checkout immediately before writing.

Keep separate counters for model turns, running processes, writable workspaces and total spend. Waiting for a child releases its parent's active execution slot while preserving the parent's deadline and prior spend. If all child work needs an exclusive resource held by a waiting parent, reject the wait or checkpoint and release the resource first. Bound total descendants at the root. Splitting a task cannot reset the budget.

### What survives interruption

| Event | Expected behavior |
|---|---|
| Phone disconnects during approval | Resume by cursor and retrieve the same decision receipt. No second apply |
| Lead's model stream dies | Preserve the last completed turn and queued messages. Already admitted jobs continue under the resident supervisor |
| Worker disappears after starting tests | Mark the attempt uncertain. Locate it before retrying. Expose unconfirmed cost and cleanup |
| Hub restarts after committing a result | Replay the outbox. The same completion cannot advance the graph twice |
| A teammate moves to another VPS | Restore its mailbox cursor and session. Rebind the workspace after verification. Keep existing remote jobs attached by locator |
| An operator pauses the workflow | Freeze new admissions. Report which running jobs continue, which can pause and which require a separate stop |
| An operator cancels the workflow | Stop new admissions, cancel queued work and request stops for attached attempts. Preserve partial outputs. Keep unresolved external jobs visible |
| A team closes | Retire subscriptions, resolve or explicitly transfer durable actors and account for remaining jobs. Never let a terminal closing silently destroy work owned by a resident team |

## How this fits the Rust component model

| Component | Writes | Consumes |
|---|---|---|
| Actor supervisor | Actor lifecycle, session binding and turn ownership | Inbox notifications and a scoped session factory |
| Team directory | Membership, role revisions and delegation rules | Authenticated principals and project policy |
| Mesh | Inbox records, offsets, subscriptions and shared records | Authorized routes and durable outbox entries |
| Workflow planner | Validated graph revisions, joins and acceptance predicates | Task facts and artifact metadata |
| Task coordinator | Claims, attempts, reservations, settlement and admission outbox | Planner decisions, team bindings, grants and placement offers |
| Runner adapter | External job operations and observations | Already authorized launch intents |
| Hub and CLI | User commands through the same services | Read projections, evidence and decision requests |

Use one Rust transaction boundary for changes that must commit together. Services contribute typed transitions to that transaction. A single coordinator commits it before publishing events. Start with an in-process queue for wakeups backed by the durable outbox. Restart scans pending work. Do not add an independent broker or one database per component until an actual deployment requires it.

Keep three separate revisions in diagnostics. The **driver epoch** determines who can advance a conversation. The **task lease epoch** determines who can settle an attempt. The **graph revision** determines which evidence is currently required. A phone attaching to the session changes none of them.

The [Hub](hub.md) should answer four questions for any stalled step. What prerequisite is missing? Who owns it? Which machine is involved? What action can I take now? Show dependency paths and evidence links alongside the conversation. Give the model bounded summaries of transitions it needs to act on. Keep routine activity available on demand.

## What to borrow and test

- [Fabric participants and persistent actors](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/skillsets/typescript/fabric-exec/references/agents.md) inform the split between one-shot work, serial mailboxes, wake policy and residency.
- [Fabric mesh](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/skillsets/typescript/fabric-exec/references/mesh.md) supplies examples of cursor reads, presence, scoped topics and compare-and-swap. [DSH Fabric's mesh domain](https://github.com/monotykamary/dsh-fabric/blob/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/packages/mesh/src/domain.ts) is a reference for durable delivery claims.
- [OpenCode agents](https://opencode.ai/docs/agents/) and [Claude Code teams](https://code.claude.com/docs/en/agent-teams) inform the interaction design for named specialists, peer messaging and shared work. Kaji's admission and recovery protocol is a proposal.

Run the [standalone Rust model](examples/orchestration.rs) from the repository root with [pinned Prism Forge](verification.md#prism-forge).

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/fixtures/Cargo.toml --target-dir target/fixtures --test orchestration
```

The model checks both claim orders, reservation handling after lost contact, stale result rejection, duplicate and conflicting message IDs, and a two-check join across patch versions. It serializes operations in memory and uses a simplified one-unit budget. It does not implement authenticated identities, true concurrency, durable transactions, review independence or external runners.

Before release, race real independent claimants against a shared store, crash between every durable transition and external dispatch, and compare the recovered history to an uninterrupted run. Include a lead restart, a revoked reviewer, a late completion after reassignment, a deadlocked child wait, a changed graph during approval and a lost provider response. The scenario passes only when each accepted result has attributable evidence, no stale writer advances work and all spend and unresolved jobs are accounted for.
