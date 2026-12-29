# Install and try Kaji inspect

This opt-in candidate supports private scripted and operator-approved live trials.
Replay remains the default build pending operator review. See the
[qualification plan](../planning/qualification.md) for the outstanding checks.

To keep a scripted session running after the client exits, use the
[optional local daemon](daemon.md).

On Linux, a guest ask can also [disclose a reviewed catalog](import.md#use-a-saved-listing-with-the-cli)
to the model. The model can search the approved metadata. It has no
connection to the server.

## Install a private copy

Use Linux x86-64 with `openat2` support (Linux 5.6 or newer), accessible
`/proc/self/fd`, and a local filesystem with reliable locks and sync.
Use ext4, XFS, Btrfs, or overlayfs for state. Avoid network mounts and
tmpfs. Choose a private home directory outside the checkout.

Start with [Prism Forge and the pinned Rust toolchain](../../README.md#run-locally).
Use Bash, coreutils, a native C toolchain with glibc headers and binutils. Some targets need CMake
and Make for native dependencies. Start in the Kaji source root.
The locked fetch needs registry access unless the dependencies
are cached. Skip the fetch on a fully provisioned offline host.

```bash
host=x86_64-unknown-linux-gnu
forge fetch --target "$host" --locked
trial=$(mktemp -d "$HOME/kaji-trial.XXXXXXXX")
forge build --no-llvm-fallback --locked --offline --release -p kaji --features inspect \
  --target "$host" --target-dir "$trial/build"
bin="$trial/bin/kaji"
install -Dm755 "$trial/build/$host/release/kaji" "$bin"
cp -R tests/fixtures/inspect/repo "$trial/repo"
cd "$trial/repo"
"$bin" ask --help
```

The installed binary needs the host loader and compatible shared libraries.
It runs without Cargo or a background service. Keep this shell open for
the examples. Record the trial directory and session IDs for recovery.

## Check tool visibility before an ask

Run `doctor` from the repository you want to inspect. The default profile
is `scripted` and the default mode is `direct`.

```bash
"$bin" doctor --explain pi.grep
"$bin" doctor --explain grep --mode guest --file tests/cli.rs --json
"$bin" doctor --explain fabric_exec --mode direct
```

Use `find`, `grep`, `read` or `fabric_exec`. The first three names also
accept a `pi.` prefix. Check `exposure` and `model_tool` in JSON output.

| Exposure | How the model reaches the tool |
| --- | --- |
| `declared` | The first request includes the tool by name. |
| `guest` | A checked program calls the operation through `fabric_exec`. |
| `disabled` | Direct mode excludes `fabric_exec`. The model tool is null. |

The report names the profile source and counts exact file grants. Paths,
account names and file contents stay private. Repeat `--file` to replace
the default grants for `src/main.rs` and `tests/cli.rs`. A grant can name
a missing file. The report cannot guarantee a successful read.

For `--profile deepseek` or `--profile zro`, supply the approved profile
and its matching mode. Kaji checks the profile and repository binding
without reading an API key, sending a request or opening a journal.
The command accepts no state directory. A running session can lose access
to all tools when it reaches its investigation limit.

## Ask a recorded question

`scripted` uses fixed responses and real local reads. It requires no key
or model connection. Only use the copied fixture. Source excerpts must
match the recording. Each ask uses a fresh private state directory outside
the repository. Kaji creates the final directory with mode `0700`.

```bash
question='Where does this CLI reject extra arguments, and which test covers it?'
"$bin" ask --profile scripted --mode direct --state-dir "$trial/direct" "$question"
"$bin" ask --profile scripted --mode guest --state-dir "$trial/guest" --json "$question"
```

Both answers should cite `src/main.rs` lines 84 to 87 and `tests/cli.rs`
lines 28 to 30. Direct mode is the CLI fallback when you omit `--mode`.
It issues separate searches and reads. Guest mode runs a checked program
that can join two reads. Neither mode can edit files or run shell commands.

These are the other exact recordings.

- `Does rejects_extra_arguments check stderr or only the exit code?`
- `Which test checks invalid input?`
- `Simulate a lost response.` exercises uncertainty and should exit 3.

With `--json`, parse each stdout line as a version 1 JSON object. The
`opened` record gives the `session` string and `payload.command` before
submission. Keep both IDs if you might lose the reply. The terminal prints
them as `Session ID  Command ID`. Treat IDs as strings and
cursors as opaque. Match `payload.cites` on the `answer` record to
`payload.evidence` on each `source` record. Draft previews can disappear.
Committed events carry durable cursors. A status record includes the snapshot
cursor. The CLI flushes acceptance immediately and can write up to four
ready events together. Read complete lines and drain stdout promptly.
A blocked output write times out after 500 ms. Inspect the journal if
output ends early.

A `usage` record reports validated input and output token counts. A rejected
response can still incur charges. When the adapter reports counts with a
failure, the journal saves them in the same revision as the decision.
If you stop a turn or shut down the session during a DeepSeek stream,
Kaji saves any counts it has already validated, including reported zeros.
A process crash can still lose counts that have yet to reach the journal.
A missing record leaves usage unknown. If a stream ends before confirmation,
the session stays `uncertain` even when you see counts. Check the provider
before starting another paid request.

### Edit a question in the terminal

On Linux, use `--features terminal` in the [install command](#install-a-private-copy).
It includes inspect. In the fixture checkout, start an editor with a fresh
state directory and type or paste the recorded question above.

```bash
"$bin" ask --compose --profile scripted --mode guest --state-dir "$trial/draft"
```

Enter submits one ordinary ask. The editor accepts a single line of up to
2,048 UTF-8 bytes. The `|` marks the insertion point. Use Left, Right, Home,
End, Backspace or Delete to edit. Ctrl-Z undoes the last change. A bracketed
paste is one edit. Kaji rejects the whole paste if it contains a control
character, a bidirectional override or more bytes than fit. Only paste into
a terminal that supports bracketed paste. Otherwise Enter can submit text.

Esc or Ctrl-C cancels. With a draft, press either key again to confirm.
Resizing below 48 columns or 14 rows keeps the draft and suspends editing.
An external SIGINT exits with status 130. Cancellation leaves no session.
The draft stays in process memory until submission. Submitted text enters
the session history. Use an interactive terminal for input and output.
`--compose` replaces the question argument and cannot be combined with `--json`.

The scripted profile requires an exact recorded question. The `deepseek`
and `zro` profiles use the usual live configuration and can incur charges
after submission. Only the scripted path has been tested end to end here.

### Steer a question in the terminal

With the Linux `terminal` feature, add `--guide` to an ask. Try the
fixture in a new state directory. The pause keeps the editor open at the
first settled tool so you can try queuing and withdrawing instructions.

```bash
"$bin" ask --guide --profile scripted --mode guest --pause-after-tool \
  --state-dir "$trial/guide" "$question"
```

| Key | Effect |
| --- | --- |
| Enter | Queue the draft for this turn at the displayed revision |
| Ctrl-U | Withdraw the newest pending instruction shown on screen |
| Ctrl-Z | Undo the last edit |
| Esc | Clear the draft |
| Ctrl-C | Request a stop and leave undelivered instructions queued |

The editor shows the pending count and newest command ID. If the revision
changes before admission, review the refreshed queue before trying again.
Kaji keeps the draft on conflict. It discards unsent text when the screen
closes. [Inspect queued IDs](#inspect-and-withdraw-queued-input) before
[resuming](#stop-inspect-and-resume) a held turn.

Use `--compose --guide` to edit the initial question too. Both input and
output must be terminals. The guide accepts the same single-line edits
as the composer. At less than 56 columns or 12 rows, resize to keep
editing. During a turn, `Refreshing` means Kaji discarded an unsent
request after checking evidence. On exit the CLI prints committed events
without replaying previews.

Scripted sessions keep their recorded answer. Steering a live session can
lead to additional paid requests. The guide has been tested offline.

### Correct a rejected tool call

A confirmed, well-formed batch can fail before dispatch when a reference
was never issued or a guest program fails a compiler check. In this case
`batch_rejected` means no sibling ran. The model receives an error for
each tool call ID and can submit a fresh batch. Guest diagnostics include
a code and a zero-based UTF-8 byte range in the decoded source. The end
is exclusive. For example, an unfinished `let x =` in a bare program
reports `P001` at `7..7`, the end of the input. Both bytes of each CRLF
count toward offsets. Rejected source stays in private state.

A turn permits up to two such corrections within the existing attempt,
call, context and cost ceilings. The next request has a new reservation.
Recovery and folding cannot reset these counters. A malformed stream,
an uncertain send, recursion, a resource or verifier failure, or the
repeat limit still stops the turn. No previously rejected program is patched or executed by the
host. An unsupported answer after a rejection cannot complete the task.

The final request slot is for an answer. The same applies when a full
four-call batch would exceed the sixteen-call ceiling. The model still
sees the paired calls and results in context, with no new tools offered.
Keep the original binary for sessions using an older wire contract.

### When two reads finish out of order

In direct mode, Kaji can run two adjacent `read` calls from the same
model response together. Both must use handles the session already
issued. The owner needs two operation credits and at least 2 MiB of
remaining file I/O. With a smaller budget or while a one-shot tool
pause is armed, it runs one call at a time. Searches and Inspector
reports still run separately.

History records reads in completion order. Match each source and
citation by evidence ID. Recall starts at the latest receipt. The model
sees both results in the order it requested them, even when the second
read finished first. A partial batch cannot trigger another request.

If the session stops between receipts, resume retries only the missing
read. Kaji rechecks each file revision before using the evidence. Keep
a compatible reader before rolling back a session with `ReadSlot`
records. Older builds cannot replay those records.

## Stop, inspect, and resume

Run this example in a terminal. Wait for the first tool result, then
press Ctrl-C. Use `--pause-after-tool` on a new scripted or Zro ask to wait
after a committed tool result. Omit the flag on resume. Sending a stop
during a live request can instead leave its charge unresolved.

```bash
state="$trial/paused"
"$bin" ask --profile scripted --mode direct --pause-after-tool --state-dir "$state" "$question"
```

Ctrl-C requests a stop. A committed stop exits 130. An answer can win
the race. Treat SIGTERM and SIGKILL as abrupt exits.
In guest mode the interpreter checks for cancellation between groups of
up to 64 instructions, including when reconstructing a saved frame.
A stop can interrupt pure computation between two file operations.
During normal execution the guest gives up its blocking thread at each
such pause. The session checks for a queued stop before it schedules
the next group. Evidence checks already performed still cost bytes.
Resume may repeat that computation from the last saved frame. It
revalidates the recorded evidence before continuing. A scheduling
pause does not itself create a checkpoint or reset a tool budget.

If you stop a guest during a file operation, the owner saves completed
results and holds interrupted requests. After you resume, Kaji checks
the evidence and retries only the interrupted requests. A pair can have
one or two requests left. Each keeps its original call charge. Every
attempt and evidence check still spends the bytes it reads.

Direct and guest sessions share a limit of four active read pairs per
process. Additional pairs wait for capacity and can stop while waiting.
An unrelated session can still use the host's blocking pool for a single
read. Shutdown waits for started reads to finish before another owner can
open the journal. A slow filesystem can delay that handoff.

When a Rust host calls `Session::shutdown`, the owner waits for running
reads and saves their completed receipts before releasing the journal.
If a direct read stops without a result, its call and the bytes already
read still count. It adds no evidence or handles. Reopening a held turn
starts no work. On explicit resume, retrying the unfinished direct read
costs another operation. Guest retries keep their prepaid calls.

Before the next model request, both modes recheck source evidence.
If Stop or an orderly shutdown interrupts that preparation, the owner
keeps the bytes the worker reports for those checks. A denial before
any read adds no charge. A failure after reading can still cost bytes.
Rechecking uses no new tool call or model attempt. Resume charges
the next check separately.

A process killed before the commit can lose in-memory charges. Keep a
compatible reader available when rolling back. Older builds cannot
open journals containing a `HoldRead`, `HoldGuest` or `HoldCheck` record they do
not recognize.

Older builds could save `Cancelled` as a completed guest result.
This build preserves those results. Keep this reader available for
sessions stopped with prepaid requests before rolling back.

New guest invocations save [version 2 frames](../planning/guest-release-a.md#frame-compatibility)
that omit values the program can no longer read. This build also resumes
version 1 frames under their original rules. Keep a version 2 reader
available for suspended work before rolling back to an older binary.

A forced exit can leave a pending request. Enter the session
number printed after `Session` when prompted below.

```bash
read -r -p 'Session ID: ' id
"$bin" session show "$id" --state-dir "$state" --json
```

`session show` reads recent history and status without a model request.
If the status is `held`, resume from the original repository with the
same state directory, profile, and mode. For a different recording, set
`question` to its exact text before passing `--case`.

If the host cannot start the worker for a pair of reads, the turn is
held with `workspace_unavailable`. Neither read has started. Earlier
charges remain in the journal. Restore worker capacity before resuming.

```bash
"$bin" resume "$id" --state-dir "$state" --profile scripted --mode direct --case "$question" --json
```

- For `running`, check that the previous process exited before recovery.
  Resume recovers interrupted work or reports uncertainty.
- For `finished`, resume shows the stored outcome without another send.
  Check the history for an answer or failure.
- In guest mode, `guest_intent_mismatch` means the saved requests, VM
  charge count, or receipt marker disagree with the frame. A
  `guest_ledger_mismatch` means the dispatcher's remaining call budget
  or reserved read disagrees with the frame. Preserve the state
  directory and investigate the [local recovery checks](../planning/guest-migration.md#local-recovery-today)
  before starting new work.
- For `uncertain` or exit 3, preserve the journal. Check provider records
  before any new paid work. Plain `resume` leaves the request on hold.
  [Review the cost of a replacement](#review-a-replacement) before deciding.
- Exit 2 indicates usage errors. Exit 1 covers configuration, storage,
  output, and execution failures. Inspect existing state before retrying.

### Recover a lost command reply

If output stopped after `opened`, look up that exact session and command
before deciding whether to continue. This reads the private journal without
opening a workspace, loading credentials or sending a model request.

```bash
read -r -p 'Command ID: ' command
"$bin" session receipt "$id" --state-dir "$state" --command "$command" --json
```

The `receipt` record echoes the command ID. When `payload.admitted` is true,
the revision and cursor identify the original commit, even after later work.
A queued follow-up has a null turn at admission. The cursor covers the whole
commit and can be later than its `accepted` event. Keep using the last event
you actually processed to resume reading history.

For repeated lookups over a private pipe, use the
[session protocol](session-protocol.md). It can also verify the journal.

When `admitted` is false, the command was absent at the time of lookup.
Check again after a running writer exits. Never infer that a model request
failed from a lost reply. A fresh `ask` starts a separate session.

To continue only if the command still identifies the latest ask, branch,
promoted follow-up or resume, supply its ID as a guard.

```bash
"$bin" resume "$id" --command "$command" --state-dir "$state" --profile scripted --json
```

Keep the original profile, mode, file grants and recording as above. A stale
or unrelated command fails with exit 1. An empty session displays `idle`
and exits 3 without reconstructing the question. A held turn continues
under a new command ID. This command leaves completed and uncertain turns unchanged.

## Page through a session

`session show` includes the latest 32 events. Start at the beginning with
`session history` to recover older evidence. Both commands use the private
journal and session ID without activating a provider or reopening source files.

```bash
"$bin" session history "$id" --state-dir "$state" --compact --json
"$bin" session history "$id" --state-dir "$state" --json
```

Each page covers at most 32 committed events. The final `page` record has
`payload.next` and `payload.more`. For the next page repeat the command with
`--after CURSOR`, using the exact value of `payload.next`. Save the cursor only
after processing the entire page. A revision can span two pages. A cursor
from another session fails. In Rust use `Session::history(dir, id, after)`.

`--compact` folds adjacent progress events in the same turn. Each `fold`
identifies the first cursor in `payload.first` and the last in `cursor`.
Repeat the same page without `--compact` to expand all of its folds.
Source citations, user actions, answers, failures, charges and reported
token usage stay visible. The view never changes the journal or the
prompt sent to a model.

### Match a provider response to an attempt

Use this check when a provider record includes a response ID and you need
to identify the original request. Work in a private terminal. The digest
can link records across sessions.

```sh
"$bin" session history "$id" --state-dir "$state" --json --response-digests
```

1. Find the `response_bound` event for the turn and `payload.attempt`.
   Follow the [page cursor](#page-through-a-session) for longer sessions.
2. Compute BLAKE3 over the exact UTF-8 bytes of the decoded provider
   response ID. Preserve spaces and omit any extra newline.
3. Compare the 64 lowercase hexadecimal digits with `payload.response_digest`.
   A match identifies the ID the stream supplied. Check the account and
   provider records independently before [recording usage](#record-late-usage).

Ordinary output shows the attempt and omits the digest. Only JSON
history accepts `--response-digests`. In Rust, `Change::ResponseBound`
and `OutstandingAttempt::response_digest` carry the 32 digest bytes.

Zro requires an ID. Native DeepSeek can omit it. Once an ID appears,
each later frame with response data must carry the same ID. Kaji rejects
blank IDs, control characters and IDs over 512 bytes. Inspect commits the
digest before showing text from the first identified frame. A crash before
that commit can leave only the reservation. A missing digest cannot rule
out a send or a charge.

A bound response can still fail validation or lose its terminal marker.
The event leaves billing and retry decisions unchanged. Keep the current
reader for journals with this event.

## Verify a session journal

```sh
kaji session verify "$id" --state-dir "$state" --json
```

Use this local audit after copying a report, investigating an interruption
or testing a reader upgrade. It reads the original session directory at
one committed cursor. It needs no workspace, model credentials or writer.
In Rust use `Session::verify(state_dir, id).await`.

The reader decodes every retained mutation from the beginning, reproduces
its receipt and events, and checks each stored checkpoint. For histories
with checkpoints it also compares normal recovery against that replay.
A successful `verified` record gives the cursor, revision, command count,
event count and checkpoint count. Later commits require another check.
Full verification takes more work and memory than opening a recent view.

Each guest request has a number within its invocation. Verification checks
that the number on each receipt still belongs to a pending request. It
rejects a repeated number even if the stored event agrees with it. Either
read in a pair can finish first. Opening a session can skip history before
a checkpoint. Use `session verify` to check the entire sequence.

A failure yields no verified record. Preserve the journal and investigate
using a compatible reader. Verification checks internal consistency only.
It does not authenticate a backup, inspect current source files, resolve
an uncertain request or authorize a retry.

## Make a diagnostic backup

On Linux, choose a **new** directory under a trusted, private parent
outside the session and the checkout. Use operator-managed encrypted
storage. The copy contains private journal data, including prompts and
tool results. Kaji writes a plaintext SQLite file. It does not upload it
or manage encryption keys.

```sh
kaji session backup "$id" --state-dir "$state" --to "$copy" --json
kaji session verify-backup "$id" --state-dir "$copy" --json
```

The first command pins one read transaction, including committed writes
in the write-ahead log. The original writer can stay open. Kaji uses
SQLite's online backup API, replaces the copy's writer binding with a
diagnostic marker and checks the database, rows, full replay and checkpoint
recovery before publishing `diagnostic.sqlite3`. Allow room for the
database and temporary files. A long copy can delay log reclamation.

Both commands return a `backup` record. Keep a protected copy of the
original record separately. Compare its session, revision, cursor,
checkpoint and event counts and `payload.digest` (BLAKE3 of the entire
file) with the result after moving or restoring the backup. Use the start
time in `payload.started_unix_sec` and the last known live cursor to assess
the gap. Later commits and external effects may be missing. Verification
checks consistency. It cannot authenticate an unknown copy.

Each generation uses its own directory, mode 0700, and a single file,
mode 0600. Keep both private and unchanged while verifying. If the reply
is lost, use `verify-backup` on that directory. A pending file alone is
incomplete. Leave it isolated and choose a new destination for another
attempt. Reusing an existing directory fails without replacing any file.

Rust callers can use `Session::backup(state, id, copy).await` and
`Session::verify_backup(copy, id).await`. Neither needs the original
workspace or a model. Only the first needs the live journal.
The copy cannot start a writer, resume work, authorize an effect or
replace a project backup. It contains no separate workspace, external
artifacts or fencing authority. Preserve the original and reconcile
unconfirmed effects before any operational recovery.

### Compare a backup with live history

If the original journal is still available, check how far it has advanced.
Keep the backup private and unchanged during the comparison.

```sh
kaji session compare-backup "$id" --state-dir "$state" --backup "$copy" --json
```

Kaji verifies both histories and checks that every saved commit payload
matches the start of the live journal byte for byte. A different session,
a shorter or divergent live history, or a detected replacement of the
backup file fails the comparison. Allow memory for both journals.

The `backup_comparison` record gives the live revision and cursor. Its
payload includes the backup revision, cursor, digest and start time, plus
`later_revisions`, the number of commits after the backup. One commit
can contain several events. The live owner can advance immediately.

`backup_attempt` and `live_attempt` give the open model reservation number
at each position, or null. For example, a request open at the backup
cursor may have settled before the live read. Check the original history
and provider records before deciding what happened. Even zero later
commits cannot rule out a send or authorize a retry.

Rust callers can use `Session::compare_backup(copy, id, state).await`.
The report includes the saved `Backup`, its outstanding attempt and the
live `AttemptView`. Both positions are read-only.

### Read history from a backup

After checking the backup against its saved receipt, use the original
session ID and the directory containing `diagnostic.sqlite3`. The original
checkout and live journal can be offline.

```sh
kaji session backup-history "$id" --state-dir "$copy" --json
kaji session backup-history "$id" --state-dir "$copy" --after "$cursor" --compact --json
```

Follow the same [page cursors](#page-through-a-session) as in live history.
Keep using the same private, unchanged copy. Each page verifies the entire
backup, including records before the last checkpoint. A cursor beyond the
saved snapshot fails. Missing or corrupt backups produce no history.
The command never opens a live owner, resumes a turn or sends a request.
Output can include private source text. Keep it as private as the copy.

Rust callers can use `Session::backup_history(copy, id, after).await`. As in
normal history, pass `None` for the first page or `Some(page.next)` to
continue. Stop when `page.more` is false.

## Check repeated event deliveries

When a reader reconnects, it can receive events it already saw. Keep the
event cursors in arrival order, including repeats. Use one reader and one
session. A revision can cover several events, so compare cursors instead.
Run this check only with access to the whole session. All question branches
share one feed.

For example, suppose you saved two plain `session history --json` responses
as `page.jsonl` and `retry.jsonl`. Keep both files private. Use `jq` to
omit the page markers and pass a single JSON array of cursor strings.

```sh
jq -s '[.[] | select(.kind != "page") | .cursor]' page.jsonl retry.jsonl |
	"$bin" session deliveries "$id" --state-dir "$state" --json
```

Use the full event rows. A compact history can hide deliveries inside a
fold. The input limit is 256 cursors and 32 KiB, including whitespace.
The command [verifies the entire snapshot](#verify-a-session-journal).
An invalid cursor, a cursor from another session, or a position before
the first event rejects the entire list.

If the first page contains events A, B, and C and the retry supplies B
and C again, the result is equivalent to this object.

```json
{"v":1,"kind":"deliveries","deliveries":5,"distinct":3,"repeated":[2,3]}
```

`repeated` lists the first position of each repeated event in your input.
Positions start at one. Each event appears at most once, even after several
retries. The output omits identifiers and payloads. It still reveals
activity counts. The journal confirms that each event exists. It cannot
confirm what a reader received or how often it applied a change.

In Rust, collect `Committed::cursor` values from the feed. Pass them to
`Session::deliveries(state_dir, id, cursors).await`.

### Grant one report to a Rust session

Use the local Rust interface only when the model may see the repeated
positions and their count. Keep the source cursors private. The
[session tests](../../packages/kaji-runtime/tests/inspector.rs) show how
to run both modes with recorded replies.

1. Create an `InspectorPackage` with `Default::default()`.
2. Call `package.install(state_dir, id, cursors, review).await` with the
   source session and up to 256 observations. Inspect each
   `InspectorContribution` in the review function. Return `Err(Error::Denied)`
   to reject a contribution and keep the previous installation.
3. Call `package.grant()?` for the selected session. Keep a copy of the
   grant in the host. Each new grant has independent revocation.
4. Call `Session::open(options.with_inspector(&grant)).await`. Supply the
   same grant when you rebuild context or recover the session.

Direct mode offers `duplicates` with one required string field, `trace`.
Guest mode offers `kaji.duplicates("HANDLE").await?` through `fabric_exec`.
Use the literal handle from the tool description. A recording can get
it from `grant.trace()?`. File handles and session IDs cannot select a
trace. The [guest checker](../planning/guest-release-a.md#inspectorv1)
rejects a call in `join2`.

For the five observations above, the report contains the handle,
`"repeated":[2,3]`, `"total":2`, and `"truncated":false`. All 128 possible
repeats fit in one report. Guest programs can return the report inside
`Ok`. Each call consumes one of the 32 operations in the turn.
The report supplies no file citations. After a rejected call, the model
can answer from a report in its current request. A skipped call, a report
discarded by the guest, or a result folded out of context cannot support
that answer.

A successful replacement changes what new grants select. Existing
grants keep their snapshot. To restore one after a host restart, install
the same ordered observations from the same source under the same
contract and issue a new grant under current policy. The host must
retain the observations and enforce revocations across restarts.
Call `grant.revoke()` to stop further use of that grant and its clones.
Revocation cannot retract a result already sent to a provider.
The CLI never enables this tool.

### Expand a repeated event in a Rust host

Keep the grant in the host. Send a client only the fields it may see.
Call `grant.report()?` to read the captured `InspectorReport`. You can
serialize it as JSON. Its fields match the model's report.

When the reader opens a link, pass the displayed trace and first
observation number to `grant.expand(trace, first).await?`. Use the
trace from the link even if the host has since installed a replacement.
A link from another report fails.

In the five observations above, expanding position 2 returns event B's
kind and `"observations":[2,4]`. Position 4 cannot select the event.
The [host tests](../../packages/kaji-runtime/tests/inspector_view.rs)
show the full JSON for two events in a different order.

Each expansion verifies the source journal and checks the grant again
before returning. If the source is unavailable, the report remains
readable and expansion fails. On revocation, discard any displayed
details. The host cannot retract copies it already sent.

These reads submit no commands. To view a report in a browser, run the
[read-only Hub](hub.md) behind an authenticated HTTPS gateway.

### Inspect repeated events in the terminal

On Linux, use `--features terminal` in the [build step](#install-a-private-copy).
This includes `inspect`. Use the same private JSON array of cursors as
[the delivery check](#check-repeated-event-deliveries). Keep the list in
observation order. The limits are 256 cursors and 32 KiB.

```sh
"$bin" session inspector "$id" --state-dir "$state" < cursors.json
```

Kaji verifies the list against the source journal. It opens a local
report without starting a model or sending a command to the session.
Each number is the first position of a repeated event in your list.
If you see `2` and `3` in the example above, select `2` and press Enter.
Kaji verifies the journal again and shows the event kind, trace handle,
and positions `2, 4`. The handle identifies the report. Keep it private
because it can link separate views of the same observations.

- Use Up and Down to select an event or scroll its details.
- Press Esc to return to the selected row. Press Esc again to exit.
- Press F2 for plain text or Ctrl-C to leave the panel. Both restore
  the terminal and print the summary.

The panel reads keys from the controlling terminal. Below 48 columns
or 14 rows, resize or press Esc to exit. Redirect stdout or set
`TERM=dumb` for plain text. Add `--json` to skip the panel and read one
object with `v` set to `1`, `kind` set to `inspector`, and the full
[report](#grant-one-report-to-a-rust-session) in `report`. Reopen the
same session with the same list to compare the trace and positions.

## Export a structural trace

Use a trace to check which tool settlements an answer cited or whether a
queued command started a turn. Run this locally with access to the whole
private session. Get the cursors from [history](#page-through-a-session).

```sh
kaji session trace "$id" --state-dir "$state" --json
kaji session trace "$id" --state-dir "$state" --after "$start" --through "$end" --json
```

The command [verifies the entire snapshot](#verify-a-session-journal)
before exporting events after the first cursor through and including the
second. Omit either bound for the beginning or current end. A foreign or
reversed range fails. Narrow the range if it exceeds 256 events or 64 KiB.
There is no partial success. In Rust use
`Session::trace_json(state_dir, id, after, through).await`.

The single v1 JSON object has kind `trace`. Check `from_origin` and
`through_head` to see which boundaries were included. Within `events`,
`seq` numbers rows from one. Equal `commit` values group a single journal
change. Turn aliases start at one in order of appearance. A null turn
means the event has no associated turn. Links point to earlier sequence
numbers in this export.

| Event | Each entry in `links` refers to |
| --- | --- |
| `answer`, `source` | The corresponding `tool_settled` row |
| `branched` | The selected answer |
| `response_bound`, `late_usage` | The original `reserved` row, even after a replacement |
| `promoted`, `steered`, `withdrawn`, `resumed` | The original `accepted` command |

A null link means the parent falls outside the range. `blake3` is the
lowercase digest of the exact compact JSON array bytes, brackets included.
It checks the rows only and cannot prove origin or authenticate the export.

Unlike the private history format, this view excludes session IDs, cursors,
paths, source text, prompts, answers, errors and raw usage. Activity patterns
and branch relationships can still be sensitive. Review before sharing.
This is a local diagnostic with no execution or import path. A range does
not restrict access to a particular actor.

## Check an outstanding request

After exit 3 or a lost connection, keep the original session directory.
Read the latest model reservation before deciding what to investigate.

```bash
"$bin" session outstanding "$id" --state-dir "$state" --json
```

The command verifies one journal snapshot. It needs no checkout, profile
or credential. It never starts an owner or sends a request. A successful
read exits 0 even if the attempt is uncertain. In Rust, use
`Session::outstanding(dir, id)` to get an `AttemptView`.

The `outstanding_attempt` record identifies the session, turn, snapshot
revision and cursor. If no reservation is open, `turn` and
`payload.outstanding` are null. Otherwise, use these fields in
`payload.outstanding` to locate the attempt.

| Field | Meaning |
|---|---|
| `attempt` | Session attempt number as a decimal string. |
| `reserved_at`, `reserved_cursor` | Revision and cursor of the original reservation. Later events can advance the snapshot. |
| `prepared_bytes` | Request size in bytes, or null for a reservation without a preparation record. |
| `http_429` | Present only if Kaji recorded HTTP 429. Its `retry_after_seconds` field is a decimal string or null if the delay is unknown. |
| `usage` | Reported token counts and [cache breakdown](#check-session-usage) for this attempt alone. Null means no report. `usage.reviewed` is true for an operator report. |
| `reconciliation_required` | True when the owner recorded an uncertain outcome. False means the journal still shows a running turn. |

A crash before dispatch and a lost reply can leave the same reservation.
Even a complete usage report cannot prove that the provider finished or
billed the request. Check the original provider records. Do not resend.
The report omits request content, digests and provider identifiers.

The owner checks queued Stop requests before reserving a prepared
attempt and again before sending it. A Stop for another turn cannot
cancel the current one. A Stop that arrives after the last check can
race dispatch.

If the live owner observes shutdown or accepts a Stop between reservation and dispatch,
history shows `not_sent` with the attempt number and `stopped` in the
same revision. The turn is held and has no outstanding request. The
reservation still counts against the budget and in `missing_reports`.
An explicit resume needs a fresh attempt. A stop request, lost reply
or process crash alone cannot establish that the model never started.
Keep a current reader with the journal. Older readers can load some
checkpoints but fail full verification if `stop_requested` appears between
the reservation and `not_sent`. Check the entire history with
[`session verify`](#verify-a-session-journal) before changing readers.

For native DeepSeek and Zro, the `http_429` event and
`reconciliation_required` share one revision. Kaji accepts one numeric
`Retry-After` header in seconds. A value of `"0"` is distinct from an
absent, repeated, malformed, date-based or overflowing value. Even a
zero delay leaves the reservation open. Kaji never schedules a retry or
switches providers on this evidence. Older sessions can lack this event.

For a positive delay, Kaji records the earliest replacement time in
`http_429.not_before_unix_sec`. The value is a decimal string in UTC
seconds since the Unix epoch, rounded up to avoid shortening the wait.
An early approval leaves the original hold and budget unchanged. Reopening
the session preserves the deadline. The check relies on the host clock.
If a positive delay has no deadline, Kaji blocks replacement. This can
happen with older records or a delay too large to represent. Keep the
newer reader for journals with deadlines. A missing or zero delay imposes
no numeric wait. Replacement still requires explicit approval.

### Review a replacement

**The provider may bill both requests.** Check the original account first.
Kaji cannot look up the lost reply or confirm the charge. If you want to
wait, leave the session on hold. No action is required.

To check the cost, use the original profile, mode and file grants.
For example, review a scripted session that lost its reply.

```bash
"$bin" session review-replacement "$id" --state-dir "$state" \
  --profile scripted --case "Simulate a lost response." --mode direct --json
```

This read checks the original binding without using a key or contacting
the provider. The `replacement_review` record shows the route, mode,
attempt, revision and remaining turn slots. For a paid route, compare
`request_bound_microusd` with `remaining_microusd`. Both amounts use
millionths of a US dollar. Kaji subtracts the full bound for each previous
reservation, even if the provider reported zero tokens. Recordings cost
nothing. `fits_budget` checks the turn and session limits only. Check
`http_429` separately for a provider delay before approving.

**Only proceed if you approve another attempt.** Use the attempt and
revision you reviewed. The following example uses the same offline
recording, which loses the second reply too.

```bash
"$bin" resume "$id" --state-dir "$state" --profile scripted \
  --case "Simulate a lost response." --mode direct \
  --replace-uncertain "$attempt" --expected "$revision" --json
```

The owner rejects a stale decision. An accepted decision records
`replacement_approved` for the original attempt. The owner checks the
current evidence, context and limits before reserving a new attempt.
A replacement can make further model calls to complete the turn under
the existing limits. Check [session usage](#check-session-usage) afterward.
Keep the newer reader for journals with a replacement decision.

In Rust, call `Session::review_replacement(options)` with the existing
session ID. Submit `Command::ReplaceUncertain` with the reviewed turn,
attempt and revision. Reuse the same command ID if the admission reply
was lost. The original receipt remains available after restart.

## Check session usage

Read the whole session, including earlier branches, from one committed
journal position. No checkout, profile or credential is required. In Rust
use `Session::usage(dir, id)` to obtain a `UsageSummary`.

```bash
"$bin" session usage "$id" --state-dir "$state"
"$bin" session usage "$id" --state-dir "$state" --json
```

The JSON output is one `usage_summary` record with a revision and cursor.
The report excludes message text, file paths, remote IDs and tool payloads.

| Field | Meaning |
| --- | --- |
| `reservations` | Attempts reserved by this session. A reservation can precede a send. |
| `reports`, `missing_reports` | Reservations with and without reported counts. An explicit zero counts as a report. |
| `reviewed_reports` | Operator reports included in `reports`. Omitted when zero. |
| `first_missing` | First attempt without a report, as a decimal string, or null. Look for that `reserved` event in the full history. |
| `input_tokens`, `output_tokens` | Reported totals, including failures and interruptions. Decimal strings preserve large totals. |
| `cache` | Breakdown of reported input by prompt cache status. |
| `outstanding` | Attempt still awaiting a terminal decision, as a decimal string, or null. An active request may finish after this snapshot. |
| `reconciliation_required` | An attempt still needs a billing check. This stays true after a successful replacement, even when `outstanding` is null. Find the original attempt in history. |

The three decimal strings `cache.cached_tokens`, `cache.uncached_tokens` and
`cache.unclassified_tokens` sum to `input_tokens`. A report with zero hits
and a known input counts as classified. A missing split leaves all of that
input unclassified. Conflicting counters also increment `disputed_reports`.
The terminal shows `Cache split unknown` when there are no classified reports.
Otherwise it shows `classified_reports` over all reservations. Check this
coverage before comparing hit rates.
For example, 40 reported input tokens with 8 hits and 35 misses contribute
40 unclassified tokens and one disputed report. No discount is inferred.

Rust hosts matching `Change::Usage` should read the optional `cache` field
or match with `..`. A present field preserves the original hit, miss and
alternate cached token counters, including disagreements. `CacheCounters::split`
checks them against the reported input. Older journals retain their totals
without a cache split. Use the current reader for new detailed records.

A missing report leaves usage unknown. Reported totals alone cannot
establish the bill. Compare with the provider account before committing
more spend. A work session may also have separate editor and review
journals. The command covers only the supplied inspection session.

### Record late usage

Use this command only for a standalone inspection session. Leave a report
missing unless you can match a provider record to one prepared, uncertain
request. Kaji cannot authenticate the record or undo an incorrect entry.
Recording counts leaves the original outcome, budget and billing hold in
place. It never sends a request.

1. Find the original `reserved` event in [history](#page-through-a-session).
   Copy its turn, attempt number and cursor. A replacement has its own cursor.
2. Save one JSON object in a private file of at most 4096 bytes.
   Use unsigned integers for `turn`, `attempt`, `input` and `output`.
   Set `reserved_cursor` to the cursor string. Set `report_digest` to the
   64 lowercase hexadecimal digits of the BLAKE3 hash of the provider's
   stable report ID. The report ID can differ from the response ID.
   Hash the exact report ID bytes without a trailing newline.
   For optional `cache` counters, include only the reported `hits`,
   `misses` and `cached_tokens`. Omit credentials and raw provider data.
3. Wait for the owner to close. Use the original workspace, profile, mode
   and file grants with a fresh numeric command ID. For a scripted session,
   repeat the original `--case`. This Zro example uses one file grant.

```sh
"$bin" session record-usage "$id" --state-dir "$state" --request "$request" \
	--profile zro --mode direct --file src/main.rs --json < reviewed.json
"$bin" session usage "$id" --state-dir "$state" --json
```

Save the receipt. For an interrupted write, repeat the same command ID
and report. Kaji rejects a second report for an attempt and reuse of a
report digest within the session. History shows `late_usage` with the
original attempt number. Review any replacement again at the new revision.

Rust hosts can call `Session::record_usage(options, id, report)` with
`Target::Existing`. An active owner can accept `Command::RecordUsage`
from a trusted operator while a replacement runs. Match `Change::LateUsage`
by its attempt number. Keep the current reader for journals with this event.

## Queue another question in the guide

Use `--guide` on a new ask. Press Enter to steer this turn or Alt-Enter
to queue a separate question. Ctrl-U withdraws the newest pending steer.
Ctrl-X withdraws the newest pending follow-up. Each list shows its own
count and most recent command ID. Use a terminal that sends a distinct
Alt-Enter key sequence.

The guide submits against the displayed turn and revision. If the queue
changes first, check the refreshed view before trying again. When a
follow-up starts, the guide switches turns with an empty input line.
Press Ctrl-Z before editing to restore the last unsent draft, even if
several queued turns have started.
Restoring it does not send anything. Esc forgets it.
The model, mode and file grants stay the same. A live follow-up can incur
another charge. Scripted follow-ups must repeat the recorded question.

## Inspect and withdraw queued input

A Rust host or a [local daemon client](daemon.md#steer-a-running-turn)
can submit steering and follow-ups to an active turn. Use
`session queue` to inspect the pending command IDs in delivery order,
including while the owner is running. It returns the session revision,
cursor and two ID lists without exposing any queued text.

Rust clients can submit `Command::FollowUpAt { turn, expected, text }`
against a running snapshot. Use its revision for `expected`. A retry with
the same command ID and fields returns the original turnless receipt,
even after promotion or withdrawal. Upgrade all journal readers first.
Older binaries cannot replay a session once it records this command.

Review both queues before resuming. A successful answer promotes the
oldest follow-up in the same revision. The foreground CLI stays attached,
prints `promoted` with the new turn and command IDs in JSON, and continues
until the queue drains or a turn stops, fails or needs reconciliation.
Each turn uses the same model, mode and file grants. A live follow-up can
incur another charge. With a scripted profile, use the original fixture
question for each turn because the same recording starts over.

```sh
"$bin" session queue "$id" --state-dir "$state" --json
```

If the session is held or uncertain and its owner has closed, withdraw
one ID with the original profile and grants. Use the queue's revision
and a fresh numeric request ID. Save those values for any retry.

```sh
"$bin" session withdraw "$id" --state-dir "$state" --profile scripted \
  --command "$queued_id" --request "$request_id" --expected "$revision" --json
```

Check the returned queue. This does not resume the session or reconcile
an uncertain provider request. The original admission receipt stays in
the journal. An identical retry returns the current queue without another
removal. A stale new request or delivery before withdrawal blocks removal.
Keep the newer reader for journals containing a withdrawal.

With a running Rust owner use `session.queued()`. Submit
`Command::SteerAt { turn, expected, text }` to bind steering to the
revision you observed. The original `Command::Steer` checks the turn alone.
To remove a pending command, submit
`Command::Withdraw { command, expected }` through its handle. After a
restart, `Session::pending_inputs(dir, id)` reads the same private queue
metadata without activating a model.

When steering arrives while the owner builds an unsent request, the owner
rebuilds once with the oldest instruction. You can still withdraw that
instruction until the owner reserves the request. Reservation, delivery
and the request digest share one journal revision. Later instructions
and follow-ups keep their places in the queue. If Kaji spent bytes
rechecking source files for the discarded request, `preparation_discarded`
records that work without reserving a model attempt.

If withdrawal changes the selection during that rebuild, the owner holds
the turn with `steering_changed` before sending anything. Check the queue
and resume at the held revision when ready. A stop also leaves any
undelivered instructions queued. Keep the current reader for journals
containing `Guided` or `DiscardPreparation` records.

## Inspect a folded model context from the CLI

Use `session context` from the original checkout with the original session
ID, profile, mode and file grants. For a different scripted question pass
`--case "$question"`. The command rebuilds the current turn from the private
journal and rechecks source evidence. It never resumes the turn or sends a
provider request. Its output can include prompts, model arguments and
source text. Keep the report outside the checkout in a private directory.

```bash
private=$(mktemp -d)
"$bin" session context "$id" --state-dir "$state" --profile scripted \
  --mode direct --json > "$private/view.json"
```

The `context` record contains `payload.input`, the JSON projection before
provider formatting, and `payload.bytes`, its original UTF-8 size. The
default inspection limit is 6,912 bytes. Use `--max-bytes N` for a limit
of 1–262,144 bytes. Changing this limit affects only this view.

If `payload.fold` is an object, it reports the omitted exchange and call
counts. Pass the saved JSON record to `--expand` on standard input with
a larger limit. A null fold means the whole projection already fit.

```bash
"$bin" session context "$id" --state-dir "$state" --profile scripted \
  --mode direct --json --max-bytes 65536 --expand < "$private/view.json"
```

Only the private link in the saved record is used. Kaji rebuilds the
input from the journal. It refuses missing or stale links, changed grants,
changed evidence, insufficient space and reports larger than 1 MiB.

### Read one omitted exchange

When the whole turn exceeds your limit, use `--expand --exchange N --json`.
Number the omitted exchanges from 1, oldest first, through
`payload.fold.exchanges`. For example, read the first group of calls
and all its replies with a 4 KiB limit.

```bash
"$bin" session context "$id" --state-dir "$state" --profile scripted \
  --mode direct --json --max-bytes 4096 --expand --exchange 1 < "$private/view.json"
```

The `context_exchange` record identifies the turn and `payload.exchange`.
Its `payload.messages` array contains one assistant message followed by
every tool reply in call order. Treat the messages as private, untrusted
data. `payload.bytes` counts the compact JSON array, including JSON escapes,
before Kaji wraps the record and escapes terminal controls.
If it exceeds the limit, Kaji returns no messages. Kaji checks the grants
and evidence for the whole turn even when you select one group.

### Revisit a completed answer

Find the `cursor` on the desired `answer` record in the detailed
[history](#page-through-a-session). Use that value for `--at` on both
the initial request and any later `--expand`.

```bash
"$bin" session context "$id" --state-dir "$state" --profile scripted \
  --mode direct --at "$answer_cursor" --json > "$private/earlier.json"
```

An answer and a queued follow-up can share a revision. Only the exact
answer cursor selects its question, applied corrections and settled results.
The next question stays out of the projection. A foreign cursor or a fold
from a different turn fails. The command leaves the current head, charges
and pending operations alone. In Rust use
`Session::context_at(options(), answer.cursor, 6912, None)`.

### Preview a provider request format

Use `--for responses` or `--for messages` with `--json` to render the
selected turn in that format. The original checkout, profile, mode and
grants must still match. Use `--at "$answer_cursor"` to select an earlier
completed answer.

```bash
"$bin" session context "$id" --state-dir "$state" --profile scripted \
	--mode direct --for responses --max-bytes 65536 --json > "$private/request.json"
```

The `request_preview` record has `payload.format`, `payload.bytes` and
`payload.input`. The `responses` input has `instructions`, `tools` and an
`input` array. The array starts with the user message and includes
`function_call` and `function_call_output` items. The `messages` input has
`system`, `tools` and a `messages` array. It represents calls as assistant
`tool_use` blocks and replies as user `tool_result` blocks. Kaji replaces
recorded call IDs with position-based IDs that pair each call and result.

The preview includes the selected question, applied corrections and every
complete tool exchange. It does not fold exchanges. If the full input
exceeds the limit, Kaji returns no record. `--expand` and `--exchange` cannot
be combined with `--for`. The default limit is 6,912 bytes. `--max-bytes`
accepts 1 through 262,144 bytes. `payload.bytes` counts the compact JSON
input, including JSON escapes, before the record envelope and terminal-safe
escaping. This limit does not change the live request limit.

Pending calls or steering in the selected turn, changed grants or evidence,
invalid exchanges, duplicate JSON argument keys, and separately stored wire
arguments block the preview. The preview contains no model, routing,
authentication, headers or generation settings. Kaji does not read the
provider API key, send a request, or check whether a provider will accept
the preview. Keep the output private and treat tool results as untrusted.

## Recall a file read from the active turn

Use `session recall` when a whole fold will not fit or you only need one
excerpt. The command uses the original checkout, profile, mode and grants,
just like `session context`. For other scripted questions repeat `--case`.
Use a non-sensitive search term since command arguments may be visible to
other processes. Treat results as private, untrusted source text.

```bash
recall=("$bin" session recall "$id" --state-dir "$state" --profile scripted
        --mode direct --json --query "Invalid arguments")
"${recall[@]}"
# Use the link from the selected hit.
"${recall[@]}" --follow "$link" --max-bytes 1024
```

By default, search takes a nonblank case-sensitive literal of up to
128 UTF-8 bytes. Add `--terms` to find code words in any order. For
example, `--query "arguments extra" --terms` matches
`rejects_extra_arguments`. All query words must occur within 256 UTF-8
bytes in one returned read. Words are runs of Unicode letters and numbers.
Underscores and punctuation separate words. Only ASCII case is ignored.
The same query byte limit applies. Include at least one word.

Repeat `--terms` and the original query text for each page, follow and
slice. In Rust, pass `RecallQuery::Terms(text)` to
`Session::recall_matching` or `Session::recall_slice_matching`.

The `recall` record reports how many returned reads the search covers in
`payload.scanned`. Each of up to four `payload.hits` shows the first match
in a different read, newest first. Pass a non-null `payload.next` to
`--after` with the same query for older hits. Repeated reads have distinct
evidence IDs even if the text matches.

Each hit identifies the evidence, path, file revision, first line and
half-open byte range `[start, end)` of its text. A preview contains up to
256 UTF-8 bytes. `truncated` tells you if the preview leaves out part of
the stored read. `complete` tells you if that original read reached the end
of the file. Follow the hit's `link` to retrieve that entire read.
The optional follow limit applies to source text before JSON escaping,
defaults to 8,192 bytes and accepts 1–8,192. If the read would exceed
that limit the command fails without printing a partial result.

To read in smaller pieces, start at byte zero of the stored read.

```bash
"${recall[@]}" --follow "$link" --offset 0 --max-bytes 64
```

Repeat the command with `payload.next_offset` as the new `--offset`.
Stop when it is null. Both offsets count bytes within the read. The
hit's line and byte range still refer to the file. Each piece ends at
a UTF-8 character boundary. An offset outside the read or inside a
character fails. The limit must fit at least one character. Each call
has its own limit. Search and whole-read results omit `next_offset`.

Recall searches one turn. By default it uses the active turn. To search
the input to a completed answer, add `--at ANSWER_CURSOR` to every
command. Copy the cursor from the detailed `answer` event. A queued
follow-up can start at the same revision and has a different cursor.
Rust callers can use `Session::recall_at` with `Some(answer)`.

Only pages returned intact in the selected turn can match. This includes
folded reads and excludes guest intermediates and other turns. An empty
result says nothing about unread files. Each call checks the session and
revalidates that turn's evidence. A link requires the same query and
selection. Active links expire when the head advances. A link cannot
grant file access.
Pending tools or steering, changed grants and stale evidence prevent recall.
These reads never resume the session, change citations or contact a model.

In Rust, supply fresh host-owned options for the same existing session.

```rust
let page = Session::recall(options(), "Invalid arguments", Recall::Search { after: None }).await?;
if let Some(hit) = page.hits.first() {
    let action = Recall::Follow { link: hit.link.clone(), max_bytes: 1024 };
    let full = Session::recall(options(), "Invalid arguments", action).await?;
    assert!(!full.hits[0].truncated);
    let (part, next) = Session::recall_slice(options(), None, "Invalid arguments", &hit.link, 0, 64).await?;
    assert!(part.hits[0].text.len() <= 64);
    assert_eq!(next.is_some(), full.hits[0].text.len() > 64);
}
```

## Branch from an answer

Use a detailed `answer` cursor as the parent and the latest `status`
revision as the expected session head. The session must be finished.
To explore a sibling, select the same parent again with the updated head.
The scripted profile is pinned to one fixture question. Repeat the original
question to rerun its checks on fresh evidence.

```bash
"$bin" session branch "$id" --state-dir "$state" --profile scripted \
  --mode direct --from "$answer_cursor" --expected "$revision" --json \
  "Where does this CLI reject extra arguments, and which test covers it?"
```

With an approved live profile, supply the new question and the original
profile, mode and grants. This starts a new provider turn and can incur
charges. Attempts and spending reservations continue across branches.
Use [answer inspection](#revisit-a-completed-answer) for a read-only view.

The new turn receives the selected chain of user questions and applied
corrections, in order, followed by the new question. Kaji limits this
combined text to 2,048 bytes as a JSON string and refuses to truncate it.
The model must obtain fresh evidence. It receives no earlier assistant
answers, file handles, source excerpts or sibling turns. The private event
history spans all branches and records the parent in `branched.payload.from`.
A branch shares the session's owner and grants. It is unsuitable for
isolating different users.

In Rust submit `Command::Branch { from, expected, text }` under a fresh
command ID. A repeated ID and identical request return the same receipt.
A stale revision, foreign cursor, or unfinished session blocks a new branch.
After an interrupted CLI submission check the journal before taking another
action. Older builds cannot decode a journal once it contains a branch.
Keep the newer reader when rolling back.

## Inspect a folded model context from Rust

Before each model call, Kaji keeps the current question, applied corrections
and newest complete tool exchange. Under pressure it folds the oldest
exchanges as a group. A call and all its results stay together, including
joined reads inside a guest program. An oversized required group stops the
turn. If the omitted groups contain a rejected batch or a guest error,
a warning stays in the system message. It reports that a failure occurred
without copying error text or assuming the failure is still unresolved.
If the warning and newest group cannot fit, the turn stops.
When there is room, the system message also includes a short fold ID and
counts. It quotes no tool or file text. Rebuilding starts from the original
journal entries every time.

New answers cite reads from the exchanges retained for the final request.
Earlier reads remain in the private journal. Expanding the context later
cannot change the citations. An inspection citation records a read within
an exchange. A guest program may transform its result. [Delegated
tasks](work.md) additionally require the full page in the tool output.
Older journals retain their original citations, including reads that may
have been folded. Use the current reader for new folded requests.

For a stored session, call `Session::context` with fresh host-owned
`OpenOptions` using `Target::Existing(id)`, the original profile, root and
grants. The result is the current turn's JSON projection before optional
navigation hints and provider formatting. The example assumes `options()`
recreates those options.

```rust
let view = Session::context(options(), 6912, None).await?;
if let Some(link) = view.fold {
    let expanded = Session::context(options(), 65_536, Some(link)).await?;
    assert!(expanded.fold.is_none());
}
```

To retrieve only the first omitted exchange, pass the link to
`Session::context_exchange(options(), None, link, 1, 4096).await?`.
The result contains the JSON message array as UTF-8 bytes. Use
`Some(answer_cursor)` for an earlier answer.

The private `ContextFold` links the session and turn to the omitted
exchange count, call count, evidence IDs and a digest of the exact projection
inputs. It stays available even when no notice fits in the prompt. A link
grants no access. Expansion rechecks grants, source revisions and coverage
for the entire turn. Full expansion returns the projection only if the same
inputs still apply and everything fits the new byte budget (1–262,144).
Pending calls or steering block inspection. A later turn replaces the
current one. Changed or unavailable evidence requires a fresh inspection.

To render a complete provider-format input, pass the same host-owned options
to `Session::preview_request`. The result is compact JSON as UTF-8 bytes,
without the CLI record envelope. The limit is required and accepts 1 through
262,144 bytes. The call fails if the whole input exceeds the limit.

```rust
use kaji_runtime::session::{RequestFormat, Session};

let input = Session::preview_request(options(), None, RequestFormat::Responses, 65_536).await?;
```

Use `RequestFormat::Messages` for the messages format and
`Some(answer_cursor)` for an earlier completed answer. The
[CLI preview](#preview-a-provider-request-format) describes the returned
fields and the cases that block a preview.

These reads make no provider calls, append no journal entries and leave
the live request limit unchanged. Keep the link and `input` private.
Treat all tool output as untrusted.

## Read and disclosure limits

By default the CLI grants `src/main.rs` and `tests/cli.rs` under the working
directory. To replace the defaults, repeat `--file RELATIVE` on `ask` and
supply the same 1–32 exact files in the same order on `resume`. A changed grant set cannot
advance a held session. Guest `find` accepts up to eight matches by default.
Use [an explicit limit](program.md#find-granted-files) for up to 32. Scripted
questions still expect their fixture contents. The state-only `session show`
command displays recorded history without new file access.

For offline custom queries, try [saved programs](program.md),
[named reviewers](review.md) and the [read-only MCP server](mcp.md).

Use regular UTF-8 files without NUL bytes, symlinks, or mount
crossings. Each file can contain up to 1 MiB. The turn allows 16 MiB of
file reads and up to 32 inspection operations. A search page contains
up to 32 hits. Reads request up to 64 lines. A model session returns
whole lines and targets 2,560 bytes of text after JSON escaping. A single
longer line can use up to 8 KiB. Use focused ranges. Large lines, multiple
results or a long prompt can still exceed the entire request limit.
[Saved programs](program.md) retain their 8 KiB page limit.

Direct requests use one-based lines. The model sees line numbers and
handles. A partial live read supplies `next_read` arguments for the next
line. Byte offsets remain in private evidence and the host feed.
Treat partial results as incomplete evidence. If dispatch fails after reading
data, the inspector retains the call and byte charges. A failed call adds
no new file or continuation handles to the saved turn.

Guest programs can use [CollectionsV1](../planning/guest-release-a.md#collectionsv1)
to limit or reverse a list and handle missing lookup results. These operations
use the same read grants. [NamedV1](../planning/guest-release-a.md#namedv1)
adds records, enums and bounded helper functions. Only the entry block can
request reads. Keep an inspector that supports the session's guest profile
for recovery.

Protect state, backups, terminal output, and JSON logs as private data.
They can contain questions, paths, excerpts, and answers. Keep secrets
out of questions and granted files. Command arguments can appear in shell
history and process listings.

## Live provider boundary

**A paid run requires separate operator approval.** Use only synthetic
data for qualification. Both profiles can send questions, tool definitions,
conversation history, and selected repository evidence to the chosen host.

| CLI profile | HTTPS destination | Host profile | Host secret |
| --- | --- | --- | --- |
| `--profile zro` | `https://zro.moonmath.ai/v1/chat/completions` | `KAJI_ZRO_PROFILE` | `KAJI_ZRO_API_KEY` |
| `--profile deepseek` | `https://api.deepseek.com/chat/completions` | `KAJI_DEEPSEEK_PROFILE` | `KAJI_DEEPSEEK_API_KEY` |

The trusted host injects only the selected key into the Kaji process
environment. Use a secret manager. Keep keys out of chat, shell history,
arguments, profile JSON, logs, and the repository. Rotate any exposed key.
Both routes ignore standard proxy variables and disable redirects, HTTP
retries and provider fallback. Only Zro accepts an explicit
`KAJI_ZRO_HTTPS_PROXY` for an HTTP CONNECT tunnel. Leave it unset for
direct HTTPS. Supported hosts are `localhost`, `127.0.0.1`, `[::1]` or the
managed `http://proxy:8080` endpoint. Use only a trusted proxy. Credentials,
paths, queries and fragments are rejected. TLS hostname and certificate
verification stay enabled.

The inspection binding includes the program contract and the selected
tunnel. Resume with the same binary, profile, account, proxy, budget and
mode. Keep the original inspector for held sessions created before the
program contract changed. Never recreate an unsettled request. Viewing history
requires no key.

Supply the selected profile as a JSON object in the corresponding host
environment variable. The runtime accepts the same settings through
`ModelProfile::Zro(DeepSeekOptions)` or `ModelProfile::DeepSeek(DeepSeekOptions)`
with the `deepseek` feature. Add `guest` for guest mode.

| Field | Required value |
| --- | --- |
| `revision` | Exactly `deepseek-v4.1-flash-1214` for Zro. For native DeepSeek use a provider-confirmed `deepseek-<family>-YYYYMMDD` |
| `account` | Opaque account reference string, separate from the key |
| `max_cost_microusd` | Positive integer session ceiling in millionths of a US dollar |
| `request_bound_microusd` | Positive integer upper cost per cold request in the same units, within the ceiling |
| `guest` | Boolean matching the selected mode, true for guest |
| `approved_non_thinking_tools` | Boolean true only after verification of the pinned route and tool continuation |

Verify the account price and token bound independently. The 8,192-token
window reserves 6,912 input tokens, 1,024 output tokens, and a margin
of 256. The rendered byte limit alone cannot certify the token count.
No revision, price, or account is approved by this guide.

### Zro setup

The [Zro model](https://zro.moonmath.ai/docs/models/deepseek-v4.1-flash-1214)
defaults to high reasoning effort. Kaji sends `reasoning_effort: "none"`,
requests streaming usage and sets `X-Zro-Infra-Only: true` to restrict
[Chat Completions](https://zro.moonmath.ai/docs/api) to Zro infrastructure.
The decoder accepts Zro’s null stream placeholders, a zero cache-creation
counter, and nonnegative cost metadata. A charge above the configured
request bound stops continuation. Reservations remain charged even if
reported usage is missing or lower.

On this route, a file listing can include a partial Rust outline for up to
eight already granted files of at most 16 KiB each. This discloses selected
top-level function names, line ranges and match fallback locations. The hints are heuristic. Comments and string literals do
not supply function names. Inspect only files approved for this disclosure.

The model can search directly or use a listing for navigation. In direct
mode it reads by issued handle. In guest mode it submits a complete
[checked Rust program](program.md) to `fabric_exec`. Kaji preserves the
submitted source. A block name or an extra `join` argument cannot substitute
for a program. For a known file and line, use `kaji.file` and `kaji.read_at`.
An unscoped literal search can match text in comments and strings.

The model can request more evidence after reading a page. The session
bounds all requests and child calls. Verify the citations against the
source before relying on the answer.

This example for `KAJI_ZRO_PROFILE` deliberately blocks sending. Replace the
account alias and example limits with verified values. Set the approval
flag to true only after reviewing the route, pricing and token limits above.

```json
{
  "revision": "deepseek-v4.1-flash-1214",
  "account": "synthetic-trial",
  "max_cost_microusd": 32000,
  "request_bound_microusd": 4000,
  "guest": false,
  "approved_non_thinking_tools": false
}
```

With an approved profile and a dedicated, capped key injected on the
trusted host, run the following from the copied fixture. This command
can incur charges. For guest mode set `guest` to true, pass `--mode guest`
and use a fresh state directory.

```bash
"$bin" ask --profile zro --mode direct --state-dir "$trial/zro-direct" --json "$question"
```

## Roll back and preserve history

1. Stop new admissions. Record the binary revision, session IDs, pending
   attempts, and observed usage. Wait for the writer to exit.
2. Keep the matching inspector and original state directory. Preserve
   a verified backup of the entire directory, including SQLite sidecars.
   A copy has a different directory identity and cannot replace the
   original for resume.
3. For unrelated replay work, build from the source root with
   `forge build --no-llvm-fallback --locked --offline --release -p kaji --no-default-features --target-dir target/replay`.
   Use `target/replay/release/kaji run examples/members.json Cargo.toml`.
4. Use an older inspector only after verifying schema and guest image
   compatibility. Journals with the new `ModelFailure` record require a
   reader that understands usage on failed attempts. Diagnose backups in
   a separate directory. Reconcile external attempts newer than the backup.
   Never run concurrent writers or rewind billing records.
5. Repeat the failing case and a clean restart before admitting new work.
