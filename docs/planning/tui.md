# Working with Kaji in the terminal

[Planning index](README.md) · [Orchestration](orchestration.md) · [Hub](hub.md) · [Rust preview](examples/tui/src/main.rs) · [Run inspection and replay](observability.md) · [Herdr terminals](herdr.md) · [Agent loop](agent-loop.md)

Start with a conversation. Bring up the team when work splits, inspect the workflow when progress stalls and return to the same unfinished sentence. **Looking at another actor must never redirect the next message.** This is a proposed interaction contract. The preview exercises a small part of it.

## Compose a question

The Linux [single-line editor](../releases/inspect.md#edit-a-question-in-the-terminal)
starts one ordinary ask. Its [draft](../../apps/cli/src/inspect/terminal/compose.rs)
edits graphemes, clips by terminal cells and never writes unsent text to
the session. The [terminal test](../../apps/cli/tests/inspect/compose.py)
compares a submitted answer with an ordinary scripted ask in both modes.
It checks resize, paste, undo, discard, external interruption, terminal
restoration and one accepted command. Live providers, IME composition and
retaining multiple drafts across focus changes still need qualification.

The [foreground guide](../releases/inspect.md#steer-a-question-in-the-terminal)
binds Enter to the active turn and displayed revision. Ctrl-U withdraws
the newest pending steer at that revision. [Terminal tests](../../apps/cli/tests/inspect/guide.py)
cover interruption, withdrawal, an unsent draft, a stalled display and
terminal restoration. The [resume check](../../apps/cli/tests/inspect/terminal.rs)
compares the original command ID with the single applied instruction in
direct and guest sessions.

Use [Alt-Enter](../releases/inspect.md#queue-another-question-in-the-guide)
to queue a follow-up in the same session. The guide clears the input
when the next question starts. Ctrl-Z can restore one unsent draft.
The terminal tests withdraw one entry from each queue, interrupt the
first turn, reopen it and verify both answers.

## Inspect a saved delivery list

The Linux [Inspector panel](../releases/inspect.md#inspect-repeated-events-in-the-terminal)
uses one verified report. The [host](../../apps/cli/src/inspect/terminal.rs) owns
input, restores the terminal, and checks the grant on expansion. The
[panel](../../apps/cli/src/inspect/terminal/panel.rs) formats only the selected
report or event. The [pseudo-terminal test](../../apps/cli/tests/inspect/terminal.py)
covers keyboard navigation, resize, paste and exit.

## Browse a local team

The [operator view](../releases/team.md#browse-the-board-in-a-terminal)
reads a real team journal. The [panel](../../apps/cli/src/team/view.rs)
shows task and roster snapshots. Refresh checks the board ID and revision.
The [keyboard test](../../apps/cli/tests/fix/team_terminal.py) uses
48, 80 and 140 columns and follows a selected task while another process
offers it to a peer. The [journal comparison](../../apps/cli/tests/fix/team.rs)
checks that the only change was the external offer.

Editing an already queued follow-up, switching between streaming
threads, reassigning work during a conversation, unread counts and
remote decisions remain open. The preview
below simulates those interactions independently of the operator view.

## Try the terminal preview

Use the repository’s [Forge toolchain](../../README.md#run-locally).
The first build needs the locked dependencies. The exercise then runs
offline in memory. Use a terminal at least 48 columns by 14 rows with
function keys enabled.

```sh
export FORGE_NO_LLVM_FALLBACK=1
forge doctor
forge run --no-llvm-fallback --locked --manifest-path docs/planning/examples/tui/Cargo.toml --target-dir target/tui
```

1. Type `Keep the failing test` without sending. Press F2 and Down to preview Builder. Verify the recipient still says Lead. Enter switches to Builder. Type another draft. F2, Up, Enter restores the Lead draft.
2. Toggle the simulated connection with F6. Try Enter while disconnected, then reconnect. The draft stays unsent. Enter delivers it to the mock inbox.
3. F4 shows the blocked join. F3 opens the board. Enter assigns the review, then Enter simulates a passing result. F4 returns to the run.
4. Enter inspects P1. Enter opens a one-time confirmation. Press F5 to simulate an approval from the phone, then Enter again. The stale action is refused. Restart and omit F5 to see the terminal win.
5. Esc backs out. Ctrl-C exits this preview. Run `forge test --no-llvm-fallback --locked --manifest-path docs/planning/examples/tui/Cargo.toml --target-dir target/tui` to exercise the reducer.

The demo has a single fixture, a 42-cell single-line editor and a simulated change summary. It stores only the last sent message per actor. It has no real workers, permissions, network, patch application or persistence. F5 and F6 inject test events. Production bindings and screens below are proposals.

## Walk through a real task

Take the [duplicate completion scenario](orchestration.md). Lead is tracing a reconnect bug locally. Builder has produced P1 on a VPS. Tests already passed on a disposable machine, but the reviewer hasn't started. The operator is halfway through asking Lead a question.

```text
kaji / reconnect  #17    laptop · synced 184    1 blocker     2 unread
────────────────────────────────────────────────────────────────────────
Lead  ·  running                       │ Fix reconnect    board r8
  Found two deliveries of event 42.    │ ✓ Scout       traced  #9
  [read events.rs:81] [trace #9]       │ ✓ Reproducer  failed as expected
                                       │ ✓ Builder     P1 on vps-2
  Build P1   ┬─ tests   passed         │ ✓ tests       box-7
             └─ review  unassigned     │ ! review      choose owner
                                       │ · apply       waits for approval
────────────────────────────────────────────────────────────────────────
To Lead / laptop   ·   steer after batch   ·   18k / 96k   ·   online
> What happens if the cursor_
F2 actors   F3 team   F4 workflow   Ctrl-P actions   PgUp history
```

The right column appears on demand at wide widths. The transcript shows links to milestones. Streaming output from other actors stays in their own threads. At 80 columns, replace the transcript temporarily with a single detail page. Keep the return path and the intended recipient visible.

```text
#17 / workflow / review                  synced 184
Blocked   No independent reviewer assigned
Input     P1 on B    tests passed on box-7
Owner     unassigned
Next      choose eligible reviewer
Return    Lead · draft saved in this client
```

1. **Find the blocker.** F4 selects the earliest unmet prerequisite of the selected outcome. For a join, list every required result with its patch and attempt. Follow `review → task → eligible owners`. Explain disabled choices such as “Builder authored P1” and “box-7 cannot read this repository”.
2. **Assign work.** Choose Reviewer. Show its role, workspace, approved extract, read grants, budget and expiry. Confirm the task revision. The board now says assigned. Show running only after a worker claims the attempt. An idle actor may require an explicit wake.
3. **Ask privately.** F2 previews Reviewer’s accessible activity. Choose “Message once” to send a scoped question with the trace handle. This uses a separate compose buffer and returns to Lead. “Open thread” explicitly changes the persistent recipient. If the actor is private, offer the shared result and permitted inbox operations only.
4. **Inspect evidence.** Follow the test job to its exact input, command, exit status and bounded log. Open the reviewer finding beside the diff. If Builder publishes P2, label P1 evidence historical, show which checks must rerun and invalidate any P1 confirmation for the current outcome.
5. **Decide.** The inbox groups the ready approval under #17. Inspect the base, patch digest, destination, affected paths, requested operation and expiry. Default focus is Back. Select Approve once or Reject with reason. Show the accepted decision separately from the later apply job. If the phone already decided, show who decided and refresh the run.
6. **Return.** Back restores Lead’s cursor, selected evidence and scroll anchor. A badge offers the latest events. The next Enter uses the visible send mode.

## A keyboard contract

| Action | Proposed behavior |
|---|---|
| Ctrl-P or `/` at the start of an empty editor | Search commands by name, alias and scope. Show the affected object, shortcut and reason if unavailable. Ctrl-P works with an existing draft |
| F2 / `/actors`, F3 / `/team`, F4 / `/run` | Open the roster, board or workflow for this session. Arrow keys move selection. Enter follows the labeled action. Esc pops one view |
| `/inbox`, `/context`, `/model` | Inspect decisions, projected context or routes for the selected actor. A switch shows the next eligible turn and any change of data destination |
| Enter in composer | Send when idle. Steer a busy actor at the next safe boundary. Show mode beside recipient. Reject a changed mode at submission and retain the draft |
| Alt-Enter or palette “Queue follow-up” | The local guide accepts Alt-Enter for a separate turn and Ctrl-X to withdraw the newest follow-up. Ctrl-U still applies to steering. The palette and multi-actor selector remain open |
| Ctrl-J where distinct, or palette “Insert newline” | Insert a line break. If the terminal aliases keys, use the palette. Treat bracketed paste as literal content, including slash commands |
| PgUp / End | Freeze at an event and offset / return to live tail. In a multiline editor End goes to line end, with “Follow latest” available in the palette |
| Esc / Ctrl-C / `/detach` | Close the current overlay / open scoped interrupt choices / leave the client. Explain which jobs require a resident supervisor before detaching |

Route keys through the top modal, focused widget and global bindings in that order. No bare letter shortcuts while editing. Preserve IME input, paste, undo, cursor and attachment references per project, session, actor and thread. Keep drafts in client memory by default. Show a warning before discarding unsent text. Never sync a private draft through the journal. A phone sees accepted messages and decisions.

## Manage the work from one place

| Surface | Operations | Guardrail |
|---|---|---|
| Roster | Create a session specialist or attach a durable actor. Choose role, model, placement, tools, wake policy and budget. Inspect mailbox, steer, stop a turn, drain or retire | Preview effective grants and cost before spawn. Drain stops new claims. Resolve outstanding leases and pending messages before retirement |
| Team | Create a team, invite an actor, change a role, remove a member. Filter board by blocked, owner or machine. Create, delegate, reassign and inspect tasks | Membership and assignment have separate revisions. Removal invalidates future access. Reconcile live attempts before reassignment |
| Mesh | Direct message, publish a scoped update, subscribe or mute, inspect delivery receipt | Show audience and exact shared extract. Delivery, read and completion have separate indicators. Muting leaves required decisions visible |
| Workflow | Save a draft from selected tasks. Add dependencies, parallel checks and an all-required join. Preview graph changes, eligible machines, estimated spend and input bindings before start | Reject cycles and missing inputs. Pin the running version. Editing creates a new revision with an explicit migration preview |
| Run | Pause admissions, resume, retry a failed step, cancel a branch or stop the run. Expand a process job without inventing a chat thread | Show affected descendants and externally visible effects. Pause lets active attempts finish. Retry creates a new attempt. Resolve unknown effects before retry |
| Environments | Inspect worker health, choose placement, attach, move or fork | Show unsaved work and active calls before [handoff](continuity.md). Attaching from another terminal leaves ownership intact |

When an actor stalls, show its last confirmed activity, pending approval, provider retry timer or lost heartbeat. Offer the corresponding action. A disconnected worker with an outstanding write stays uncertain. Waiting less time in the terminal cannot release its lease.

## Rust client design

See the [plugin panel contract](plugins.md#tui-and-hub-contract) for custom evidence views, command ownership and fallback behavior.

Use Crossterm for input and terminal lifecycle. Evaluate Ratatui for the production layout and cell diff against the small direct-render preview. Start with an alternate screen for interactive use. Keep redirected output and accessible line mode on the same read models. Preserve a useful command summary on exit with a resume identifier, excluding private content.

```text
key / paste / resize  ─┐
journal / snapshot    ─┼─> reduce(state, event) -> view + requested effects
stream / timer        ─┘          ^                         |
                                  └─ receipts / failures ───┘
```

Maintain three independent kinds of state.

- **Confirmed projection.** Authorized session entries, actor summaries, board records, graph version, decisions, attempts and replay cursor. Derive workflow status from task references. Discard duplicate events. On a cursor gap freeze mutations, fetch an authorized snapshot and replay newer events.
- **Client navigation.** Stack of routes, focused widget, explicit recipient, draft buffers, filters, unread markers and per-thread anchor. Use stable IDs for selection through sorting, resize and history paging. If access disappears, evict the inaccessible projection and disable sending until a new target is chosen.
- **Transient activity.** Partial text by attempt and part, pending command IDs, timers and notifications. Replace deltas with the committed message on completion. On fallback close the interrupted attempt visibly. Never concatenate generations or persist token deltas as new chat entries.

Implement the [component model](components.md) with compiled contributions for routes, commands and bounded detail widgets. A contribution declares its scope, required read model and activation predicate. For example the tool inspector requests a redacted call summary, then pages evidence on expansion. A widget emits a typed intent. Only the host owns terminal I/O and the authenticated command transport. Unmount cancels subscriptions and releases focus. Unloading a plugin leaves the underlying job running.

### From keystroke to receipt

Consider two clients seeing review task T at revision 8. The terminal asks to assign Reviewer while the phone chooses another actor.

```text
terminal  Assign(T, Reviewer, expected_task=8, membership=3, command=C1)
phone     Assign(T, Scout,    expected_task=8, membership=3, command=C2)
host      C2 accepted -> TaskAssigned(T, Scout, revision=9)
host      C1 conflict -> current revision=9
terminal  Keep selection on T. Show Scout and offer a fresh reassignment.
```

The host checks identity, policy and relevant versions atomically. Include graph version for graph edits, owner epoch for driver changes and attempt lease for job controls. Bind approval to the exact request, digest, scope and expiry. A reconnect queries outstanding command IDs before enabling another submission. Retry the same uncertain delivery only with the same ID and payload under the host's deduplication contract. Never auto-confirm a refreshed decision. See [Hub](hub.md) and [provider boundaries](providers.md).

### Stay responsive under load

- Drain input and critical receipts before repainting. Coalesce token updates at a proposed 30 frames per second. Bound subscriber queues. On overflow drop replaceable progress and recover durable records by cursor. Keep approvals in the inbox until resolved.
- Render visible rows with a small overscan and cache measured heights by width and content revision. Reflow around the saved event on resize. Preserve focus while new jobs sort ahead of the current selection. Use counts for background progress and a quiet badge for decisions. No automatic modal takeover.
- Treat model text, filenames, diffs and logs as untrusted. Escape control sequences, expose misleading direction controls, disable automatic clipboard writes and require explicit link opening. Render style from trusted spans. Copying evidence requires the same read grant as viewing it.
- Wrap at grapheme boundaries using display cells. Include text labels alongside colors. Support ASCII, no-color and linear output. Below the minimum safe size keep drafts, suspend action keys and offer resize or detach. Restore cursor, paste mode, alternate screen and raw mode on exit, error, panic unwind and supported suspend paths.

## Reuse from Pi and OpenCode

Both inspected roots carry MIT licenses. These are behavior references for a Rust implementation. The preview is original. Record provenance and preserve applicable notices before importing source or test fixtures under the [reuse plan](upstream.md).

| Pinned source | What to carry into Kaji | Test to port as a Rust scenario |
|---|---|---|
| Pi [interactive mode](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/modes/interactive/interactive-mode.ts) | Separate steering and follow-up queues, visible while streaming. Bind each to an actor | Queue both during a batch, switch actors, verify delivery order and destination |
| Pi [input buffering](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/tui/src/stdin-buffer.ts) and [terminal tests](https://github.com/earendil-works/pi/tree/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/tui/test) | Exercise split escape sequences, editor history and terminal restoration through the Rust backend | Split paste and arrow sequences across reads, resize with wide text, exit after an error |
| OpenCode [draft stash](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/tui/src/component/prompt/draft-stash.ts) and [tab model](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/tui/src/context/session-tabs-model.ts) | Restore a draft and cursor once per thread, retain unread activity through navigation | Remount a thread twice after editing. An older draft must never replace newer text |
| OpenCode [anchors](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/tui/src/routes/session/anchors.ts) | Use message and part identities for scroll restoration. Extend to attempts and evidence | Expand a tool above the viewport while a parallel test streams. Keep the selected line visible |
| OpenCode [permission view](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/tui/src/routes/session/permission.tsx) | Show allowed replies and capture rejection feedback. Start with one-time decisions and explicit rejection. Esc defers | Resolve from another client while the dialog is open. No stale action can grant access |

## Release evidence

1. **Conversation.** Replay a scripted session in a pseudo-terminal and through JSON. Compare accepted commands and final history. Test interrupted tool batches, queue withdrawal, Ctrl-C, paste and terminal restoration.
2. **Team.** Repeat the walkthrough at 48, 80 and 140 columns with keyboard only. Switch threads during streaming and while a task is reassigned. Assert recipient, cursor, evidence selection and unread counts after each transition.
3. **Remote workflow.** Disconnect after send but before receipt, approve on the phone, then reconnect to a new driver epoch. Verify one decision and one accepted effect, with no replayed keystrokes. Replace P1 with P2 during review and require fresh evidence.
4. **Scale.** Replay 100,000 transcript rows with 20 busy actors. Measure input-to-paint p95, retained memory, dropped progress and recovery time. Target under 50 ms local input-to-paint with zero lost durable events. Publish fixture size, hardware and results before choosing the renderer.
