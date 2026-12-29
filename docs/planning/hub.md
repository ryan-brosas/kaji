# Kaji Hub • control a workflow from anywhere

[Interactive offline mockup](examples/hub.html) · [Session continuity](continuity.md) · [Component contracts](components.md) · [Runtime design](design.md) · [Approval protocol](security.md#approval-protocol) · [Storage and sync](storage.md) · [Daemon protocol](daemon.md) · [Environment lifecycle](environments.md) · [Herdr terminals](herdr.md)

**One project, one workflow history, many execution environments.** Start from the terminal, inspect progress on a phone, send a test to another VPS and review the resulting patch on a laptop. The phone can disconnect without interrupting the run. The opt-in Linux [viewer](../releases/hub.md) supports read-only access to one local CLI session. The standalone HTML demo uses simulated data. Remote control and placement remain proposals.

## Mobile first

Start with a responsive web app that can be installed as a PWA. One client covers desktop and phone. A native shell can follow if device integration warrants it.

| View | Primary interaction on a phone |
|---|---|
| Inbox | See blocked runs, failed checks, spend warnings and resource cleanup first. Open a notification to fetch the latest decision |
| Projects | Resume the same session as the CLI, send a prompt or steer an actor. Show the base revision and whether local edits are included |
| Workflow | Follow a list of steps with owner, machine, elapsed time and outcome. Expand a step for evidence. Desktop adds a dependency graph alongside the list |
| Add step | Pick a predecessor, goal, input artifacts and eligible destination. Choose sequential work or fan-out. Show why ineligible targets are unavailable |
| Review | Inspect a bounded diff, command, requested grants, destination, retention and cost before approving. Open large diffs on desktop |
| Environments | Connect a machine, inspect capabilities, drain a worker, rotate its identity or release a sandbox. Distinguish offline from retired |

The initial mobile experience prioritizes decisions, delegation and evidence over terminal emulation. Notifications carry opaque links and generic status. Never approve from a lock-screen action. Cache the static app shell only. When offline, show the last sync time and disable effectful controls. Reconnect before submitting an approval.

Use the [context inspector](context.md#inspect-and-correct-memory) to preview shared extracts, inspect prompt costs and correct stale evidence from a phone.

The [model picker and attempt timeline](providers.md#switch-models-without-losing-the-session) show the active route, affected actor, retry countdown and proposed changes to cost or data destination.

## Topology

```mermaid
flowchart TB
  P["Mobile web and desktop"] --> H["Kaji Hub · authenticated commands and views"]
  C["Kaji CLI · remote profile"] --> H
  H --> S["Resident Rust supervisor"]
  S --> J["Project journal · decisions · outbox"]
  S --> A["Artifact store"]
  S --> R["Placement and runner adapters"]
  R --> L["Local workspace or SSH tools"]
  R --> V["Connected VPS workers"]
  R --> D["Disposable sandbox provider"]
  R --> T["Hosted task provider"]
```

A single-user installation runs the hub and resident supervisor together on an always-on VPS. Begin with loopback behind a private network or authenticated HTTPS gateway. A laptop-only installation is reachable while the laptop is online. The ordinary local CLI still works without a hub. Publishing a local session to the hub requires an explicit transfer of ownership and permitted artifacts. Never let two stores independently schedule the same workflow.

The browser submits commands and reads projections. It holds no SSH keys, model credentials or cloud tokens. One authoritative Rust supervisor accepts or rejects commands and writes durable state. A remote worker controls only its leased attempt. In a multi-host deployment, workers connect outbound using mutually authenticated transport. No public inbound worker shell is required.

### Component responsibilities

| Component | Contract |
|---|---|
| Hub gateway | Authenticate users, authorize each project and operation, validate requests, forward commands and stream selected events. Route through the same decision and dispatch services as CLI |
| Project projection | Rebuild mobile lists, graph and inbox from journal facts. UI extensions contribute scoped panels and actions. Removing a panel cannot change execution policy |
| Environment directory | Track owner, transport, supported operations, trust level, platform, capacity, health, data restrictions and lease expiry. Store references to credentials |
| Placement service | Filter by policy and required capabilities before considering cost, locality and queue time. Respect an explicitly selected machine or stop with a reason |
| Runner adapter | Prepare, start, inspect, attach, collect and release by stable run identity. Declare optional cancel, pause, interactive steering and log streaming separately |
| Artifact transfer | Authorize each source and recipient. Move immutable inputs and results with size bounds, expiry and integrity verification |
| Notification service | Deliver deduplicated reminders from the outbox. Recheck access when a deep link opens |

Use DSH's [remote facade](https://github.com/ryan-brosas/deepseek-harness/tree/31156978c1a7188c458fe4d560c7699e07af1edf/packages/api/remotes) for session resolution ideas, its [connection client](https://github.com/ryan-brosas/deepseek-harness/tree/31156978c1a7188c458fe4d560c7699e07af1edf/packages/client/connection) for reconnect tests and [DSH Fabric's client](https://github.com/monotykamary/dsh-fabric/tree/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/packages/client-ui/src/client) for topology and activity views. Keep one participant directory and project the UI from it.

## Connect environments by capability

| Destination | How to connect | Honest limits |
|---|---|---|
| Existing SSH VPS | Operator registers an approved endpoint and verifies its host identity. Bind the file and process adapter to one workspace | Session-bound commands may become indeterminate after disconnect. Do not promise durable execution |
| Resident Kaji worker | Pair with a short-lived single-use code. Confirm device fingerprint, project and allowed operations. Issue a revocable machine identity | Leased jobs can outlive the UI. No host-wide credentials or implicit trust of sibling projects |
| Disposable box | Configure provider account, approved image, region, quota, maximum lifetime and deletion policy | Require working export and cleanup before scheduling writes. Track unresolved charges through provider confirmation |
| Codex Cloud | Use a trusted, authenticated adapter for an existing Codex environment and accessible repository branch | Hosted coding task. Do not assume shell access, arbitrary image control, a Kaji daemon, cancellation, streaming or unpublished patch transfer |
| Other providers | Supply a versioned runner adapter and run the capability conformance suite | Only advertise operations verified for the installed version and account |

**Codex feasibility.** The [Codex Cloud product](https://developers.openai.com/codex/cloud/) is a hosted task environment. Local help for experimental CLI version 0.172.0-alpha.2 showed `codex cloud exec --env <id> --branch <branch>`, `status`, `list`, `diff` and `apply`. Probe the installed version before enabling the adapter. Test authentication, task ID parsing, status mapping, exact revision evidence and diff retrieval against an authorized fixture before enabling real submissions. Use a server-side structured invocation, never interpolate user text into a shell. No cancellation command appeared in that help. A missing task ID after submit requires reconciliation. Never infer a match from task title alone. If the integration is unavailable, offer an explicit external handoff with manual result import.

## Expand a running workflow

The Hub uses the [shared task board and workflow rules](orchestration.md#workflows-and-scheduling) for every change. The CLI and phone see the same claims, blockers and evidence.

1. A lead on VPS A identifies a bug at base commit B. The user selects **Add step** on mobile and approves a builder on an ephemeral Linux box. The box receives the allowed snapshot, a task brief and a restricted upload capability.
2. The builder exports patch P, tests and logs. The hub verifies the export and records the result before destroying the sandbox. Workers never need access to one another.
3. The user selects **Verify on another machine**. Two independent steps consume B + P on VPS B and a fresh disposable box. Reserve both budgets atomically and expose the cost ceiling before launch. If a target cannot run the required architecture or receive P, show the specific conflict.
4. A hosted Codex task may independently review B. To review P, it needs an explicitly authorized accessible candidate branch and evidence of the correct revision. Never push private changes as a side effect of selecting a destination. A base-only review does not satisfy a candidate verification gate.
5. A final review depends on both required verification reports for the exact same patch digest. A revised patch invalidates those approvals. The user can inspect, request changes or approve a separate apply operation against the current checkout.

Adding a step creates a new graph revision. Check for cycles and stale edits before commit. Existing attempts retain their original inputs. Moving running work means requesting a checkpoint or collecting a patch, settling the previous attempt and creating a new attempt from explicit artifacts. A provider without checkpoint support cannot promise live migration.

## Command and failure contracts

- A command includes project ID, command ID, expected resource revision and typed payload. Derive user identity from the authenticated session. Store the request digest and outcome under the same project and caller. A repeated ID with identical input returns the original receipt. Reject reuse with changed input.
- Return a projection snapshot with its event cursor. Stream later events over authenticated HTTPS using server-sent events and resume by cursor. If history expired, request a fresh snapshot. Keep token deltas separate from durable decisions and receipts.
- Two devices approving the same request race against one pending revision. Only one transition commits. Bind the approval to the action, destination, snapshot, data transfer, budget and expiration. Recheck current permissions at dispatch.
- Lease attempts with a monotonically increasing epoch. Fence stale reports. A missed heartbeat marks a worker unreachable. Do not automatically repeat an external effect. Inspect the provider locator, reconcile charges and record uncertainty.
- Distinguish stopping future workflow steps from stopping an external job. If cancellation is unavailable, show that the provider may still be running. Surface release failures until confirmed. Enforce independent sandbox expiry.
- Require secure sessions, origin and CSRF checks, project-level role checks, redacted logs and short-lived artifact grants. Revoke access on device loss. Never let untrusted repository config enroll machines or route uploads.

## Release gates

Gate 1 has a bounded local implementation. The [host](../../apps/cli/src/hub.rs)
serves a [browser client](../../apps/hub/app.js) through a private Unix
socket. A trusted HTTPS gateway must authenticate each request. The
[socket tests](../../apps/cli/tests/inspect/hub.rs) check the viewer identity,
origin, exact trace bytes, and Inspector revocation in both modes.

A local Chromium check used two viewport sizes and a loopback HTTPS
gateway. One client disconnected after a tool settled. After CLI
recovery, both clients showed the same history with one answer in each
mode. The check also covered keyboard focus and loss of viewer access.

An in-flight check used the ordinary CLI with the scripted profile.
On Linux, `strace` delayed a fixture file open during the first search
for six seconds. The phone-sized Chromium client went offline before
the search settled. The CLI finished while that client was offline.
Both clients then showed the same history with one answer. In direct
and guest modes, file-open counts matched a separate uninterrupted run.

The viewer polls one [bounded page](../releases/hub.md#read-an-earlier-page)
at a time. The [journal](../../packages/kaji-runtime/src/journal/trace.rs)
projects each page from one verified snapshot. The host keeps the
journal cursors private. The socket test
`hub_walks_pinned_history_while_the_cli_appends` compares adjacent
windows with CLI exports across a concurrent append. A local browser
check covered three pages in both modes, a reconnect on the middle
page, and a return to the latest page after a Hub restart.

Programmatic clients can [resume a structural stream](../releases/hub.md#resume-a-structural-event-stream)
with an opaque event ID. The server emits short server-sent event streams
over the same private socket. It reads the journal without opening a new
owner. The socket tests cover a live append, multiple batches on reconnect,
a repeated position, a Hub restart and a full stream pool. A local HTTP/1.1
check used chunked responses with scripted direct and guest sessions.
Both resumed with one answer and an idle read at the new head.

The browser still polls complete snapshots for pinned history and the
Inspector. Browser streaming, physical phone and production gateway
qualification, and gates 2 through 5 remain open.

1. **Read-only hub.** Show one live CLI session on a phone and desktop. Disconnect during a tool call and recover the same history without duplicate outcomes.
2. **Control.** Add steering, approval and scope-limited stop. Race two devices on one decision, expire a session and verify a revoked viewer loses event access.
3. **Two machines.** Pair a resident VPS, hand off a clean snapshot and verify an exported patch on a second environment. Reject a stale worker after reconnect.
4. **Disposable execution.** Kill the hub immediately after provisioning. Recover by locator, collect evidence and confirm cleanup or report the unresolved resource.
5. **Hosted adapters.** Run the Codex eligibility probe and a separately authorized test task. Reject unsupported controls and unverified revision claims. No production integration is implied by the mockup.
