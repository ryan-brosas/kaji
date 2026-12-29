# Claude Code, Codex, OpenCode and Pi as Kaji actors

[Planning index](README.md) · [Herdr Core](herdr.md) · [Actor model](orchestration.md) · [Workspaces](workspaces.md) · [Rust example](examples/external_actors.rs) · [Cross-environment mesh](mesh.md) · [Agent gateway](gateway.md) · [Profile sync](profile-sync.md) · [Credentials](credentials.md)

**A team should be able to delegate to an existing coding agent by role, follow its work from a phone and accept its result against the same checks as a native Kaji actor.** The external agent runs its own loop. Herdr Core keeps the interactive process reachable. Kaji owns the task, permissions it can enforce, evidence and next decision.

Rust hosts can opt into [Codex turn observation](../releases/codex.md).
Linux Rust hosts can opt into [one Pi RPC delivery](../releases/pi.md). The host supplies a dedicated process and verifies its identity. The automated tests use a scripted peer. A separate [offline pilot](#offline-pi-pilot) used Pi 1.12.0. The managed bridge and mixed team below remain proposals. The [offline example](#run-the-team-exercise) exercises team rules with synthetic observations. [Kaji's provider layer](providers.md) runs Kaji's own loop.

## A mixed team on one issue

> “Reproduce the duplicate completion. Have Codex fix it, Claude Code review the patch and OpenCode propose a regression test. Let me watch from my phone. Ask before publishing.”

| Kaji actor | Runtime and destination | Receives | Returns |
|---|---|---|---|
| Scout | Pi on an enrolled VPS | Read-only snapshot B and the issue description | Reproduction R9, minimal steps and relevant trace handles |
| Builder | Codex on a second worker | B, R9 and a private worktree | Candidate P1, changed paths and proposed explanation |
| Reviewer | Claude Code on a trusted worker | Read-only B + P1, R9 and the review rubric | Verdict for P1, findings with paths and evidence |
| Test author | OpenCode in its own worktree | B, R9 and the candidate reference | A test proposal F1 scoped to the allowed test files |
| Verifier | Ordinary supervised job on a disposable box | Frozen inputs and a trusted test recipe | Expected failure on B + F1 and passing results on B + P1 + F1 |

These assignments are illustrative. Choose by verified capabilities, account access, policy and cost. Role semantics stay stable if the operator replaces a runtime.

```mermaid
flowchart LR
    P[Pi reproduces R9] --> C[Codex proposes P1]
    C --> R[Claude Code reviews P1]
    C --> O[OpenCode proposes F1]
    O --> V[Clean runner verifies]
    R --> J{Same candidate?}
    V --> J
    J -->|yes| H[Operator decision]
    J -->|revision changed| C
```

The coordinator freezes the base and hands out independent leases. No teammate needs to forward the entire conversation or edit another writer's checkout. When Reviewer requests changes, deliver a bounded finding to Builder and mark the review unsatisfied. A new P2 invalidates P1-specific approvals and verification. If F1 will ship with the fix, assemble a new combined candidate and review that exact tree before publication. A review of P1 alone can only cover P1. The example below treats the proposed test as verification-only evidence.

A user can swap Builder from Codex to Pi midway. First fence the old attempt, reconcile uncertain writes and export the last verified workspace. Start a new actor attempt using the task summary, evidence, pending questions and patch. Preserve the original external session as provenance. Cross-client handoff cannot transplant a vendor's live conversation or private state.

## Two execution modes through Core

### Interactive mode

The worker starts the actual CLI with `terminal.run` in the prepared workspace. An authorized user watches the vendor's TUI through `terminal.attach`. For a known compatible interactive prompt, the worker may use one serialized `terminal.send` to submit a task. That operation pastes text and presses Enter. A program can be in an editor, an approval dialog or a shell instead. Require a verified ready state or human submission. Never use screen matching as authority to send.

Offer this mode for human-led work and observing existing sessions. On import, select the exact terminal, verify ownership and establish a new binding. Default to watch only. An uninstrumented terminal can be a useful teammate with manual result capture. It cannot qualify for unattended tasks that demand structured approval or reliable turn correlation.

### Managed mode

Launch a trusted `kaji-agent-bridge` program under Herdr for the attempt. The bridge owns one external agent process or private server connection. Herdr sees a human-readable status console. The native protocol travels over dedicated pipes or a private endpoint. The bridge sends typed observations to Kaji through an authenticated worker-local channel. A managed view displays the bridge console. It cannot display a vendor TUI that the structured client never launched.

```text
TUI / phone ── commands and views ── project supervisor
                                          │ leased attempt
                                  trusted worker adapter
                                  ├─ Core RPC → terminal t7 → bridge console
                                  └─ typed control ↔ bridge → private agent protocol
                                                         ├─ Claude Code stream JSON
                                                         ├─ Codex app-server
                                                         ├─ OpenCode private HTTP
                                                         └─ Pi RPC
```

Keep machine output away from PTY echo, line editing, unrelated diagnostics and escape sequences. The bridge supervises its child and drains stderr separately. Do not start a second interactive CLI on the same session while a managed driver is writing. If the user needs a true vendor TUI, offer an explicit switch only after settlement, release and a verified vendor resume capability. Otherwise keep the current mode.

An existing private OpenCode service can own the agent process independently. Record that external lifetime and restrict Herdr's role to the bridge. Closing that terminal cannot establish that server-side execution ended.

## Adapter contracts

Use compiled Rust factories behind `ExternalAgentAdapter`. Give every installed adapter a versioned capability record. Probe its CLI help or negotiated schema against approved fixtures before admission. Mark unsupported or untested features unavailable. Pin the adapter version, CLI build, engine profile, account reference, machine, workspace, instructions, tool policy and effective permissions for each attempt.

| Operation | Required behavior |
|---|---|
| `prepare` | Resolve an approved executable or endpoint, minimal environment, sandbox and identity. Produce an immutable launch specification and recovery key |
| `start / attach` | Establish one driver, subscribe before sending and persist the stable Core address plus available vendor session locator |
| `submit` | Bind a Kaji message ID to one vendor request or explicit human delivery. Persist intent before transmission. Return the actual acknowledgment category |
| `observe` | Normalize progress, message acceptance, permission requests, settlement, usage, errors and process loss. Preserve typed source identifiers |
| `steer / follow_up` | Invoke verified native semantics. Otherwise keep the message queued in Kaji until idle. Never silently turn steering into an interrupt |
| `interrupt / stop` | Request scoped cancellation. Track command acknowledgment, turn settlement and process or remote execution termination separately |
| `collect` | Validate result shape, capture authorized Git changes and link artifacts to the attempt. Leave acceptance to the independent verifier |
| `resume` | Reconcile the previous program and native session before sending. Refuse ambiguous identity, changed account or unverified workspace |

Keep one active input owner per program generation. Native request IDs, Kaji task IDs, Core addresses and provider session locators have separate lifetimes. A transport restart may require new stream IDs while the task remains unchanged.

### Claude Code

Use the interactive `claude` CLI for a human-operated terminal. For the managed bridge evaluate `claude -p --input-format stream-json --output-format stream-json --verbose`. Validate the installed version's input envelope and final result schema. Subscribe before the first request. Use partial messages only for progress. Inspect the final result for errors, stop conditions and available usage before marking a turn settled.

Store the returned session reference with its account and workspace binding. For subsequent processes use an explicit `--resume <session-id>` only when supported. Avoid picking the latest session in a shared directory. Test that the actual conversation was resumed. An external tool permission request may use the documented `--permission-prompt-tool` MCP route when configured and qualified. Keep that route narrow, bind each response to a live request and deny on adapter failure. Do not assume complete tool mediation from stream output alone.

The flags above were checked against the [Claude Code CLI reference](https://code.claude.com/docs/en/cli-reference). Vendor-specific event fixtures and permission coverage still require a live qualification run.

### Codex

Use the interactive `codex` CLI for human takeover. In managed mode start `codex app-server` on private stdio. Complete the initialization handshake, start or resume an explicit thread, then start a turn. Persist the thread ID and turn ID separately. Record item updates for progress and match `turn/completed` to the active turn. Check its status and error before claiming success.

Map active steering to `turn/steer` with the expected turn identity, and cancellation to `turn/interrupt` when supported. Route server-initiated `item/commandExecution/requestApproval` and `item/fileChange/requestApproval` through the decision service. Only reply with a supported decision for the exact outstanding request. On reconnect read the thread and reconcile the pending turn before dispatching further input. Treat Codex Cloud as a separate [hosted task integration](environments.md).

The [Codex app-server reference](https://developers.openai.com/codex/app-server/) and locally generated schema from `codex-cli 0.172.0-alpha.2` include the listed thread, turn and approval methods. This validates names at one revision. A running client must check its supported contract.

### OpenCode

For interactive use launch `opencode` in the isolated workspace. Prefer a dedicated private OpenCode server for managed operation. Bind the service instance, project location and session ID. The [inspected session API](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/protocol/src/groups/session.ts) defines `POST /api/session` and `POST /api/session/:sessionID/prompt`. Supply a stable supported message ID for retries. At this revision a repeated ID returns the original item in its session. Kaji also compares the request digest before retrying.

A prompt response means queued. Subscribe to the session execution events or use the version-specific experimental wait operation and read back the matching reply. Correlate the message and execution before settlement. Canceling a queued inbox item differs from interrupting active execution. Use the [permission reply API](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/protocol/src/groups/permission.ts) only for requests associated with this binding. Check the server's API before enabling any route. Older releases can expose different paths.

### Pi

Launch `pi` for a human TUI or `pi --mode rpc` as the bridge's child. Use an explicit session store if resume is required. Send strict LF-delimited records over pipes. Install the event listener before `prompt`. Match the response ID and distinguish `started`, `queued` and `handled`. A handled command can finish without a model run. Avoid waiting forever for a settlement that will never arrive.

The [Pi RPC contract](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/rpc.md) distinguishes `agent_end` from `agent_settled`. Retries, compaction and queued work may continue after the first. Keep one outstanding task per Pi session unless exact attribution is proven. Use the documented [steer, follow-up and abort commands](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/rpc-commands.md). Validate final messages and required evidence separately. Qualify Pi with Fabric enabled as a distinct profile because extension commands can consume prompts and nested execution changes the available effects.

## Working together without a shared transcript

All four actors use Kaji mailboxes, the same task board and scoped artifact references. A native protocol message is an implementation detail of delivery. A typical assignment projected by the worker might be

```json
{
  "message": "M38",
  "task": "review-17",
  "attempt": "A3",
  "recipient": "reviewer",
  "goal": "Check whether the patch preserves distinct completions.",
  "inputs": ["base:B", "reproduction:R9", "patch:P1"],
  "result_contract": "review.v1",
  "deadline": "2030-01-01T12:00:00Z"
}
```

The bridge resolves only authorized references. The assignment is descriptive data. Trusted metadata such as sender, lease, grants and expiry are bound by the host. A reply can include a structured finding, reproduction command or link to a file range. Validate the path against the pinned tree and store a bounded report. An agent cannot self-assign a new role by returning different IDs.

- **Ask a peer.** Builder requests clarification from Scout. The supervisor records a message, checks the contact policy and wakes Scout if permitted. Deliver the answer at Builder's next safe boundary. Do not paste unsolicited replies into an active terminal.
- **Delegate.** An adapter may expose a small Kaji messaging tool through an approved native extension or MCP binding. It can propose a child task, read an assigned artifact or report a result. The board resolves participants and enforces budgets, fan-out, depth and deadlines. Disable independent native subagent creation when it cannot be accounted for and the workflow requires bounded delegation.
- **Share evidence.** Publish the minimal referenced result, never a provider transcript, private reasoning, terminal scrollback or credentials. Check the destination model and worker before sharing. A reviewer without access can request a redacted extract.
- **Handle disagreement.** A failing independent test or blocking review keeps the join closed. Deliver the specific finding to the writer and request a new proposal. Require a fresh review for changed inputs. An operator may stop the workflow without declaring success.

[Herdr templates](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/docs/templates.md) are useful examples of launching a role with initial instructions. Import reviewed descriptions as draft actor profiles. Treat the executable separately. Core's child terminals, sends, waits and parent notes are useful for ad hoc supervision. Avoid dual scheduling. A Kaji-managed team must not allow both direct `hc send` and a mailbox retry to submit the same assignment. Do not give actors broad Core API access to implement peer messaging.

## Delivery and recovery rules

```text
assigned → delivery intent → accepted or queued → active → settled
                                                        └─ collect → verify → board decision
                     ↘ unknown delivery → reconcile before another send
```

| Observation | What the supervisor can conclude |
|---|---|
| Herdr reports `working`, `done` or `blocked` | Display a program hint. Missing OSC 7501 support means unknown |
| Native request accepted | The adapter has an acknowledgment. The task remains open |
| Client reports a successful turn | Inspect the correlated output and workspace. A proposed patch still needs verification |
| Terminal exits with code zero | Record the exit. Require the expected result or show incomplete evidence |
| Native input accepted but acknowledgment lost | Query vendor history by stable ID when possible. Otherwise mark delivery uncertain and request reconciliation. Never blindly repeat a PTY send |
| Core returns a replacement shell or a new process generation | Fence pending input and old reports. Reopen watch mode. Resume only through the verified vendor adapter |
| Operator takes control | Stop automated input and settle any in-flight send. Record the intervention and recheck the workspace before automation resumes |
| Worker disappears after editing | Preserve the last verified artifact and unknown effects. Use the [handoff protocol](continuity.md) before reassignment |

Deduplicate normalized reports by project, actor, attempt and message ID with a payload digest. Bind receipts to the program generation and lease. Never let a delayed event from the previous occupant of a terminal satisfy the current task. A duplicate accepted report returns its original receipt. A changed payload using that ID is a conflict.

### Permissions and lifecycle

The [Core trust contract](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/docs/security.md) gives connected clients account-level control. Use a dedicated trusted worker adapter and enforce isolation between its control endpoint and each agent. Verify actual inherited environment, configuration, plugins, credentials and network access. If isolation is unavailable, restrict the integration to an explicitly trusted operator workload. A read-only instruction is insufficient to constrain an agent with write access.

A reviewed native permission bridge may translate one live request into a [Kaji approval](security.md#approval-protocol). Bind it to the exact action, program generation, request ID, account, workspace, expected input and expiry. Route the reply only to that pending native request. Reject stale decisions. If complete mediation is required and the adapter cannot supply it, refuse placement. Never automate a blanket approval or infer permission from terminal text.

Cap total runtime, concurrent actors and external resource usage. Record model spend only when available. Unknown vendor usage is not zero. Reject work requiring an enforceable cost ceiling when the runner cannot provide one. After interruption check both native execution and supervised descendants before releasing a worktree. A Core terminal ending does not guarantee all detached jobs have stopped.

## TUI and mobile experience

The roster should distinguish actor identity, vendor, driver mode, workspace and current confidence. Example rows during one review cycle follow.

```text
Scout       Pi           RPC       vps-1   R9 verified
Builder     Codex        bridge    vps-2   P1 submitted · watch
Reviewer    Claude Code  terminal  vps-3   reported blocked · inspect
Test author OpenCode     server    box-4   prompt queued · awaiting reply
Verifier    process      isolated  box-5   waiting for F1
```

Selecting Reviewer opens the task, available evidence and permitted operations. “Message actor” queues structured work. “Watch terminal” opens the [Herdr viewer](herdr.md). “Take control” requests a separate short-lived input lease for an interactive terminal. “Resolve permission” opens a trusted decision only if an authenticated request exists. A bridge console should show its supported actions without offering arbitrary keyboard passthrough. A phone can disconnect without canceling the team.

## Run the team exercise

From the repository root, run the demo and tests with [pinned Prism Forge](verification.md#prism-forge).

```sh
forge run --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/fixtures/Cargo.toml --target-dir target/fixtures --bin external_actors
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/fixtures/Cargo.toml --target-dir target/fixtures --bin external_actors
```

The [Rust exercise](examples/external_actors.rs) feeds synthetic normalized reports into a single task graph. The demonstration ignores terminal status for acceptance, waits for an independent test result and rejects a report from a replaced Codex process. Tests cover both join orders, duplicate versus conflicting reports, stale evidence, replacement and self-review. The fixture assumes trusted adapter observations, fixed actors, one project and one task per role. Numeric revisions stand in for immutable artifact identities. It neither parses vendor wire formats nor invokes real CLIs, Core or models.

## Offline Pi pilot

A temporary Linux Rust host used the [delivery API](../releases/pi.md) with the
[published Pi 1.12.0 bundle](https://www.npmjs.com/package/@earendil-works/pi-coding-agent/v/1.12.0),
Node 24.22.3 and jiti 2.7.0. Each process had a private home, no tools, no
account credentials and no route off the machine. The tests used dedicated
RPC pipes and drained stderr separately.

| Exercise | Observed result |
| --- | --- |
| Handled command | An explicit extension counted six invocations across six fresh processes. Three deliveries reopened the journal on the same peer before reading the response. Repeating submission after reopen never ran the command twice. |
| Missing credentials | Pi rejected three ordinary prompts. None produced a settlement. |
| Streaming and cancellation | A loopback server sent fixed responses. A normal prompt settled. A separate run acknowledged cancellation and reported an aborted settlement. |
| Compaction | After one warm-up turn, the server reported 19,008 tokens against a 20,000-token context. Pi emitted `compaction_start` after `agent_end`. The decoder at `506f67f` rejected this record. The corrected reader waited through `compaction_end` for settlement. |
| Summary retry | A simulated HTTP 503 on the first summary request triggered all three [retry events](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/json.md#L175-L177). Pi retried the summary. Kaji sent one prompt and recovered the settled receipt on reopen. |

The server simulated model output and usage. The ordinary offline suite
replays this event order with the [scripted peer](../../packages/kaji-runtime/tests/pi.rs).

### Pi with Fabric

Loading [pi-fabric 0.154.3](https://www.npmjs.com/package/pi-fabric/v/0.154.3)
through its extension bootstrap added `/fabric` and sent two `setStatus` clears
before the first reply. Kaji at `c2bfd3a` rejected the first clear. With the
[reader fix](../../packages/kaji-runtime/src/pi/wire.rs), the same nine command
and rejection cases passed with Fabric loaded. Streaming, cancellation,
compaction and summary retry also passed.

For a separate tool check, the host replaced `--no-tools` with
`--no-builtin-tools`. The loopback server saw no tools on plain Pi and only
`fabric_exec` with Fabric. It sent one fixed call per run, then a final reply.
The first program returned `42` from `return 6 * 7;`. The second threw a
runtime error. The server checked each result independently. Both runs
settled, and reopening each journal sent no second prompt. A verifier still
needs to check the work even when Pi reports settlement.

## Offline Codex pilot

On Linux, `codex-cli 0.172.0-alpha.2` generated the app-server schema.
The installed app server ran with a private home, no account credentials,
a read-only workspace policy and no external route. A loopback provider
sent fixed Responses events. The host initialized the connection and
started one explicit thread and turn. Kaji replayed the selected records.

| Exercise | Observation |
| --- | --- |
| Successful reply | The start reply preceded `turn/started`. The final status was `completed`. |
| HTTP 400 | A non-retrying `error` preceded `turn/completed` with status `failed`. |
| Interrupt | In one run `turn/started` preceded the start reply. The host interrupted the acknowledged turn. Its final status was `interrupted`. |
| Restart | Three separate persistent threads repeated those outcomes. For each, a second process resumed the saved thread and read its turns. The [observer](../../packages/kaji-runtime/src/codex.rs) matched both replies to the saved turn. Each pair of processes made one provider request in total. |
| Denied command | The test host declined an exact command approval request. The provider saw the rejection, then ended the turn normally. Kaji rejected the approval request when fed to the observer. A completed turn alone cannot prove that a command ran. |

The [redacted tests](../../packages/kaji-runtime/tests/codex.rs) keep both
start orders and all three terminal outcomes. The packaged runtime only
observes records. The temporary host sent the requests and made the denial.

## Qualification order

1. **Pi first.** The [scripted RPC peer](../../packages/kaji-runtime/tests/pi.rs) checks handled prompts, intermediate `agent_end`, late retries, abort, and exit before settlement. It reads through EOF to detect any duplicate send on reconnect. [Interruption tests](../../packages/kaji-runtime/src/pi/tests.rs) check the journal before and after each prompt and cancellation commit. The installed pilots cover local RPC with and without Fabric. Permission mediation, live models and independent result verification remain open for both profiles.
2. **Codex and Claude Code.** The [Codex pilot](#offline-codex-pilot) covers local protocol replay and completed-turn recovery. Qualify active-turn recovery, permission mediation and verified work before enabling managed execution. Capture a bounded Claude stream with a reviewed configuration. Require a denial, success, cancellation and explicit resume.
3. **OpenCode.** Validate server version, event ordering, same-ID retry and permission isolation across two sessions. A queued message without a completed reply must leave the task open.
4. **Core and phone.** Run one harmless interactive program and one managed bridge under Core. Detach during a turn, reconnect from the phone, rotate control and simulate program replacement. Require no stale keystrokes or task duplication.
5. **Mixed team.** Execute the four-agent scenario on a synthetic repository with approved accounts and budgets. Change P1 during review and lose a worker after delivery. Compare verified outcomes, cost coverage and recovery against a single-agent baseline using the [eval plan](evals.md). Publish an explicit capability matrix per tested build.
