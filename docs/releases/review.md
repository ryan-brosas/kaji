# Run a named local reviewer

The [inspect build](inspect.md) can run a named, checked [saved program](program.md)
and keep one report across restarts. The operator owns a trusted catalog
outside the project. A reviewer has read-only file grants. It gets no model,
shell, client credentials or network access.

From an empty workspace, try this example with Kaji on PATH.

```sh
private=$(mktemp -d)
mkdir "$private/catalog"
printf '%s\n' 'fn load() {}' > lib.rs
printf '%s\n' 'fn save() {}' > other.rs
cat > "$private/catalog/load.kaji" <<'PROGRAM'
{
    let hit = kaji.grep("fn load(").await?;
    Ok(kaji.read(hit, 1).await?)
}
PROGRAM
dir="$private/review"
kaji review start "$dir" "$private/catalog" load --file lib.rs --file other.rs
kaji review show "$dir"
```

Use the latest JSON `digest` in place of DIGEST for each action.

- `kaji review steer "$dir" DIGEST --file lib.rs` narrows the assignment.
  Omitting a file revokes it for the rest of this review.
- `kaji review run "$dir" DIGEST` checks the pinned reviewer and file
  revisions, runs the program and commits its result, usage and attribution.
  Repeating the same request after a lost reply returns the same report.
  A guest error is a report too. Check `view.outcome.result` for `Ok` or `Err`.
- `kaji review cancel "$dir" DIGEST` closes a pending assignment.
  If you lose the reply, repeat the command with the same assignment
  digest. Kaji returns the cancellation receipt without adding a row.
  Earlier assignments and the receipt's own digest fail this check.
  A reported or cancelled review is final.

A trusted [MCP client](mcp.md#run-one-assigned-review) can start a single
assignment and recover its receipt. With [queue mode](mcp.md#queue-a-review-for-the-operator)
the client records a request. The operator can run or cancel it with the
queued digest or [authorize execution in advance](#watch-one-queued-review).
The report stays in this journal.

Keep a queue-aware reader for these journals. Rust callers matching
`Outcome` must handle `Queued`. On a queued report, `request` identifies
the operator's run and `queued_by` identifies the original assignment.
Synchronous reports omit `queued_by` on disk.

A changed input or removed program prevents fresh execution. A file can
change between checks. The runner compares revisions before and after a
read and verifies each returned span. It does not lock the source tree.
Use an immutable checkout when exact snapshot isolation is required.

Use `kaji review show "$dir"` for the latest assignment and outcome.
For a local audit, `kaji review history "$dir"` returns the original
assignment, each narrower assignment, any queue entry, a passed check if
present and the final outcome
in order. Rust callers can use `kaji_runtime::review::history`. Both reads
work after the program is removed.

Keep the journal and its output private. History includes earlier file
paths and revision identifiers, even for revoked grants. Reading it never
reopens those files or restores access. The SSH reviewer exposes only the
current outcome of eligible assignments and excludes queued reviews.
A crash before commit may require repeating local reads.
The journal admits only one committed report. Separate VPS qualification
remains deferred.

## Require a check before review

To run a reviewer only if the selected files meet a condition, put two
distinct named programs in the trusted catalog. Both get the same pinned
file grants. With the `load` reviewer from the example above, prepare a
new assignment that checks for a matching function first.

```sh
cat > "$private/catalog/present.kaji" <<'PROGRAM'
{
    let hits = kaji.grep_all("fn load(").await?;
    Ok(0 < hits.len())
}
PROGRAM
dir="$private/checked"
kaji review start-checked "$dir" "$private/catalog" present load --file lib.rs
```

Use [queue mode](mcp.md#queue-a-review-for-the-operator) with the final
assignment digest. Synchronous MCP and SSH cannot run this assignment.
The [watcher](#watch-one-queued-review) can handle both steps. It checks
the deadline and takes the writer lock separately for each. To control
the steps manually after `workflow_start`, inspect the queue and use the
digest from its private output.

```sh
kaji review show "$dir"
kaji review check "$dir" QUEUED_DIGEST
```

Only `Ok(true)` passes. The journal stays `queued` and records the check
request and usage in `view.passed`. Use the **new** digest with
`kaji review run "$dir" PASSED_DIGEST` or `kaji review cancel "$dir" PASSED_DIGEST`.
Any other guest result ends the assignment with an error report. The
reviewer never receives the check output. Each program has its own guest
limits. The final report totals calls and bytes across the executed steps.

If the process stops after the check commits, restart the watcher with
the original assignment digest or use `review show` to recover the next
decision. Retrying the check with the queued digest never runs the
reviewer. Keep both programs and the granted files unchanged until the
review finishes. Replacing a program with identical text invalidates
its fingerprint. Cancel a blocked assignment before preparing a new one.
Use a reader that understands checked reviews. Rust callers can use
`start_checked` and `Action::Check` in `kaji_runtime::review`.

## Watch one queued review

After checking the program and narrowing the file list, copy the digest
of the **ready assignment**. Use the same absolute, canonical directory
and assignment digest as the [queue adapter](mcp.md#queue-a-review-for-the-operator).
Keep the output private. The operator receives the full report.

```sh
kaji review watch "$dir" ASSIGNMENT_DIGEST --until "$(( $(date +%s) + 300 ))"
```

This foreground command authorizes one local run. Start it before or
after the request arrives. It waits for that assignment to enter the queue,
then uses the queued digest under the same writer lock as a manual run.
Changing the assignment or cancelling it invalidates the watch. A changed
program or input blocks execution. Inbox reviews and synchronous reports
are ineligible.

The Unix deadline must be one second to one hour ahead. It limits when
the watcher can take the writer lock. An admitted run can finish later.
The client's deadline is independent. Stopping the watcher leaves any
pending request in the journal. To revoke it, cancel with the current digest.

After interruption, repeat the command with the original assignment digest
and a fresh deadline. If the report committed, Kaji returns it without reading
the inputs again. A crash before commit can repeat local reads. Rust hosts
can call `kaji_runtime::review::watch`.

## Watch several queued reviews

Use one foreground process for 1 to 16 local assignments. Supply each
canonical directory and its original ready assignment digest together.
Give the watcher a single deadline up to one hour away.

```sh
kaji review watch-all "$first" "$first_digest" "$second" "$second_digest" \
  --until "$(( $(date +%s) + 300 ))" > private-reports.jsonl
```

Protect the output file. Each line contains the full private report,
including its `view.session`. Use the session ID to identify the result.
The second review can finish before the first request arrives.

The watcher checks all bindings before running any review. Duplicate
sessions, direct reports and inbox assignments fail that check. It
visits pending queues in order, runs one local program at a time and
waits 250 ms between passes. An idle queue holds no writer lock.
Drain the output as it arrives. A blocked output or slow run can delay
the next admission.

An error, cancellation of a pending assignment or deadline expiry stops
the watcher. Completed reports stay committed and unstarted requests
stay in their journals. After an interruption, restart with the original
digests and a new deadline. Committed reports can appear in the new
output again. Use a fresh output file for each run.

Rust callers can pass a slice of directory and digest pairs, a deadline
and a report callback to `kaji_runtime::review::watch_all`.

## Select a review skill

An operator can explicitly inspect a directory containing `SKILL.md` and
`review.kaji`. The Markdown gives human instructions. Kaji executes only
the checked program, with the files named on the command line. It never
searches for skills, follows Markdown links, runs scripts or sends the
instructions to a model.

Try the [unwrap review](../../examples/skills/inspect-unwrap/SKILL.md)
from the Kaji source root with the inspect binary on PATH. Use a supported
Linux filesystem for the temporary workspace and private state.

```sh
skill="$PWD/examples/skills/inspect-unwrap"
trial=$(mktemp -d)
mkdir "$trial/work"
cd "$trial/work"
printf '%s\n' 'fn take(v: Option<usize>) -> usize { v.unwrap() }' > lib.rs
kaji review skill "$skill"
```

Read the JSON `instructions`, `program` and `bounds` before choosing the
skill. The example looks for a single literal `.unwrap()` and reads up to
three lines. A match in a comment can be a false positive. The operator
still needs to check whether the value is guaranteed to be present.

```sh
dir="$trial/review"
kaji review start-skill "$dir" "$skill" SKILL_DIGEST --file lib.rs
kaji review run "$dir" SESSION_DIGEST
kaji review show "$dir"
```

Replace `SKILL_DIGEST` with the preview's `digest`. For `SESSION_DIGEST`
use the latest digest from `start-skill`, `show` or `steer`. The usual
steering, cancellation and single-report rules apply. The session keeps
the skill directory, name, description, invocation policy and digest under
`view.assignment.skill`. Existing catalog assignments omit this field.

### Package rules

- Use a directory outside the reviewed workspace and separate from the
  journal. Both absolute and relative paths must omit `..`. The only
  entries allowed are the two named regular UTF-8 files, each at most
  8,192 bytes. Symlinks, hard links and mount crossings inside the
  directory are rejected.
- Use this exact three-field header between `---` lines, in any order,
  with a nonempty Markdown body. Fields are literal, single-line values.
  Additional or repeated fields fail inspection.

```markdown
---
name: inspect-unwrap
description: Locate one unwrap call for manual review.
disable-model-invocation: true
---

Check the caller's assumptions and error handling.
```

The name allows up to 64 lowercase ASCII letters and digits separated by
single hyphens. The description starts with a letter or digit, allows up to
256 UTF-8 bytes and excludes colons, hash signs, tabs and trailing spaces.
The invocation policy must be `true`. The companion program follows the
[saved program rules](program.md).

The skill digest binds the directory and both files, including their
contents and filesystem identities. Kaji checks them at admission and
before and after execution. Moving, replacing, editing or removing an
input can invalidate a pending review. Cancel it and inspect the new
package before starting again. A committed report remains readable after
removal. The digest identifies the reviewed package locally and gives no
assurance about its publisher.

## Review one inbox message

On Linux build with `--features inspect,fix` or `--features remote,fix`.
This is a local operator command. Choose a trusted catalog program whose
name matches the exact [team member name](team.md#recovery-and-limits).
For a message to `qa.lint`, pass `qa.lint` to `start-message` and provide
`qa.lint.kaji` in the catalog. Dots are literal characters. Plain
`review start` still accepts only ASCII letters, digits, underscores and
hyphens. This `lint.kaji` uses a message as a search term and attributes
the result to its sender.

```rust
{
    let hit = kaji.grep(kaji.payload("message")).await?;
    Ok((kaji.payload("sender"), kaji.read(hit, 1).await?))
}
```

Select the board ID and the message's own revision from the
[recipient's inbox](team.md#read-an-inbox-after-restarting). Keep the
board, catalog and a fresh review directory outside the checkout.

```sh
kaji review start-message "$dir" "$catalog" lint "$board_dir" "$board_id" "$message_revision" --file lib.rs
kaji review show "$dir"
```

To select the oldest visible message still marked `stored`, use
`start-next` with the current **board revision** instead. Use a fresh
directory for each selection.

```sh
kaji review start-next "$dir" "$catalog" lint "$board_dir" "$board_id" "$board_revision" --file lib.rs
```

A stale revision or an empty queue leaves the directory absent. Both
commands pin one message without reserving it. If another session claims
it first, this assignment cannot switch to a later message. Start a new
selection with a fresh board revision.

Review the assignment, sender, program and file grants. Use the current
assignment digest to run or cancel. Steering may only narrow the grants.

```sh
kaji review run "$dir" "$digest"
```

The message and sender are [named inputs](program.md#bind-named-inputs-to-a-saved-program).
Message text cannot grant files, change the code or authorize a model
request. Program output may include private inputs. This assignment
cannot be served through the MCP or SSH reviewer.

The first authorized run reserves the message for this session before
program execution. Competing sessions cannot use the reservation. A crash
before the report commits can repeat local reads. Repeat the run in the
same directory with the same digest. A committed report reopens even if
the board is offline. A processed or withdrawn message, revocation of
either member, a replaced board or stale inputs block fresh execution.
Kaji checks availability again under the board lock even when recovering
an admission. [Revocation](team.md#withdraw-a-message-or-revoke-a-peer)
cannot stop a program already running.

After inspecting the report, the recipient can separately acknowledge
processing or send a reply through the board. If recovery is impossible,
cancel the pending review. A committed reservation stays with that
session, even if you repeat the cancellation. Cancelling leaves the board
and any existing acknowledgment unchanged. A new assignment needs a new
message. These selection commands do not run the review, reply or approve a
task automatically.

## Watch for one future message

Use a Linux build with `--features inspect,fix` or `--features remote,fix`.
Keep the board, trusted local catalog and new review directory outside the
checkout. Choose the current board ID and revision. The sender and reviewer
must be active board members, and the sender must differ from the reviewer.
Inspect the board before selecting a future message from `lead` to `lint`.

```sh
kaji team show "$board_dir"
```

Copy `board` and `revision` into `$board_id` and `$board_revision`. The
catalog must contain the selected `lint.kaji` program described above.

```sh
private="$(mktemp -d)"
dir="$private/inbox-review"
kaji review start-inbox "$dir" "$catalog" lint "$board_dir" "$board_id" "$board_revision" lead --file lib.rs
kaji review show "$dir"
```

`start-inbox` checks the board snapshot and records the reviewer, sender,
program and file grants. It neither reserves a message nor runs the program.
Messages at or before the pinned revision are ignored. The assignment can
select only the first later direct message from `lead` to `lint`. Other
senders and recipients do not match.

Copy the ready assignment's `digest`. Use an absolute, canonical path for
`$dir` and replace `ASSIGNMENT_DIGEST` with that value.

```sh
dir="$(cd "$dir" && pwd -P)"
kaji review watch-inbox "$dir" ASSIGNMENT_DIGEST --until "$(( $(date +%s) + 300 ))"
```

The foreground watcher waits for the match and runs at most one review.
It retries a busy review or board writer until the same deadline. Other board
traffic can advance the revision while the watcher checks the first match.
Admission rechecks that message under the board lock.
The Unix deadline must be one second to one hour ahead. It limits when the
watcher can acquire the review writer. An admitted review can finish later.
To check once without waiting, run `kaji review run "$dir" ASSIGNMENT_DIGEST`.
If no message matches, the assignment remains ready.

`review steer` can narrow the file grants and returns a new assignment digest.
Use that digest for the watch or run. Cancel a pending assignment with
`review cancel` and its current digest. Steering or cancellation invalidates
a watch using the earlier digest.

If the first matching message was withdrawn, processed or reserved by another
session, the review fails. It cannot take a later message instead. A successful
run records one board admission before execution, but does not acknowledge the
message, send a reply or approve a task. Keep the command output and review
journal private. Inbox watches are local only and cannot be served through MCP
or SSH.

After interruption, repeat `watch-inbox` with the same assignment digest and a
fresh deadline. A committed report can be recovered even if the board is offline.
A crash before the report commits can repeat local reads. Changed inputs, a
replaced board or revoked members block fresh execution.
Rust callers can use `review::start_inbox` with an `InboxWatch`, then
`review::watch_inbox` with the resulting digest and Unix deadline.
