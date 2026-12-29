# Persistent terminals and remote attachment with Herdr Core

[Planning index](README.md) · [Daemon](daemon.md) · [TUI](tui.md) · [Mobile Hub](hub.md) · [Worktrees](workspaces.md#where-herdr-fits) · [Rust exercise](examples/herdr/src/main.rs) · [External agent teams](external-agents.md)

**Use Herdr Core as an optional process and terminal owner on a trusted worker.** Kaji should be able to start an interactive agent on a VPS, close the laptop, inspect the live screen from a phone and take over from another terminal. Keep the Kaji session, workspace lease, decisions and verified outcomes in the project supervisor.

The Linux runtime supports [read-only status and previews](../releases/herdr.md) on [Herdr Core v0.1.23](https://github.com/herdrdev/herdr-core/tree/d21484342a1431b018f41e753b328ad049983649), protocol generation 1. The rest of the proposal uses a [later development snapshot](https://github.com/herdrdev/herdr-core/tree/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600). Git worktrees have a separate [reuse decision](workspaces.md#where-herdr-fits).

## Read-only release pilot

The [Rust adapter](../../packages/kaji-runtime/src/herdr.rs) uses plain JSON-RPC on a private socket supplied by the host.
Its only methods are `hello`, `server.status`, `terminal.get`, and `terminal.read`.
The [socket tests](../../packages/kaji-runtime/tests/herdr.rs) check the requests, changed bindings, deadline, and invalid replies.

The Linux x86-64 pilot checked the [release manifest](https://releases.herdr.dev/core/0.1.23/manifest.json).
The archive SHA-256 was `c2779a183d8dae5183e08a3492b7fcb24e95d5da26386428365a884a9c02066d`.
The parsed output of `hc schema` matched the [tagged OpenRPC document](https://github.com/herdrdev/herdr-core/blob/d21484342a1431b018f41e753b328ad049983649/schema/hc.openrpc.json).

A test host used a private filesystem and isolated network and process namespaces.
It ran `printf` directly and through Core with the same fixed marker.
The host saved the Core ID, address, creation time, and launch label.
After the program exited, the Rust query rejected a stale label.
With the original binding, its screen text matched the direct marker and the exit code was zero.
The pilot covered one finished program. Kaji distributes no Core binary.

## Local reconnect pilot

On Linux x86-64 a disposable host ran six isolated trials against the same
release binary. It launched one program with `keep` and `rm` disabled.
The program recorded its PID and a fresh marker once, printed the marker
in two stages and exited with code zero. Two readers used fresh connections
before and after the interruption and after exit.

| Action between stages | Result with the launch reply received or deliberately dropped |
| --- | --- |
| Reconnect to the running Core | Both readers saw the updated screen and the exit code |
| Run `hc server restart` | Core changed PID. The same holder and program survived. Both previews updated |
| Kill only the Core server and start it again | The holder survived. Core returned `complete: false` even after program exit. Both readers rejected the screen. Status reported live and then exited |

The host checked the socket peer, Core ID, holder instance and PID,
terminal address, creation time, command and launch label. With a lost
reply it checked the one matching record and the program's independent
launch log before continuing. Each trial ended with one launch. Both
queries rejected a stale label. No test sent terminal input.

These were local snapshot reads. The test host owned launch and recovery.
Kaji still needs durable launch reconciliation, kept-shell and cleanup
tests, and measurements with simultaneous attached viewers.

## What should stay alive?

| Object | Owner | What reconnect means |
|---|---|---|
| Kaji actor and conversation | Project supervisor | Load the current branch, inbox, pending decisions and turn state |
| External interactive coding agent | Program inside a worker PTY | Rejoin the same process if present. After exit use its documented resume mechanism only with a verified session reference |
| PTY and program | Core holder on the execution machine | A viewer can leave and the process can continue. A Core restart can reconnect to a surviving holder |
| Terminal record | Core session | A kept record may point at a fresh shell after program loss. Its previous screen can remain visible |
| Viewer | TUI or browser | Obtain a new authorized view and a fresh paint. Input rights expire separately |
| Source changes and evidence | Workspace and Kaji artifact store | Recover only verified bytes. An old screen displaying a successful test cannot satisfy a workflow check |

Three practical defaults follow.

- **Native Kaji agent.** Run the model loop through the existing driver. Open a Herdr terminal only for a long-lived interactive tool, debugger or development server. Steering goes to the actor inbox.
- **External coding agent.** A runner can start a reviewed CLI in a PTY. Map it to a Kaji task, expose its reported status and allow intentional human interaction. Use a structured integration for tool authorization and session export when available. A PTY-only agent cannot guarantee per-tool Kaji approval.
- **Batch verification.** Keep the ordinary supervised runner for reproducible noninteractive commands, structured exit status and artifact capture. Select one process owner per job. Avoid nesting Herdr inside another PTY manager.

## Walk through a takeover

Builder is running an external coding agent in worktree W12 on `vps-2`. Its Core address is `t7`. The user wants to leave the laptop, inspect a blocked command from a phone and return to the TUI later.

1. In the TUI select Builder → Terminals → Watch. Display `vps-2 · W12 · t7 · observing · input held by automation`. The viewer opens at the terminal's current size. Merely focusing this pane cannot change the remote grid.
2. Close the laptop. An always-on Hub and independently supervised VPS keep the route available. If the laptop hosted the only gateway, the phone cannot reach the terminal until that gateway returns. A surviving process alone does not provide connectivity.
3. The phone opens a generic notification, authenticates and fetches the latest task and terminal state. Show the last observation time, machine, workspace revision and a bounded screen preview. Inspect the actual Kaji approval inbox separately.
4. Choose **Take control**. Show the account, program, machine, input owner and possible effects. Pause automated input, settle any pending send, fence the previous writer at the worker and grant an expiring phone lease. If an old send is unresolved, stay in watch mode.
5. The phone can now send a reviewed line or use the interactive keyboard. Keep Enter separate from text entry. Offer Esc, Tab, arrows and Ctrl explicitly. A terminal prompt is program output. Only a decision in trusted Kaji UI grants an actual Kaji permission.
6. On lock, backgrounding or loss of connectivity, stop accepting input. On return show a new read-only view. The TUI can request a new lease. Resuming automation requires a fresh check of program identity, workspace changes and any human input since the pause.

The important distinction is whether the user wants to **watch**, **type**, **steer an actor** or **stop a job**. Give these actions separate routes and receipts. A detach control only closes the viewer. An interrupt affects the foreground program. A durable stop request asks the supervisor to settle the attempt.

## Connection placement

```mermaid
flowchart LR
  T[TUI] -->|local IPC or HTTPS| S[Project supervisor]
  M[Phone] -->|HTTPS and SSE| H[Hub]
  H --> S
  S -->|commands and grants| W[Trusted worker adapter]
  T <-->|authorized view| V[Terminal gateway]
  M <-->|authorized view| V
  V <-->|bounded stream| W
  W <-->|private IPC or hc connect| C[Herdr Core]
  C --> P[Holder and PTY]
  P --> A[Agent or interactive tool]
```

Run the adapter next to Core on the enrolled worker. For a local project, the same adapter can live beside the local supervisor. For a trusted SSH-only experiment, connect with `ssh <approved-host> hc connect` using an already verified endpoint and installed binary. When Core already manages a remote machine, treat `box/t7` as an address relative to that routing Core. Avoid a second discovery system in the first release. Prefer the [enrolled worker](environments.md) as the single authority for placement, heartbeat, permissions and cleanup.

Use normal Kaji IPC or HTTPS for listing, claiming, releasing and stopping. Use SSE for replaceable status and change notifications. Add a dedicated, authenticated WebSocket over TLS for live terminal views when needed. On the worker side use an outbound authenticated stream tied to the existing enrollment. Keep stdin, screen bytes and large frames out of the project journal and ordinary command queue.

The gateway terminates both protocols. It maps one authorized viewer to one binding, limits message types and sizes, checks browser origin and authenticated session, and expires idle grants. Issue a short-lived one-use attachment ticket over the authenticated command channel. Redeem it on the stream without putting credentials in URLs. Reject arbitrary Core method names, machine addresses and raw channel identifiers from clients.

## Worker adapter and durable bindings

Use a compiled Rust `TerminalBackend` behind the [component host](components.md). Split the interface into a registry for launch and reconciliation, a watch stream and an input controller. Bind the underlying connection to one approved OS account and Core session. Keep the out-of-process binary independently replaceable.

| Record | Fields and invariants |
|---|---|
| Terminal binding | Project, actor, attempt, workspace generation, worker enrollment and instance, Core endpoint/session, stable address, creation evidence, launch operation ID and Kaji program generation |
| Program observation | Core state, reported status, observation time, optional external session reference, last exit reason, exit code and evidence links |
| View | Device and principal, authorized binding, mode, view generation, active stream, last applied geometry and bounded queue. Ephemeral |
| Input grant | Binding, program generation, device, principal, control epoch, deadline, sequence watermark and current policy revision. At most one writer, including automation |
| Activity record | Launch intent, confirmed identity, takeovers, interruptions, disconnects, observed exits, unresolved sends and cleanup receipts. Exclude raw keys and screen bytes by default |

Use the Core address scoped to its owning instance and session. A name, title, PID or current directory can change or be reused. The upstream `Terminal.identity` field describes the emulated terminal program and version. It is unsuitable as a process identity. Treat `cwd` hints and program labels as untrusted display data. Reconcile the original launch evidence against the worker's own records. If identity is uncertain, revoke input and require inspection.

### Launch and recover

1. Check worker identity, worktree lease, permissions and account isolation. Inspect the installed protocol generation and negotiated methods. Avoid a dependency on Core for ordinary Kaji startup.
2. Persist a Kaji launch key and frozen command specification. Use `terminal.run` with an approved explicit executable and argument vector, fixed `cwd`, controlled environment and opaque correlation labels. Account for Core template expansion. Avoid implicit shell strings and accidental parent lifetimes. Set `keep: false` and `rm: false` initially so job loss is visible and results can be inspected.
3. Persist the returned address and creation details before exposing controls. A lost reply leaves an unresolved launch. Search the correct Core session for matching observations and verify them against local launch records. Labels aid lookup only. Multiple matches, unknown ownership or `spawn_pending` require reconciliation. Do not launch a duplicate on timeout.
4. Subscribe with `events.subscribe`. Apply its initial snapshot, then events by sequence. On `missed` replace the affected projection from the supplied snapshot and discard obsolete updates. Recheck addresses on remote reconnect. Keep this cursor distinct from Kaji's durable journal cursor.
5. Inspect `terminal.get` and `terminal.wait` as needed. A wait timeout leaves the program running. OSC 7501 status and the upstream turn counter are useful UI hints. A program that never reports status remains unknown. Never infer task completion from screen regexes, a quiet period or a status of `done`.
6. Capture permitted results and verify artifacts before removing a terminal record. Coordinate with [worktree cleanup](workspaces.md#review-and-cleanup). Losing the observer does not establish process exit.

### Failure matrix

| Event | Required response |
|---|---|
| TUI closes or mobile stream drops | Revoke that view's control, discard pending client input and keep the job supervised |
| Core restarts with holder intact | Reconnect, negotiate again, fetch current records, confirm continuity and attach read-only with a new channel |
| Program lost with `keep` enabled | Close the old generation. A `restarted` event identifies a replacement shell. Never send old agent prompts or queued keys into it |
| Linux logout protection false or unknown | Show the risk and require verified independent service lifetime before promising unattended execution. `keeps_running_after_logout` says nothing about reboot |
| VPS reboots or disposable VM expires | Reconcile original effects and checkpoint availability. Restore authorized files and resume through an explicit agent adapter or start a new attempt |
| Agent moves to a different VPS | Keep the original terminal remote if still reachable or close it deliberately. Restore the Kaji session and workspace separately. Do not claim live process migration |
| Terminal still active at cleanup | Stop new claims, obtain confirmed shutdown or retain the workspace. A hard provider expiry records any unresolved effects and missing exports |

Core's `--keep` is appropriate for a persistent human shell only after an explicit choice. Its optional saved screen can include output from a lost program. Label historical content and never treat a fresh shell as the prior agent.

## Implement the attachment protocol

The [upstream wire documentation](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/schema/README.md) and [generated OpenRPC schema](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/schema/hc.openrpc.json) complement each other. OpenRPC describes calls. The frame layout, ordering and flow control need separate tests.

Start with newline-delimited JSON-RPC 2.0 on a private socket, named pipe or `hc connect`. Request generation 1 with framing. Switch decoders only after the successful hello reply, preserving bytes already buffered beyond its newline. Plain `events.subscribe` turns that connection into a notification stream. Use a separate connection or a negotiated framed channel.

```json
{"jsonrpc":"2.0","id":1,"method":"hello","params":{"generation":1,"framed":true}}
```

In framed mode the following request goes inside channel 0 DATA. A successful response supplies a separate attach channel.

```json
{"jsonrpc":"2.0","id":2,"method":"terminal.attach","params":{"terminal":"t7","cols":100,"rows":32,"observe":true,"history":0,"resize_notifications":true}}
```

- Decode a nine-byte header containing little-endian `u32` channel, `u8` kind and little-endian `u32` payload length. Reject lengths above 16 MiB before allocation. Enforce narrower limits per frame kind and a total memory budget. Do not share Pi's big-endian codec with Core.
- Channel 0 carries RPC. Route other channels independently. Handle short reads, adjacent frames and stream closure mid-frame. Treat the first paint as the current display followed by live bytes. Terminal sequences and Unicode can span arbitrary DATA boundaries.
- Each stream starts with 256 KiB credit. Return CREDIT for consumed DATA bytes only after bounded downstream processing. A viewer over 4 MiB behind can receive a repaint instead of the backlog. Keep per-view buffers isolated so a slow phone cannot stall the TUI or RPC. Do not treat paints as an append-only log.
- Use `observe: true` for spectators. Request `resize_notifications` when supported and confirm it in the attach reply. Apply RESIZE before the next paint. Without support, track authoritative size through events or offer bounded text snapshots. A narrow phone can pan or fit the remote grid without resizing the program.
- For active input, require a fresh authorized attachment. Negotiate `size_control` through hello and attach. Apply SIZE_CONTROL in wire order before subsequent DATA. Core's grid leader controls geometry. Kaji's input lease controls who may type. A display leader flag alone cannot authorize input.
- Distinguish human DATA from terminal-generated replies at the renderer. Use AUTOMATIC_INPUT only when both hello and attach confirm support. If a required feature disappears after reconnect, close the interactive view and renegotiate or fall back to watch mode.
- On user detach send CLOSE for the view, consume the acknowledgment and free buffers. A CLOSE carrying an exit reason is a different observation. Confirm the terminal record before settling a job.

### Keyboard control and agent messages

The supervisor grants input through a revision-checked command. The worker owns the final check immediately before writing to Core. Serialize all Kaji input sources through one worker queue, including automated sends, pastes and human key events. Bind each input to the current viewer, stream generation, program generation, grant epoch, expiry and increasing sequence. Reject duplicate, missing or stale input. A gap pauses the stream until resynchronization. Never replay keystrokes after reconnect.

For a handoff, freeze the old queue, discard unsent keys, settle or mark uncertain anything already delivered, and wait for the worker to confirm the fence before issuing the next lease. Browser background events are best-effort. Enforce expiry locally at the worker even during a network partition. A stale controller cannot renew by sending keys. On supervisor restart invalidate outstanding grants until the worker and current operator reconcile.

Keep `terminal.send` separate from raw input. It pastes a message and submits it, can wait for a draft or human quiet period and can check a reported status. Do not force a blocked program by default. An outstanding send may still submit later. Do not permit takeover to race that send. For native Kaji agents use durable steer and follow-up commands instead. For an external agent, distinguish accepted delivery, agent acknowledgment and verified task result.

## Safe terminal rendering

Core gives a client account-level powers. Per the [upstream trust contract](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/docs/security.md), anyone with API access can run commands, change files and control terminals. Kaji can enforce exclusive control only among inputs it mediates. A second direct Core client or same-account program can bypass the Kaji lease. Require an isolated deployment where untrusted workloads cannot access the Core endpoint. If this cannot be demonstrated, restrict the adapter to explicitly trusted operator workloads. Do not present a Core session name as an isolation boundary.

- Use a dedicated, minimally privileged account with a reviewed login environment. Core can inherit login exports and remote connection variables. An empty `terminal.run` environment override does not prove the process has no inherited secrets. Test the actual process environment before deployment.
- Start with bounded `terminal.read` previews for authorized users. Screen access can reveal sensitive content even when typing is disabled. Keep previews out of push notifications, ordinary traces, automatic model context, browser storage and service-worker caches.
- For rich views parse terminal output into an isolated emulator. Render allowed cells and styles in the TUI or phone. Never pipe untrusted bytes directly into the controlling terminal or insert them as HTML. Disable clipboard writes, device queries, file transfers and automatic URL opening by default. Generate protocol replies in one trusted component.
- Keep takeover controls outside the emulated grid. Reserve a host-level escape action, expose viewer versus controller status in text and offer a read-only fallback for unsupported keyboard modes. Test resize, wide characters, bracketed paste, composition input and mobile rotation.
- Log principal, binding, action type, lease change and outcome. Keep recording opt-in with explicit scope, retention and access checks. A terminal screen cannot reliably be redacted after arbitrary control sequences, so default to no recording.

## Run the adapter exercise

```sh
dir=docs/planning/examples/herdr
forge run --no-llvm-fallback --locked --manifest-path "$dir/Cargo.toml" --target-dir target/herdr
forge test --no-llvm-fallback --locked --manifest-path "$dir/Cargo.toml" --target-dir target/herdr
```

The [Rust fixture](examples/herdr/src/main.rs) accepts two schema checks after `--`.

| Arguments | Scope | Tested snapshots |
| --- | --- | --- |
| `--read-only PATH` | Checks the four pilot methods, required inputs, and selected result fields against an OpenRPC file. Exits before the simulated handoff. | Both the tag and development snapshot passed. |
| `PATH` | Checks selected fields for the proposed attachment protocol before the simulation. | Only the development snapshot passed. The tag lacks `terminal.attach.size_control`. |

Both schemas report 0.1.23. The [development snapshot](https://github.com/herdrdev/herdr-core/compare/d21484342a1431b018f41e753b328ad049983649...d8bfa75a6a2544c1f15f5fa3525c69c117a8f600) is 48 commits after the tag. Version strings alone cannot qualify attachment.

The fixture tests cover schema drift, split frames, malformed lengths, competing viewers, expiry, sequence checks, and a replacement shell. The simulated broker uses a trusted continuity flag, a synthetic clock, and in-memory grants. It does not open Core, run a program, authenticate users, implement a VT emulator, or provide a production input fence.

## Adoption gates

1. **Schema and read-only pilot.** The [local pilot](#read-only-release-pilot) checked the published release against direct execution. Preserve Apache-2.0 notices and review bundled dependencies before any redistribution.
2. **Lifetime.** Detach and reconnect two viewers, restart Core with a live holder and simulate an ambiguous launch. Port scenarios from [reconnect tests](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/crates/herdr-core/tests/reconnect.rs) and [kept terminal tests](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/crates/herdr-core/tests/keep.rs). Confirm one launch, no input to a replacement shell and no cleanup while a holder is live.
3. **Live observation.** Test slow phone versus fast TUI, relay downgrade, lost geometry, reconnection paints and bounded memory. Reuse the upstream [resize compatibility scenarios](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/crates/herdr-core/tests/resize_compat.rs). Measure first paint, reconnect delay, worker memory and output throughput.
4. **Interactive takeover.** Exercise concurrent requests, a suspended browser, lost release acknowledgment, worker partition, queued automation and revocation while typing. Require no stale or duplicated input at the actual PTY. Validate isolation and independently verify the device's current grant.
5. **Remote qualification.** Run the [machine lifetime checks](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/docs/machines.md) on an approved VPS. Distinguish logout, service restart, machine reboot and disposable expiry. Preserve Kaji's normal headless path if any required guarantee is absent.
