# Daemon and communication protocols

[Planning index](README.md) · [Storage](storage.md) · [Hub](hub.md) · [Security](security.md) · [Rust protocol exercise](examples/protocol/src/main.rs) · [Environment lifecycle](environments.md) · [Herdr terminals](herdr.md)

**The terminal can disappear while a run continues.** Put scheduling and durable command handling in a resident Rust supervisor. Give the CLI, TUI and phone the same command semantics. Connect remote workers through a separate, narrower interface. Start local and require an explicit choice to expose a Hub.

The [stdio reader](../releases/session-protocol.md) ships with the opt-in
inspect build. It reads one existing session. The optional
[local daemon](../releases/daemon.md) owns one scripted session on
Linux. Project scheduling, network protocols and worker operations
below remain proposed. The
[offline exercise](#try-the-protocol) simulates steering and delivery.

## One project, one authority

```mermaid
flowchart LR
  C[CLI] -->|local IPC| D
  T[TUI] -->|local IPC| D
  P[Mobile web] -->|HTTPS + SSE| H[Hub gateway]
  R[Remote CLI or TUI] -->|HTTPS + SSE| H
  H --> D[Project supervisor]
  W[Enrolled worker] -->|outbound mTLS| G[Worker gateway]
  G --> D
  D --> J[(Journal and outbox)]
  D --> A[Artifact service]
  D --> E[Workspace adapter]
  E -->|stdio or SSH| X[pi-env]
```

The diagram shows alternative attachments to the same authority. In local mode D lives on the laptop. In hosted mode D lives on the Hub machine and local IPC is available on that machine. A laptop pointing at a remote project uses the remote client path. If it also supplies a workspace, its worker connection has a separate identity. A CLI invocation must never start a second scheduler because the configured Hub is unreachable.

| Participant | Owns | Disconnect behavior |
|---|---|---|
| CLI | Parse commands, submit, optionally wait, format text or JSON | Drop the wait. Print a durable handle once accepted |
| TUI | Drafts, focus, local projection and progress rendering | Preserve the last applied cursor. Reconnect without resending text |
| Hub gateway | Device authentication, browser sessions, request limits, authorized views | Reconstruct subscriptions from storage. No exclusive lock on the conversation |
| Project supervisor | Actor scheduling, command admission, decisions, leases, journal and outbox | Recover from durable records before becoming ready |
| Enrolled worker | One or more bounded leased attempts, report spool and local cancellation | Stop new admissions. Continue only explicitly offline-safe work within its lease |
| Workspace helper | Scoped file and process operations within one selected environment | Follow the helper's specific process lifetime contract. Never assume a shell survived |

A terminal can attach to many projects by opening independent authenticated contexts. Actors exchange durable messages through the [mesh](orchestration.md). No client needs a direct address for another actor, a model credential or a database handle.

## Local process lifecycle

Start with one per-user daemon and independent project supervisors. Run the gateway and scheduler in the same Rust process initially. A service manager can keep the Hub resident. Keep the scheduler embeddable for a foreground CLI session and tests. Foreground mode acquires the same project ownership lock and must disclose that closing the process ends supervision.

1. **Locate.** Resolve an explicit profile before user defaults. Keep project authority mappings and runtime paths outside the checkout. Use a private user runtime directory and Unix domain socket on Unix, a user-restricted named pipe on Windows. Verify peer identity and endpoint ownership. No listening TCP port by default.
2. **Start.** Attempt a bounded connection. For a local profile only, serialize competing launchers with an OS lock, probe again, launch once and wait for readiness with a deadline. Remove a stale socket only under the launch lock after checking ownership and absence of a live listener. A PID or timeout alone is insufficient.
3. **Recover.** Acquire the exclusive project writer lock before opening the scheduler. Check schema, reconcile unfinished effects and restore actor timers. Report process liveness separately from project readiness. Allow authorized diagnostics while a project is recovering.
4. **Serve.** Share bounded transport and provider pools by compatible credential and policy scope. Give each actor a serialized mailbox. Evict idle projections, retaining durable state. Add process shards only after measuring queue delay, memory and failure isolation. Keep one writer per project across any shard change.
5. **Drain.** Advertise draining, refuse new starts, accept cancellation and outstanding reports, persist receipts and wait for safe boundaries. Idle exit requires no clients, active work, pending delivery or timers needing a resident scheduler. A hosted supervisor stays resident. A forced shutdown leaves uncertain effects for recovery.

For an upgrade, negotiate with the running daemon first. If incompatible, display the running version and supported range. Drain before replacing the binary, release ownership only after checkpointing, then reopen and verify the store. A newer socket name cannot authorize a second writer. Rollback must respect [storage migration rules](storage.md).

## Transport choices

| Link | Initial binding | Reason |
|---|---|---|
| Local control and subscriptions | LF-delimited UTF-8 JSON over private IPC | Same decoder for socket and child-process tests. Easy to inspect and implement in other languages |
| Script or editor integration | Explicit stdio adapter using the same JSONL records | stdout carries frames only. Diagnostics go to stderr. The adapter may attach to a resident supervisor |
| Remote clients and mobile web | HTTPS JSON commands and queries, server-sent events for notifications | Browser support, independent request timeouts and cursor-based catch-up |
| Enrolled workers | Outbound mutually authenticated HTTPS with bounded long-poll for assignments and POST for reports, renewals and cancellation acknowledgments | Works behind NAT. Reuse one authenticated connection pool and keep control independent of log uploads |
| Large artifacts | Separate authorized upload and range-download operations | Keep patches, media and logs off control queues. Verify bytes before accepting references |
| Workspace helper | Pi's own binary `pi-env` v1 over local stdio or SSH | Reuse a maintained Rust endpoint behind a scoped workspace adapter |

Do not multiplex a raw PTY, model tokens and approval receipts into one unbounded byte stream. If interactive shell access is later justified, give it a separate authorized, flow-controlled channel with explicit attach and termination semantics. MCP stays behind the [tool dispatcher](code-mode.md). A hosted task integration such as Codex Cloud exposes only the adapter's documented operations.

## Protocol v1

Use a shared Rust crate for Serde wire types, bounded codecs, stable error codes and golden examples. Decode into a typed domain command before dispatch. Keep local runtime types, Rust enum layouts and database rows private. Use opaque string IDs and encode large counters as decimal strings when they may exceed JavaScript's safe integer range.

**Connection states** are connecting → authenticated → negotiated → ready → draining → closed. For IPC bind the authenticated OS peer first. For HTTP bind the session or machine identity on every request. A hello advertises compatibility. It cannot choose a privileged role.

```json
{"id":"q1","body":{"op":"hello","major":1,"minor":0,"features":["changes","progress"]}}
{"id":"q1","ok":{"major":1,"minor":0,"features":["changes"],"max_bytes":65536,"instance":"D7"}}
```

Reject incompatible majors before mutations. Negotiate the common minor and optional features. Unknown required features fail explicitly. Reject unknown command fields, malformed types and duplicate object keys. Permit only documented additive response fields. A client that cannot interpret a state-changing event must pause and obtain a compatible snapshot or upgrade.

Proposed starting limits are 64 KiB per control record including LF and 32 outstanding requests per connection. Measure and tune them. Read bytes incrementally, split on LF only, accept CRLF and decode complete records. Reject an oversized record before unbounded allocation. Close on truncated framing. A malformed complete record returns a sanitized error with a null ID when correlation is impossible. Bound nesting, decoded collections and total queued bytes too.

### Separate request lifetime from work lifetime

```json
{"id":"q2","body":{"op":"steer","project":"K","session":"S1","actor":"lead","command":"C1","expected":12,"text":"Check the failing test"}}
{"id":"q2","ok":{"command":"C1","status":"accepted","revision":13,"run":"R17"}}
```

| Identifier | Scope and lifetime |
|---|---|
| `id` | Correlates a request with one terminal response. Unique among in-flight requests on a connection. Replies may arrive out of order |
| `command` | Stable across transport retries. Key by project, authenticated principal and command ID. Compare the complete normalized payload |
| `run`, `attempt`, `effect` | Logical work, execution try and individual side effect. Continue across client reconnects |
| `subscription`, `cursor` | Authorized view and last applied position. Never substitute a request ID or public project sequence |
| `report` | Stable per enrolled worker instance across delivery attempts. Independent of the task lease and HTTP request ID |

An accepted receipt means the supervisor committed admission and its outbox entry. An actor can still fail later. Resolve the command receipt before retrying a lost response. An identical retry retrieves the original authorized receipt even when the expected revision has advanced. Different payload under the same ID is a conflict. An expired idempotency window requires reconciliation.

### Remote client mapping

The following names describe the proposed HTTP surface. Local adapters call the same service methods. Project K is illustrative.

| Operation | HTTP binding | Key contract |
|---|---|---|
| Negotiate | `GET /v1/capabilities` | Protocol range, features and limits. Authenticate before revealing project details |
| Open | `GET /v1/projects/K/snapshot` | Authorized state plus cursor from the same consistent read |
| Mutate | `POST /v1/projects/K/commands` | Typed body, stable command ID and target revision. Return 202 for accepted asynchronous work |
| Resolve | `GET /v1/projects/K/commands/C1` | Receipt and linked run, subject to current access |
| Catch up | `GET /v1/projects/K/changes?after=…` | Bounded page and opaque continuation. Bind the cursor to audience, filter, policy and project incarnation |
| Follow | `GET /v1/projects/K/events` | SSE change hints, replaceable progress and keepalives. No authority to mutate |
| Evidence | `GET /v1/projects/K/artifacts/P1` | Reauthorize each request including range reads. Return bytes only for ready objects |

Use a project-scoped session for browser SSE with secure cookies, origin checks and CSRF protection for mutations. Avoid credentials in URLs. Treat cursors as opaque non-authorizing values and redact them from logs. A mobile notification carries a generic deep link. Fetch the current decision before showing the [approval UI](security.md#approval-protocol).

### Follow without losing work

Open a consistent snapshot at H, start the live subscription, then immediately page from H. Repeat until caught up and again on every change hint, stream reconnect, foreground transition or periodic safety poll. Coalesce notifications received during a fetch and perform another read before sleeping. Apply each page and advance its cursor together. Reconnect from the last **applied** cursor even if the browser's SSE transport has observed a newer ID.

A partial model response is replaceable progress keyed by attempt and part. The final committed message replaces it. If the progress queue fills, drop obsolete deltas and send a refresh hint. If the durable consumer falls behind retention, return `reset_required` and install a fresh authorized snapshot. Clear inaccessible data on revocation. Keep unsent text private to the client. A scoped feed may legitimately skip hidden records.

### Stop, detach and time out

- **Cancel a request** ends a local wait or subscription by request ID. It does not undo a committed command.
- **Stop a turn or run** is a durable command naming the target, expected revision and scope. The supervisor stops further admissions and sends cancellation to the current worker. Show requested, acknowledged and settled separately.
- **Detach** removes one client. Other clients, worker leases and outstanding approvals remain active.
- **Deadline exceeded** describes what the caller observed. A timed-out mutation may already have committed. Query its receipt. An external effect with no conclusive result remains uncertain.

## Worker protocol

See [authenticated worker transport](guest-transport.md) for the proposed HTTPS routes, enrollment and certificate lifecycle, renewal rules and checkpoint recovery after reconnect. The [HTTPS gateway design](guest-gateway.md) maps these rules to Axum and rustls, including live certificate rotation and revocation.

The worker opens outbound connections after operator enrollment. Bind its machine certificate to a worker ID, project scope, approved profile and revocation record. Use a fresh instance ID for each worker incarnation. Cap self-reported capabilities by what enrollment and current policy allow. Keep browser and worker routes separate.

```mermaid
sequenceDiagram
    participant T as TUI
    participant D as Supervisor
    participant W as VPS worker
    participant M as Phone
    W->>D: Register instance and poll for work
    T->>D: Start task C1 at revision 12
    D-->>T: Accepted R17
    D-->>W: Offer A1 for snapshot B
    W->>D: Claim A1 with offer revision
    D-->>W: Lease 7, deadlines and scoped handles
    W->>D: Publish P1 and report R1 for A1 lease 7
    D--xW: Receipt lost after commit
    W->>D: Retry identical R1
    D-->>W: Original receipt
    M->>D: Catch up from saved cursor
    D-->>M: One patch ready for review
```

1. **Register and poll.** Advertise protocol version, supported sandbox profiles, available slots, current attempts and recovery locators. Bound long-poll time. A worker can renew leases or report completion while a poll is open.
2. **Offer and claim.** An offer is advisory. Atomically claim the attempt against its revision before execution. Bind the grant to worker instance, attempt, lease epoch, owner epoch, exact inputs, budget and deadline. Persist the claim locally before starting. Repeated delivery of the same claim must attach to existing work.
3. **Renew.** Send bounded heartbeats with active attempt IDs and lease epochs. Renew only on explicit authority acknowledgment. For an initial test profile try 10-second renewals on a 30-second lease, measure jitter and stop admissions conservatively before expiry. A healthy socket alone never renews work. Use monotonic local timers and the authority's expiry decision.
4. **Run.** Verify the workspace and isolation profile. Send progress separately from durable reports. Transfer required artifacts under scoped upload reservations. A trusted adapter may dispatch an admitted workspace operation through `pi-env`. Never forward arbitrary control records to a shell.
5. **Settle.** Store the report in the worker spool before transmission. Check existing report receipts before accepting a new transition. Validate the lease, output contract and artifact readiness for new reports. Commit task state, receipt and notification together. Delete local spool entries only after acknowledgment.
6. **Recover.** Reconcile active attempts and unsettled reports on reconnect. A missed heartbeat means unreachable. It cannot establish that an effect did not occur. Fence stale results, preserve any evidence for investigation and block conflicting writes until reconciliation. Retire disposable workers only after export and tracked cleanup.

## Failure handling and load

| Condition | Response | Client action |
|---|---|---|
| Incompatible protocol | `incompatible` | Show supported versions and upgrade path. No silent fallback to a new authority |
| No access or wrong channel | `forbidden` | Stop and refresh authorized state. Never retry through another role |
| Outdated target | `stale_revision` | Refresh and display the change. Require a fresh decision for changed effects |
| Reused key with changed input | `id_conflict` | Stop the retry and inspect the original command |
| Worker no longer owns attempt | `stale_lease` | Stop admission, retain evidence and reconcile with supervisor |
| Expired feed | `reset_required` | Replace projection from a snapshot |
| Overload or drain | `busy` or `draining` | Honor retry delay with jitter. Check outstanding receipts before resubmitting |
| No conclusive external receipt | `outcome_unknown` | Show uncertainty and block dependent effects |

Use bounded per-connection queues and fair scheduling across projects. Reserve control capacity for stops, renewals and receipts. Reject excess admissions before committing work. Once accepted, durable delivery survives a socket failure. Keep file transfers separately rate-limited and cap worker spool growth. Disconnect a persistently slow subscriber with a resumable cursor instead of allowing it to exhaust the supervisor.

For the Rust implementation evaluate Tokio local sockets and pipes, bounded channels, Serde, Axum for HTTPS/SSE and a maintained TLS stack. Give each connection one reader, one serialized writer and a cancellation scope for connection-local work. Forward admitted jobs to a longer-lived supervisor scope. Track protocol negotiation failures, queue depth, receipt latency, duplicate deliveries, cursor resets and missed renewals using the [observability plan](observability.md). Never log command bodies or bearer credentials by default.

## Reuse from Pi and Fabric

| Pinned reference | Carry into Kaji | Boundary |
|---|---|---|
| Pi [RPC mode](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/rpc.md) | Strict LF framing, correlated replies, commands and asynchronous events | Add durable command identities and scoped catch-up. A Pi compatibility adapter would translate a documented subset |
| Pi [Rust environment daemon](https://github.com/earendil-works/pi/tree/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/env/daemon) and [wire contract](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/env/docs/protocol.md) | Trial the unchanged binary over stdio, then SSH. Implement sync marker, big-endian frame lengths, request IDs, progress, cancellation and ping in a Rust client | Keep its 16 MiB binary frame limit and startup marker inside the adapter. Require independent transport authentication, confinement and capability checks |
| Fabric [shared daemon](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/shared-daemon.md) and [protocol types](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/daemon/protocol.ts) | User-scoped discovery, versioned handshake, shared model resources, conversation identity, idle eviction and drain gates | Begin with Rust tasks and project writers. Measure before adopting Node's process pool or shard sizes |
| Fabric [shared daemon integration tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/shared-daemon-integration.test.ts) | Concurrent first connection, shared retry and persistent actor reuse | Add competing CLI launches, phone reconnect and lease loss to Rust conformance tests |

Follow the [reuse ledger](upstream.md) before importing code or fixtures. The exercise uses original Rust. No Pi or Fabric wire compatibility is claimed.

## Try the protocol

Run the [stdio example](examples/protocol/src/main.rs) from the repository root with stable Rust. Cargo may fetch locked dependencies on the first build.

```sh
dir=docs/planning/examples/protocol
forge run --no-llvm-fallback --locked --manifest-path "$dir/Cargo.toml" --target-dir target/protocol < "$dir/demo.jsonl"
forge test --no-llvm-fallback --locked --manifest-path "$dir/Cargo.toml" --target-dir target/protocol
```

The [input](examples/protocol/demo.jsonl) sends hello, two identical steering commands with distinct transport IDs, then a changes request. Replies 2 and 3 both return `accepted: 1`. Reply 4 contains exactly one `steer_queued` event. Edit only the second text to see `id_conflict`.

The fixture accepts one synthetic project and principal, one simulated attempt A1 with lease 7, a numeric cursor and 4 KiB lines. The `--worker-fixture` option selects the test channel. Production derives that scope from authenticated transport. The tests reuse the same in-memory host across connections and split input one byte at a time. Restarting the executable clears its state. The exercise has no durable state. The product reader can query existing session receipts. Network listeners, SSE, project admission and worker execution remain open for the daemon.

## Delivery gates

### Local evidence for gate 1

The [shared Rust codec](../../packages/kaji-runtime/src/protocol.rs)
implements v1.0 for an operator-selected session. The
[framing tests](../../packages/kaji-runtime/src/protocol/frame.rs) cover
every byte split in a multiline UTF-8 exchange, both line endings and
the 64 KiB limit. The [connection tests](../../packages/kaji-runtime/tests/protocol.rs)
check negotiation, invalid inputs, duplicate IDs, cancellation and the
32-request limit. They replay the [client examples](../releases/session-protocol.md#client-examples)
against a running owner before and after a command commits.

The [CLI tests](../../apps/cli/tests/inspect/protocol.rs) reconnect to both
direct and guest journals. The reader uses the existing session receipt
and verification paths. A transport ID expires after its reply. Command
IDs and revisions belong to the selected session. The reader cannot
admit work or resolve project-wide commands.

Negotiating [changes](../releases/session-protocol.md#catch-up-after-disconnecting)
adds bounded structural catch-up on both local transports. The
[writer tests](../../packages/kaji-runtime/src/journal/writer.rs) exercise
a smaller byte budget and replay across a checkpoint. The protocol tests
discard a truncated reply and reject a divergent private history with an
identical public trace. Each page requires a full verification. Remote
audiences, filters, server push and revocation remain open.

A local check encoded the same query in Rust and Chromium. Both preserved
a multibyte request ID and the full 128-bit command ID. With the pipe open,
a separate CLI owner added a branch. The reader saw the new revision and
returned the original receipt, even after reconnecting. The browser check
covers record encoding only. There is no browser transport for this codec.

### Local evidence for gate 2

The [launcher](../../apps/cli/src/inspect/daemon.rs) serializes
competing starts on a private directory lock. The
[server](../../apps/cli/src/inspect/daemon/server.rs) owns one session.
It checks the Unix peer user and shares the existing journal writer
across clients. [Control requests](../../packages/kaji-runtime/src/protocol/owner.rs)
use the same admissions and receipts as the Rust API.

The [steering operation](../releases/daemon.md#steer-a-running-turn)
requires the current turn and revision. The journal checks both when
admitting a new command. An identical retry returns its saved receipt.
The [protocol tests](../../packages/kaji-runtime/tests/protocol.rs) race
two requests at the same revision and resume with one applied instruction.
The [replay test](../../packages/kaji-runtime/src/journal/writer.rs)
checks legacy and revision-bound commands across a checkpoint.

The [process tests](../../apps/cli/tests/inspect/daemon.rs) race two
launchers and drop a follow-up reply in both direct and guest modes.
They kill the owner, reopen the same session, retry the command, reject
a changed payload and count one promotion across the full history.
An independent reader follows the same journal through a crash and
resumes at the saved position after a graceful restart.
They also drain with a partial request, keep the restarted owner alive
for queued input and check idle exit after withdrawal. The
[Rust API test](../../packages/kaji-runtime/tests/open.rs) keeps a
paused turn stable as admissions push the tool result out of the
recent event window.

The [work supervisor](../releases/work.md#wait-for-approval-in-one-process)
can wait for one recorded proposal or [several on one board](../releases/work.md#watch-several-proposals-on-one-board).
The [board supervisor](../../packages/kaji-runtime/src/fix/work/supervisor.rs)
holds a separate lock and reads the original deadlines from the work
journals. It skips pending tasks and passes each ready proposal to the
normal runner for a fresh admission check.

The [CLI test](../../apps/cli/tests/work.rs) approves the second task
first, interrupts the watcher and recovers the same result before
approving the first task. Both tasks reach one verification and one
review. The [runtime checks](../../packages/kaji-runtime/src/fix/work/tests.rs)
cover board membership, competing owners, claim release and expiry.
The [lock handoff test](../../packages/kaji-runtime/src/fix/work/supervisor.rs)
keeps a duplicate descriptor open across a normal shutdown. A second
owner can acquire the lock only after the first supervisor drops it.

For [timer-driven checks](../releases/work.md#resume-approved-work-on-a-timer),
the operator keeps the original proposal paths and authorizations in a
private file. Each invocation opens the same board supervisor and exits
when no more results are ready. The [CLI test](../../apps/cli/tests/work.rs)
exits before approval, resumes the second task first and checks that a
repeated invocation preserves the review and reservations. The
[runtime test](../../packages/kaji-runtime/src/fix/work/tests.rs) checks
file permissions and exclusion against a foreground watcher.

The [multi-board supervisor](../releases/work.md#watch-several-boards-together)
accepts up to 16 private lists. It acquires every board lock before
dispatch and rotates between boards after each result. The
[process test](../../apps/cli/tests/work.rs) approves the second board
first, sends SIGTERM, restarts and checks that replay preserves the
review and usage. [Admission tests](../../packages/kaji-runtime/src/fix/work/tests.rs)
cover failed startup, overlapping supervisors and misplaced lists.

Gate 2 remains partial. The host supplies the timer and keeps it running.
Automatic project discovery, Kaji-owned scheduling across host restarts
and live provider ownership remain open. The
socket owner handles one scripted session. The Hub remains read-only.

### Qualification order

1. **Codec.** Test split UTF-8, CRLF, multiple records per read, invalid and oversized frames, duplicate request IDs and incompatible versions. Publish golden examples for Rust and browser clients.
2. **Local daemon.** Race two first launches. Kill the client after commit and reconnect through a new process. Restart the daemon and verify one queued action from persistent receipts. Exercise shutdown with active timers and outstanding decisions.
3. **Hub.** Run the same command suite through local IPC and HTTPS. Disconnect between snapshot and subscription, drop an SSE hint and revoke access mid-page. Verify an identical authorized view with no duplicated approvals.
4. **Worker.** Drop a claim reply, delay a renewal beyond expiry, duplicate a terminal report and retire a machine during upload. Test two workers competing for one attempt. Run the Pi helper compatibility suite locally before SSH.
5. **Upgrade and load.** Mix supported client versions, saturate progress and artifact channels, drain under load and verify stops and renewals still meet their deadlines. Measure attachment latency, RSS per idle actor, reconnect time and unresolved effects.
