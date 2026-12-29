# External actors on Kaji's mesh

[Planning index](README.md) · [External adapters](external-agents.md) · [Team and workflow model](orchestration.md) · [Context](context.md) · [SQLite exercise](examples/mesh_test.py) · [Agent gateway](gateway.md)

**Let Codex ask Pi a question, delegate a test to OpenCode and request an independent Claude Code review without knowing where those agents run.** The sender addresses a teammate. The project supervisor resolves membership, stores the request and routes it to the current worker. Each recipient gets a task-specific view of the evidence.

The first release should support one project authority across multiple environments. A team can span a laptop, persistent VPSs and disposable boxes without peer-to-peer network reachability. Cross-project federation, live vendor session transfer and a general message broker can wait.

## Follow a real exchange

A correction from the operator says that event 42 was displayed twice after a reconnect. Whether the underlying write ran twice is still unknown. Pi can read a private trace on the laptop. Codex on a VPS may see a reviewed extract. Claude Code and OpenCode are eligible reviewers and test authors on other machines.

| Step | Initiator and destination | Committed outcome |
|---|---|---|
| 1 | Pi → Codex | A finding links R9, a permitted event extract. The raw trace stays local |
| 2 | Codex → Pi | Question Q7 asks for the number of distinct write receipts. Codex can keep working on unrelated analysis |
| 3 | Pi → Codex | Reply M8 cites one receipt and states what remains unknown. Q7 resolves. An observation about receipts cannot establish external execution count by itself |
| 4 | Codex → board | Publish P1 against B. Request independent review and a regression test. The board creates two child tasks against immutable inputs |
| 5 | Board → Claude Code and OpenCode | Claude receives read-only B + P1 and review criteria. OpenCode receives R9, a test-only worktree and a P1 reference. Each claims a distinct lease |
| 6 | OpenCode moves from box-1 to box-2 | An undelivered assignment follows the stable actor. An active attempt requires reconciliation and a new lease. A late result from box-1 cannot settle the new attempt |
| 7 | Claude Code and OpenCode → board | A verdict and a test proposal arrive in either order. A clean runner verifies the regression against the base and candidate |
| 8 | Hub → operator | Show the reviewed revision, test evidence and unresolved questions. Require a separate decision to apply or publish |

If Claude finds a blocking issue, send the finding to Codex with a link to the reviewed revision. A replacement P2 creates new dependencies for affected work. Preserve historical reports and mark them superseded. When the proposed test ships with the fix, require review and verification of the combined tree as described in [Git workspaces](workspaces.md).

## Topology and trust

```mermaid
flowchart LR
    P[Pi · laptop] --> A[Local adapter]
    C[Codex · VPS] --> B[Worker bridge]
    R[Claude Code · VPS] --> D[Worker bridge]
    O[OpenCode · box] --> E[Worker bridge]
    A & B & D & E <-->|authenticated worker protocol| M[Project mesh service]
    M --> S[(Journal, mailboxes and outbox)]
    M --> T[Task coordinator]
    M --> X[Context and artifact service]
    H[TUI and phone] <-->|authorized projections| M
```

The mesh is an application service in the existing [daemon](daemon.md). Use its authenticated worker sessions, bounded long polls, scoped commands and change feeds. Workers never need a peer's IP address, API key, Core socket or database access. A mobile device is an operator client. It does not relay actor traffic. If the laptop is the only authority, new coordination pauses when it sleeps. Promote the project to a resident Hub before relying on unattended cross-machine work.

| Identity | Lifetime | Meaning |
|---|---|---|
| Project, team and membership revision | Policy scope | Who may discover, contact, assign or read |
| Actor ID and actor incarnation | Stable teammate and lifecycle | A move preserves the identity. Recreating a deleted role with the same display name does not inherit mail |
| Worker instance, driver epoch and program generation | Current route | Which authenticated adapter may consume input and submit observations |
| Task, revision, attempt and lease epoch | One assignment and execution | Which result can satisfy a dependency |
| Message ID, correlation ID and cause ID | One send, one exchange and its immediate cause | Deduplication, replies and loop detection |

Bind the sender to a worker-authenticated actor context. The model can supply an intended recipient, task reference and content. It cannot choose its own identity, priority, lease, destination grant or role. Resolve a role alias once at admission and record the result. Never deliver old mail to a new occupant of that role. For unassigned work, keep an explicit role requirement on the board until the scheduler selects an eligible actor.

## A small API for external agents

Expose a narrow set of typed operations through a scoped MCP adapter or a trusted native extension. A managed bridge can also translate a validated structured response into a proposed call. Never execute instructions found in terminal output. The following methods are proposals for Kaji.

| Operation | Contract |
|---|---|
| `mesh.peers` | Find eligible roles and supported operations for the current task. Hide unrelated actors and machine details |
| `mesh.ask` and `mesh.reply` | Create an addressed question with a deadline or answer a known correlation. Verify responder identity and current scope |
| `mesh.send` | Deliver a bounded finding or correction with references. Default to the next safe turn |
| `mesh.publish` and `mesh.read` | Post or page through a permitted topic. Track offsets independently. Publishing does not wake every subscriber |
| `mesh.record` | Propose a versioned shared fact with an expected revision. Return conflict on a competing edit |
| `tasks.delegate` | Request a child outcome, role, constraints and capped resources. The scheduler validates and assigns |
| `tasks.report` | Submit an outcome and evidence for the current lease. The workflow evaluates acceptance |
| `context.open` | Resolve a permitted extract with a byte and token limit. A handle alone carries no permission |

A projected question after host validation might look like this.

```json
{
  "version": 1,
  "message": "M7",
  "kind": "question",
  "from": "builder",
  "to": "scout",
  "task": "T17",
  "revision": 3,
  "correlation": "Q7",
  "cause": "M6",
  "summary": "How many distinct write receipts appear for event 42?",
  "refs": [{"id": "R9", "revision": 1}],
  "delivery": "next_boundary",
  "expires_at": "2030-01-01T12:05:00Z"
}
```

The host stores project, team, authorizing revisions, recipient incarnation and canonical request digest alongside the envelope. Keep the raw private trace out of the payload, including summary text. Downstream agents treat peer statements as attributed, untrusted evidence. A message saying “approved” cannot satisfy the [decision service](security.md#approval-protocol).

## Deliver messages without losing or repeating work

Use one ordered inbox per actor incarnation, separate topic offsets per subscription and compare-and-swap revisions for shared records. A direct message can wake its recipient according to policy. A topic is suitable for progress and reusable findings. A shared record is suitable for a current hypothesis, with links to prior versions. Keep ownership, test outcomes and approvals in their owning services.

1. **Accept.** Authenticate the sender and check current membership, project, actor route, task scope, audience, permitted content and quotas. Deduplicate by project, actor incarnation and message ID. The same payload returns its existing authorized receipt. A changed payload under that key is a conflict.
2. **Enqueue.** Commit the message, recipient sequence, correlation, audit event and wake intent in one [storage transaction](storage.md). For delegation, the task coordinator also reserves capacity and creates the child task in that transaction. An unsuccessful reservation leaves no executable invitation.
3. **Route.** Resolve the current worker and driver epoch when delivering. Retry the same delivery ID until the recipient has durably staged it. A disconnected worker can spool outbound requests with their original IDs. Pending requests confer no permission to start additional work.
4. **Project.** Recheck contact rights, expiry, task revision, recipient access and current destination. Record the rendering manifest. Advance the inbox cursor only with a durable handoff into the turn queue or an explicit disposition such as expired, denied or superseded. Defer temporary failures to a retry record. Avoid trapping all later mail behind one unrenderable item.
5. **Submit.** Persist a vendor-delivery intent before invoking the adapter. Keep native request and session references when available. Reconcile a missing reply before any resubmission. A worker acknowledgment and a vendor acknowledgment are separate receipts.
6. **Settle.** Record a correlated answer or structured report. Verify output provenance and lease before advancing the board. Commit resulting notifications with the accepted transition. Operator-visible delivery states should distinguish stored, admitted, vendor accepted, answered, rejected, expired and uncertain.

Only per-recipient admission order is guaranteed. Independent workers can finish in either order. An urgent cancellation travels through the supervisor's control path even while an inbox is blocked. A deadline on Q7 closes the wait. A late answer can remain historical evidence but cannot reopen a canceled task or wake an unrelated successor.

### Bridge each runtime at a safe boundary

| Runtime | Delivery | Reconciliation |
|---|---|---|
| Pi RPC | Listen before sending. Use prompt, steering or follow-up only for the authorized mode | Inspect disposition. A handled message may have started no run. Correlate settlement across retries and compaction |
| Codex app-server | Bind to a specific thread and turn. Steer only the matching active turn | Read thread state and match the recorded turn or item. Never send a second edit because the observer disconnected |
| Claude Code | Use a qualified managed input stream or resume an explicitly bound session at a safe boundary | Inspect correlated results where available. Without a reliable native receipt mark delivery uncertain and require reconciliation |
| OpenCode | Map the mesh delivery to a stable supported native message ID in one session | Check the existing inbox item and execution events. Queue acceptance alone cannot close the task |
| Interactive CLI through Herdr | Display pending mail beside the terminal. Require an authorized operator or verified compatible prompt before a serialized send | A new shell, active human controller or uncertain paste blocks automatic delivery. Never inspect screen text to infer execution |

Use the [vendor-specific contracts](external-agents.md) to negotiate these capabilities. [Herdr Core](herdr.md) owns terminal continuity. Kaji owns the mailbox. Disable direct peer sends through Core on managed teams so a second route cannot race the supervisor. When a human takes over, continue storing addressed messages but suspend input until the worker confirms release and reconciles intervening edits.

## Delegation is a board transition

Give the sender a choice between **ask** for information, **delegate** for a tracked outcome and **handoff** for transferring responsibility. An ask leaves ownership unchanged. Delegation creates a child under the existing task. A handoff stops new work on the source, reconciles active effects and changes the owner through the [continuity protocol](continuity.md).

A child request names its expected parent revision, objective, required input handles, acceptable role, independence rules, result schema, permitted effects and deadline. The supervisor derives a smaller budget and grant set from the parent. It rejects a child when a required capability is unavailable, the reviewer authored the patch or the requested delegation would exceed the parent's limits.

```text
proposed → offered → claimed → running → result submitted → verified
               ↘ declined       ↘ blocked                ↘ changes requested
               ↘ expired        ↘ uncertain
```

- **Claim.** Resolve capacity, worktree and environment eligibility. Atomically create an attempt with a lease and one owner. A decline or expired unclaimed offer releases its reservation. Reoffer explicitly with a new revision and fence the old offer.
- **Wait.** Store dependency edges and resume conditions. Release the waiting model slot. Do not hold an exclusive tool lock while waiting for another actor. Before adding a blocking dependency, reject a cycle in the current wait graph, including a child waiting on an already blocked parent. A nonblocking reply remains possible.
- **Limit recursion.** Count delegation depth, active children, dollars, message bytes and model wakes across the whole root. A new runtime or environment cannot reset the counters. For an initial pilot try two levels, four active children and one automatic wake per unanswered question. These are tuning hypotheses.
- **Return.** Accept one terminal report per active attempt, linked to the input revision and output handles. A known failure can authorize a fresh attempt within policy. An uncertain effect holds the reservation and requires reconciliation. Never race two attempts against one writable checkout.
- **Cancel.** Mark downstream admissions closed before notifying active workers. Require separate cancellation and cleanup receipts. When a parent stops, preserve already accepted evidence and finish reconciling actual spend.

A blocked actor should be able to request clarification without re-delegating the original task. For example, if Pi is offline with the only raw trace, let Codex continue from R9 where sufficient. Otherwise show `waiting for Scout · private trace available only on laptop` to authorized operators. Do not move the raw trace just to satisfy a deadline.

## Share context by reference

Use the [context projection rules](context.md#what-crosses-a-delegation-boundary) at every boundary, including a move to a new worker or a model fallback. Keep three scopes explicit.

| Scope | Example | Who receives it |
|---|---|---|
| Private actor | Pi's native transcript, local shell output and working notes | Remains with its owner unless a particular extract is explicitly authorized |
| Task | R9, reproduction steps, B, P1 and accepted corrections | Eligible participants with a current need and allowed destination |
| Team | Reviewed conclusion with provenance, validity and audience | Authorized readers through a versioned shared record |

For a trial with a 2,000-token incoming context allowance, reserve 300 for the objective and constraints, 300 for current board state, 900 for cited extracts and 500 for open questions and corrections. These limits apply to the additional mesh input. Deduct it from the model's full request budget. Keep mandatory instructions and evidence groups intact. When they cannot fit, request a narrower extract or pause with the missing requirement.

1. Pin the task revision, branch leaf, artifact versions, policy and destination. Prefer the latest accepted correction over a superseded finding.
2. Check read and onward disclosure separately. Include the worker, vendor account and actual model destination. If the external CLI can route data to an unknown provider, disallow restricted material for that profile. Text in summaries needs the same checks as attachments.
3. Resolve approved extracts only. Deduplicate by content and provenance. For identical evidence shared by two actors retain both attributions without repeating the body. Label claims, observations and verified results distinctly.
4. Persist a manifest of included references, omitted reasons, token cost and recipient route. Keep the raw message content out of routine traces. Recheck authority immediately before delivery.
5. On return, publish the smallest sufficient result with original references and unresolved questions. Require a separate decision to promote a task conclusion into durable team memory.

A grant to Codex cannot be forwarded to Claude. The supervisor may issue a separate read grant or create a reviewed derivative with its own ID. If the recipient loses access while queued, withhold delivery and record the reason. Once submitted to a vendor, content cannot be recalled reliably. Stop future deliveries, invalidate local projections and assess the vendor session before reuse.

## Failure handling and operator controls

| Situation | Response |
|---|---|
| Hub crashes after accepting a delegation | Retry with the same command ID. Recover the original child and reservation from the journal |
| Actor moves before consuming mail | Resolve the new worker at delivery, recheck destination and invalidate the previous route |
| Worker vanishes after submitting to a CLI | Reconcile the vendor delivery intent before resending. Expose unknown delivery separately from an unanswered question |
| P2 supersedes P1 during a review | Mark the old report historical. Release or replace the reviewer task according to the graph revision |
| Team member removed | Stop new sends, admissions and dereferences. Revoke active grants and reconcile outstanding effects |
| Topic storm | Coalesce progress, bound subscriber queues and pause automatic wakes. Keep direct decisions and mandatory control records available |
| Subscription history expires | Replace the view from an authorized snapshot and resume by cursor. Never copy the entire topic into the next prompt |

In the [TUI](tui.md), show a task's conversation beside its dependency graph. Selecting an edge reveals sender, recipient, route, pending question, delivery receipt, evidence revisions and next eligible action. A context preview shows what the recipient will actually receive. On the [phone](hub.md), prioritize blocked questions, disputed results, uncertain deliveries and decisions. Keep “reply”, “reassign”, “take terminal control” and “approve” distinct.

Trace message and cause IDs through the existing [observability layer](observability.md). Measure time from stored to admitted, admission to vendor acceptance, unanswered age, offline backlog, duplicate deliveries, wake count and input tokens per accepted task. Separate model cost from transport retries. A message with unknown native delivery should surface in the operator inbox.

## Upstream reuse

| Reference | Carry into Kaji |
|---|---|
| Fabric [mesh store tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/mesh-store.test.ts) | Ordered reads, cursor recovery, retention boundaries and interrupted append tests. Use the project writer to commit related board transitions |
| Fabric [mesh grants](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/mesh/grants.ts) and [tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/mesh-grants.test.ts) | Bind external publishing to a narrow topic and consume permitted uses atomically. Keep worker identity and scoped credentials outside model input |
| Fabric [actor delivery tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/actor-delivery-policy.test.ts) | Distinguish passive notices, deferred delivery and explicit turn triggers. Test that passive traffic causes zero model calls |
| Pi [RPC commands](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/rpc-commands.md) and OpenCode [session API](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/protocol/src/groups/session.ts) | Preserve queue dispositions and supported message IDs behind the adapter. Never assume identical retry semantics across all agents |

## Run the mesh exercise

```sh
python3 docs/planning/examples/mesh_test.py -v
```

The [SQLite fixture](examples/mesh_test.py) models Pi sharing R9, Codex requesting two independent child tasks and Claude Code and OpenCode claiming them. Tests cover lost replies across database reopen, conflicting retries, movement before delivery, revocation before admission, capacity rollback and forbidden forwarding. The separate [external actor exercise](examples/external_actors.rs) tests downstream result acceptance.

It uses synthetic identities, a fixed contact matrix, two slots and one project. Kinds select the task, resource bodies are tiny and receipt insertion doubles as queue storage. The admission test returns the projected text directly. Production must persist a turn queue entry and delivery intent. There is no real vendor interaction, authenticated transport, distributed transaction or live worker in this exercise.

## Delivery gates

The [local team board](../releases/team.md#read-an-inbox-after-restarting)
reserves room for control records even at the message limit. The
[recorded verification test](../../apps/cli/tests/fix/team.rs) reopens the board
between sends and settles a reserved slot after a confirmed stop.
[Outstanding assignments](../releases/team.md#assign-future-work) restrict
claims before dependencies resolve. The [peer test](../../apps/cli/tests/peer.rs)
checks stale offers, reassignment and filtering across helper processes.
[Team work](../releases/team.md#share-a-model-budget) reserves worst-case
model spend under a shared ceiling. [Competing claims](../../packages/kaji-runtime/src/fix/team/tests.rs)
race for the remaining allowance. [Restart tests](../../packages/kaji-runtime/src/fix/work/tests.rs)
reuse a committed reservation after interruption before the lead is pinned.
The [approval pause](../releases/work.md#require-board-approval-before-testing)
pins a plan revision before verifying the patch. A [recorded task](../../apps/cli/tests/work.rs)
reuses that proposal through board completion. The operator still transfers
the accepted evidence to the assigned peer. Other commands on the host
are outside this admission check.
These checks use synthetic costs and recorded replies.

The [local inbox reviewer](../releases/review.md#review-one-inbox-message)
binds a direct message to a named guest program. The operator can name
a message or use `start-next` to pin the oldest visible stored message
at a specific board revision. Competing assignments can select the same
message. Only one can reserve it at run time. The other keeps its original
selection. An admitted message need not wait for acknowledgment before
the operator selects the next one.
[Crash tests](../../packages/kaji-runtime/src/fix/team/tests.rs) stop before
and after the board reservation and before and after the review report.
The [operator delivery view](../releases/team.md#read-an-inbox-after-restarting)
identifies which session reserved each visible direct message. A private
report does not acknowledge the message. [CLI tests](../../apps/cli/tests/fix/team.rs)
check processing and replies separately without exposing their text.
A competing session fails. Restart uses the same reservation even after
another message arrives. Only the operator can release the private result.
[CLI tests](../../apps/cli/tests/review.rs) check processing before dispatch,
changed inputs, replaced boards, withdrawal, revocation and refusal over
both adapters. Admission checks both members under the writer lock even
on a retry. [Actor context](context.md#actor-context-on-a-local-board)
filters the current board at each read. The operator retains the full
audit history. These checks cover local read-only submission in gate 1.

An operator can also [watch for one future message](../releases/review.md#watch-for-one-future-message).
The local watcher runs a pinned guest program for the first matching
sender and recipient after an exact board revision. A withdrawn or
claimed first message blocks that assignment. The same four crash cuts
exercise this path. The watcher cannot submit a model turn or post the
private result. Model wakeups, external delivery, mixed adapters and
live migration remain open.

1. Port the transaction cases to the Rust storage layer. Race claims, exhaust a shared budget and inject a crash between inbox admission and native submission. Verify every admitted item has a recoverable next action.
2. Use scripted adapters with different delivery semantics. Simulate lost acknowledgments, cycles, expiry, partial tool batches, pending takeover and a reused terminal address. Assert no duplicate model wake or unauthorized input.
3. Run two real workers with a synthetic repository and authorized accounts. Move the recipient after enqueue, remove a grant and change a provider before submission. Verify a private sentinel never appears in another agent's input or logs.
4. Run the four-agent scenario with a live phone observer, then compare task-only, selected evidence and authorized transcript variants under the [evaluation plan](evals.md). Require verified outcomes, bounded aggregate usage and no cross-project leaks before increasing fan-out.
