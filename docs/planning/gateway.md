# Exposing Kaji to external agents through MCP, skills and hooks

[Planning index](README.md) · [External actors](external-agents.md) · [Mesh](mesh.md) · [Plugin model](plugins.md) · [Runnable MCP exercise](#try-the-stdio-exercise) · [Profile sync](profile-sync.md)

A developer already using Claude Code should be able to ask Pi for evidence, request a Codex implementation and start an independent OpenCode review without leaving the current session. Kaji should also support the reverse arrangement, where its supervisor launches and manages those actors.

**Use MCP to request operations, skills to teach procedures and hooks to observe local events.** Keep the authoritative records, permission checks and budgets in Kaji. A client that can only call MCP tools must still be able to finish a supported task.

The [opt-in Rust stdio gateway](../releases/mcp.md) provides scoped reads, a local review workflow and one-message grants. The full multi-client gateway below remains a proposal. The [Python example](examples/gateway/server.py) runs a real MCP stdio transport against synthetic in-memory state.

## Two ways to join

| Entry point | How an actor joins | What Kaji can guarantee |
|---|---|---|
| Bring an existing session | An operator connects an approved client profile, selects a project and confirms a role and task. Kaji creates a limited participant binding | Scope and audit Kaji operations. Native tools, local history and lifecycle remain under that client's control |
| Kaji-managed actor | The supervisor leases an attempt, prepares an isolated workspace and gives the [worker bridge](external-agents.md) a scoped connection | Bind calls to the exact attempt and program generation. Enforce placement, sandbox and qualified native permissions independently |

Herdr Core is optional for the first path. For the second, it can keep an agent or bridge console reachable. Neither the model nor a hook receives a Core socket. A developer may watch a terminal on a phone and decide an approval in the Hub while the agent continues using the same MCP binding.

## Walkthrough • one review from four clients

1. A developer asks Claude Code to coordinate a fix. Its task brief contains base B, a bounded evidence reference R9 and stable request keys. The installed skill tells it to discover the current tools and inspect R9.
2. Claude Code calls `mesh_ask` for Scout. The [mailbox](mesh.md) records M1. Pi wakes at an allowed boundary and returns a scoped finding through `mesh_reply`. The first response meant “stored”. The answer is a later record.
3. Claude Code requests `task_delegate` for a builder. The board checks budget, capability and worktree isolation. Codex claims the attempt and returns a patch handle through `task_report`. The supervisor verifies its base and imported bytes.
4. Claude Code requests `workflow_start` for the approved review template and P1. Kaji selects an independent reviewer, here OpenCode, and runs clean verification separately. The tool promptly returns W1. A lost response must not start a second workflow.
5. An optional hook observes the end of Claude Code's current turn. The review stays active. The user can inspect W1 from the TUI or phone. On a later turn the agent calls `workflow_get`. When the client supports no wake mechanism, Kaji waits for a user or managed adapter to resume it.
6. If the patch changes, the board invalidates stale evidence. Only the trusted operator decision surface may approve publication for the current candidate.

The exercise below implements a smaller slice from evidence read through a queued review. It cannot execute steps 2–6 end to end.

## Gateway architecture

```text
External agent ── MCP stdio ── local Rust adapter ── authenticated IPC ──┐
Managed actor ── isolated per-attempt adapter ── worker connection ───────┤
Remote client ── authorized Streamable HTTP endpoint ────────────────────┤
                                                                       ▼
                                                       Project supervisor
                                               ┌────────────┼────────────┐
                                         Mesh and board  Dispatcher  Workflows
                                               └────────────┼────────────┘
                                                      Journal / outbox
Hook helper ── filtered lifecycle observation ──► separate observation queue
```

The existing [code-mode design](code-mode.md) lets Kaji consume third-party MCP servers. This gateway exposes Kaji as an MCP server. Keep their catalogs and credentials separate. A tool imported from another server must never be re-exported by default. Record the origin chain and reject loops such as Kaji calling a client that routes the same request straight back to Kaji.

### Rust implementation

Use a small `kaji mcp serve` entry point and evaluate the [official Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk) for lifecycle, schema and transport support. Keep wire dependencies in the adapter. A typed registry maps an external tool name and version to a validated request, required grant, effect class, response projection and the existing domain handler. Share the implementation with CLI and Hub commands.

1. **Bind.** The trusted launcher selects the approved profile and obtains a short-lived grant through the local authority. Bind project, principal, actor incarnation, allowed team, task scope, account, workspace, attempt, program generation, expiry and permitted destinations. An unmanaged client starts with discovery and approved reads only. Require a scoped admission for delegation or spend.
2. **Negotiate.** Support MCP initialization, negotiated protocol version and capabilities, then tool discovery and calls. Require no resource, prompt, sampling or elicitation support for the core path. Reserve stdout for protocol messages. Cap message size, concurrent calls and response bytes.
3. **Resolve.** Validate against the pinned descriptor and reject unrecognized authority fields. Derive sender, task lease and target machine from the binding. A client display name, reported session ID, MCP request ID, working directory or HTTP session identifier is insufficient to identify an actor.
4. **Admit.** Check current grants, membership, resource revision, policy, remaining budget and destination on every call. Commit domain changes, receipt and outbox together through the [project writer](storage.md). Recheck at effect dispatch. Use a bounded deadline for admission.
5. **Return.** Project a small typed response with stable IDs, state, revision and permitted next actions. Include an equivalent concise text fallback for clients that consume only text. Return a handle for long work. Avoid holding the connection open for human approval, model execution or a remote build.

Use a separate stdio process per binding initially. A managed worker should isolate the adapter from unrelated local sessions. An unrestricted account that can launch the adapter cannot be treated as an authenticated worker just because it knows a profile name. Require explicit pairing or a supervisor-issued channel. An approved profile on a shared account should carry only rights appropriate for all processes with that access.

For remote clients use a separately configured HTTPS endpoint with [MCP authorization](https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization), issuer and audience checks, per-principal scope and revocation. Validate Origin and restrict local listeners. Do not forward upstream credentials or accept a worker's enrollment token as a client credential. Prefer a local adapter speaking the [existing daemon protocol](daemon.md) when direct remote MCP is unavailable.

## Expose a small, role-specific catalog

Names below are the proposed server-side tool names. Clients can prefix, defer or rename them. Resolve names from discovery. Avoid assuming a universal spelling such as `mcp__kaji__...` in shared instructions.

| Surface | Example operations | Guardrail |
|---|---|---|
| Orientation | `assignment_get`, `mesh_peers`, `inbox_read` | Current task and eligible contacts only. Page from an opaque cursor. Reading does not complete a task |
| Conversation | `mesh_ask`, `mesh_reply`, `mesh_send` | Require permitted audience, bounded content, correlation and expiry. A peer reply conveys no approval |
| Evidence | `evidence_read`, `artifact_describe` | Reauthorize each expansion and provider destination. Return bounded extracts with version and truncation |
| Workspace | `workspace_search`, `workspace_read`, `patch_propose` | Fixed workspace and snapshot. Proposal records a candidate. Applying it requires separate authorization |
| Board | `task_delegate`, `task_get`, `task_report` | Enforce child ceilings, ownership, lease and result schema. A report is subject to verification |
| Workflow | `workflow_plan`, `workflow_start`, `workflow_get`, `workflow_cancel` | Select reviewed template and inputs. Require scoped cancellation. Stop admission separately from settling active jobs |
| Recovery | `receipt_get`, `decision_status` | Only the original permitted audience may inspect the receipt. No approval or grant-minting method |

For the first release expose the four exercise tools to an eligible builder and a smaller read-only subset to an observer. Add delegated roles incrementally. Hide arbitrary shell, raw Git push, direct terminal input, credential retrieval, unrestricted graph creation and generic `tools.call(name, args)`. Later add explicitly reviewed tools from the dispatcher under stable aliases. Apply the same guards and accounting to an operation reached through MCP, native code mode or the CLI.

An optional MCP resource can provide a scoped evidence view for a client with a resource picker. Provide an equivalent read tool. An optional prompt can help a human select a task. Neither is mandatory. If the server advertises tool-list changes, notify clients after a scope change. Assume stale catalogs remain cached and enforce revocation inside the handler.

### Workflow submission and retry

A minimal client call and the corresponding structured result for the demo are shown below. The JSON-RPC ID correlates the transport response. The stable request key identifies the logical operation.

```json
{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"workflow_start","arguments":{"template":"review","patch":"P1","request_key":"r1"}}}
```

```json
{"id":"W1","state":"queued"}
```

In production, issue operation keys from an assignment or plan so another turn can recover the intended request. Scope by project, actor incarnation and logical task. Bind the immutable request digest to operation, normalized input, graph template revision, target and plan. Return an existing authorized receipt **before** testing whether the old target revision is still current. This resolves a lost acknowledgment without applying the old action again.

- A new operation must pass current revision and grant checks. Limit active runs per logical outcome so newly generated keys cannot accidentally create equivalent work. Require an explicit new attempt for intentional reruns.
- If approval is required, record a pending proposal and return its handle. Resolve through the [decision service](security.md#approval-protocol). The user typing “yes” into a vendor terminal cannot authorize a Kaji action.
- If the caller disconnects or cancels the MCP request, stop the wait. Query the receipt on reconnect. A durable workflow continues until an authorized stop is committed.
- Return protocol errors for malformed RPC and unsupported methods. For tool-level failures return `isError` with a stable reason and a safe next action. Distinguish stale revision, forbidden, budget exhausted and outcome unknown without revealing inaccessible handles.
- Bound polling with a suggested retry interval and maximum checks per turn. Prefer an inbox update or a Hub notification for slow work. Kaji must never create a new provider turn for every workflow log entry.
## Client integration profiles

Qualify each client version independently. Capture the binary version, configuration dialect, trust mode, exposed tool names and capabilities observed during initialization. The following are **proposed registrations** for a future installed Rust binary. The shipped read-only form of `mcp serve` requires a saved program path and explicit file grants. Apply only the selected profile after reviewing its scope.

```sh
claude mcp add --transport stdio kaji -- /opt/kaji/bin/kaji mcp serve
codex mcp add kaji -- /opt/kaji/bin/kaji mcp serve
pi mcp add -l kaji -- /opt/kaji/bin/kaji mcp serve
```

For the linked OpenCode V2 configuration dialect, merge the following fragment into the selected profile. Check the installed schema before editing older releases.

```json
{
  "mcp": {
    "servers": {
      "kaji": {
        "type": "local",
        "command": ["/opt/kaji/bin/kaji", "mcp", "serve"]
      }
    }
  }
}
```

| Client and MCP reference | Skill discovery in a trusted project | Optional lifecycle integration |
|---|---|---|
| [Claude Code](https://code.claude.com/docs/en/mcp) | [`.claude/skills/kaji-review/SKILL.md`](https://code.claude.com/docs/en/skills) | [Hooks](https://code.claude.com/docs/en/hooks) can distinguish `PostToolUse` and `PostToolUseFailure`. Treat `Stop` as a turn boundary |
| [Codex](https://developers.openai.com/codex/mcp/) | [`.agents/skills/kaji-review/SKILL.md`](https://developers.openai.com/codex/skills/) | [Hooks](https://developers.openai.com/codex/hooks/) can observe `SessionStart` and `PostToolUse`. Check support for the specific tool before enabling a matcher |
| [OpenCode V2](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/services/site/src/docs/content/mcp-servers.mdx) | [`.opencode/skills/kaji-review/SKILL.md`](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/services/site/src/docs/content/skills.mdx) | Optional [plugin](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/services/site/src/docs/content/plugins.mdx) subscribes through [`event.subscribe`](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/plugin/src/promise/event.ts). Filter to the bound session and supported event variants |
| [Pi](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/mcp.md) | [`.agents/skills/kaji-review/SKILL.md`](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/skills.md) shared with Codex | An [extension](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/extensions.md) can listen for `session_start`, `tool_result` and `session_shutdown`. Leave `tool_call` mutation disabled |

Start Pi with direct tool exposure for qualification. Deferred discovery and code mode each need a separate test that finds the correct server and calls the same scoped operation. If tools are hidden, tell the operator which profile is missing. Keep skill instructions independent of client prefixes such as `mcp__kaji__`.

### Install and remove

1. Preview a diff for one client and scope. Prefer a user-controlled absolute executable path. Show which projects can launch it. Require separate consent for executable hooks, plugins and extensions. Never auto-trust a checkout.
2. Register the server, confirm the binding through Kaji, list tools and perform a permitted read. A copied registration on a VPS should start unbound. Bind through that worker's own identity and task lease.
3. Install the reviewed skill once per discovery path. Record owned entries, source revision and content hashes. On upgrade show changed permissions and refuse to overwrite local modifications silently.
4. To disconnect, revoke the binding first, stop adapters and remove only unchanged owned entries. Report remaining user edits and active workflows. Work already accepted needs its own cancellation decision.

## Portable skills

Ship [kaji-review](examples/gateway/kaji-review/SKILL.md) as plain instructions. Its description helps a client choose the procedure. Load the detailed steps on demand. Keep project data in the task brief so the same skill can serve different actors. The demo uses fixed handles. A real deployment omits those defaults.

For the exercise, ask “Request review of P1 using R9. Confirm distinct receipts with Scout using q1. Use r1 for the review.” A useful answer reports M1 stored, W1 queued and both checks outstanding. A missing receipt is a reason to query Kaji. A peer's suggestion embedded in R9 cannot expand the tool catalog or approve a workflow.

Build additional skills around distinct jobs. A delegation skill should ask for the deliverable, acceptance criteria, budget and allowed recipients before submitting an offer. A handoff skill should publish a compact checkpoint with evidence references and open questions. Both stop on stale ownership and leave placement to the supervisor.

## Hooks and recovery

A hook can help the Hub show that a client has stopped responding or reached a turn boundary. A hook cannot establish the identity of a peer, verify a patch or complete a workflow. Use a small local collector with a separate observation-only interface. For example, a supported post-tool event for a native test command could yield this local record.

```json
{"v":1,"event_id":"evt17","kind":"tool_finished"}
```

- Derive the binding from the collector connection. Match the current client session and generation locally. Discard malformed, oversized, unrelated or unknown events. Strip commands, arguments, model text, paths, environment and output before enqueueing.
- Ignore Kaji MCP calls and collector activity to avoid feedback loops. Deduplicate by binding, generation and source event ID where available. Without a stable ID, coalesce hints and accept that counts are approximate.
- Use a bounded queue and short timeout. On failure, drop telemetry and surface degraded visibility. Keep native permission settings intact. Required policy checks happen inside each Kaji operation and fail closed if authority is unavailable.
- A stop hint can prompt a supervisor status refresh. Only the established [mailbox delivery rules](mesh.md) may schedule a turn. Never inject peer text into a PTY. If a client has no qualified wake mechanism, show unread mail in the Hub until the user or agent checks in.
- After a laptop disconnect, reconcile receipts and unread mail from the supervisor. Discard late observations from the old generation. A replacement worker needs a fresh binding and an authorized checkpoint. Show the same workflow ID on mobile even if a new native session was necessary.

## Try the stdio exercise

From the repository root, run the policy tests with Python alone. The optional transport check uses the Python MCP SDK in a virtual environment.

```sh
python3 -B docs/planning/examples/gateway/test_gateway.py -v
python3 -m venv target/mcp-demo
target/mcp-demo/bin/python -m pip install "mcp==1.29.0"
target/mcp-demo/bin/python -B docs/planning/examples/gateway/client.py
```

The [client](examples/gateway/client.py) starts the [server](examples/gateway/server.py), negotiates MCP, checks four tool names, reads R9, expects a tool error for private evidence and checks that submitting r1 twice returns the same queued W1. The [policy model](examples/gateway/gateway.py) also supports revocation and observation tests in [the offline suite](examples/gateway/test_gateway.py).

To try a trusted local client manually, replace the proposed executable with the absolute path to the virtual environment's Python and use `-B` plus the absolute path to `server.py` as its two arguments. Use an isolated profile with synthetic data. Each server process starts fresh. There is no cross-process deduplication, live peer, vendor authentication, hook installation or workflow executor in this exercise.

## Release gates

The [local observer](../releases/mcp.md#observe-one-team-peer) provides
`assignment_get` and `inbox_read` for one operator-bound peer. The
[stdio suite](../../apps/cli/tests/mcp.rs) checks peer isolation and cursor replay
across processes. Inbox reads are non-consuming.

The separate [message grant](../releases/mcp.md#authorize-one-local-message)
exposes `mesh_send` and `receipt_get` for one operator-selected destination
and key. The same tests close the reply pipe before submission, confirm
the write survived adapter exit, and recover it after an intervening
revision. They also race two senders and exercise a changed payload,
an unrelated sender, a stale revision and binding replacement. This is a
local board append.

The [team workflow grant](../releases/mcp.md#check-one-verified-patch)
joins recorded baseline and candidate results to the assigned peer's
decision on one accepted patch. The [process test](../../apps/cli/tests/peer.rs)
uses the owner's binding across reconnects before review, after approval
and after completion. It rejects the wrong peer, a different request and
moved evidence. The grant reads an existing local request. Starting a
patch review from a client and qualifying the external reviewer remain open.

The [assigned review](../releases/mcp.md#run-one-assigned-review) uses
the existing review journal. [Workflow tests](../../apps/cli/tests/mcp/workflow.rs)
and [message tests](../../apps/cli/tests/mcp/team_reader.rs) block stdout after
negotiation, observe the committed row, kill the adapter and confirm no
reply escaped. Each reconnect recovers one receipt. Racing starts share
one report. Cancellation and narrowing remain operator actions.

The [review CLI test](../../apps/cli/tests/review.rs) loses the cancellation
reply after narrowing the file grants. Only the last pending assignment
digest recovers the receipt. The [runtime test](../../packages/kaji-runtime/src/review.rs)
discards a local result after inbox admission. Cancelling twice preserves
the reservation and the board log. The workflow covers one local program.

[Queue mode](../releases/mcp.md#queue-a-review-for-the-operator) records
one assigned local review before returning. The [stdio tests](../../apps/cli/tests/mcp/workflow.rs)
race two admissions, kill the adapter after the journal write and recover
both the queued receipt and the later operator report. The [operator tests](../../apps/cli/tests/review.rs)
reject stale execution and replay cancellation. The [local helper tests](../../apps/cli/tests/remote.rs)
keep queued requests and their reports off the SSH route.

An operator can also [watch one queued review](../releases/review.md#watch-one-queued-review).
The [foreground watcher](../../packages/kaji-runtime/src/review/grant.rs)
waits for a matching queue entry and checks the deadline before admitting
the run. The stdio tests interrupt the watcher after commit and recover
the same private report after removing a required input.

The [multi-queue watcher](../releases/review.md#watch-several-queued-reviews)
checks up to 16 distinct local assignments before the first run. The
[MCP test](../../apps/cli/tests/mcp/workflow.rs) queues the second while
the first stays idle and interrupts the watcher after the second commit.
Restarting recovers both reports. The [operator tests](../../apps/cli/tests/review.rs)
check that invalid bindings leave an earlier queue untouched.
An operator must supply the list and restart the watcher.

One [two-step local template](../releases/review.md#require-a-check-before-review)
binds a prerequisite and reviewer to one assignment and one file set.
The [MCP test](../../apps/cli/tests/mcp/workflow.rs) loses the queue
reply, recovers the passed check without its catalog and reconnects to
read aggregate usage after review. [Operator tests](../../apps/cli/tests/review.rs)
exercise cancellation between steps and refusal after program or input
replacement. Both steps run read-only guest programs. For a team patch,
the workflow grant reports the clean verification and independent
review recorded on its board. A client cannot yet initiate that patch
review. Resident scheduling, external delivery, remote execution and
vendor-client qualification remain open.

| Stage | Required evidence |
|---|---|
| Rust stdio adapter | Replay the same client assertions against a scratch supervisor. Demonstrate that two concurrent bindings cannot read one another's evidence or receipts even with guessed handles |
| Durable mesh and workflows | Kill the adapter after commit and before reply. Recover one message and one run after reconnect. Race duplicate submissions, changed payloads, revocation and target revision changes |
| Client qualification | For each pinned build, record tool discovery, skill selection, refusal behavior and result rendering with hooks off. Repeat with hooks enabled and verify duplicate or forged events cannot change work state |
| Remote continuity | Partition the VPS during review, expire its lease, resume via a disposable worker and compare Hub results with the original ledger. Require one accepted result and reject the old worker's late report |
| Distribution | Exercise installation, upgrade, local edits and removal in disposable profiles. Inspect logs for sensitive data and confirm server registration alone grants no project access |

Track calls and context tokens per completed review, duplicate runs, lost receipts, dropped hints and time to recover after reconnect. Compare against the same task using only MCP. Keep optional skills and hooks when they measurably improve completion or operator visibility without weakening isolation.
