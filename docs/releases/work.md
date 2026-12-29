# Run a local coding task

Build on [supported Linux hosts](fix.md#scope-and-recovery) with
`forge build --no-llvm-fallback --locked --release -p kaji --features inspect,author`.
The default replay build has no `work` command.

One parent journal tracks a lead investigator, a proposed patch, isolated
tests and a separate reviewer. Both sessions must return source excerpts.
The reviewer must cover the changed lines. A verdict alone cannot release
a patch.

## Check what the reviewer receives

New authorizations pin `plan.neutral_review` to true. A fresh session gets
the operator's goal, granted paths, changed files and inclusive line ranges
on the tested candidate. The host asks whether the candidate meets the
goal without introducing a regression. The lead's proposed change goes
to the editor. Its free-text review question remains in the private
assignment for the operator. Neither field is copied into the reviewer
prompt.

Inspect the goal and candidate too. Both are visible to the reviewer.
Separate sessions can still use the same provider and model. A peer
decision on the [team board](team.md#require-independent-review) has
its own identity requirements.

Existing plans without the field retain the original lead-authored question
on recovery. Start a new plan if you require a neutral prompt. Use the
current reader for new plans. Older readers reject the added field.

Keep the required excerpts in the final request for each role. If later
tool results push those exchanges out of context, Kaji refuses the
assignment or review. Check the child history and start a new plan with
a narrower scope if needed. Expanding the journal cannot change the verdict.

## Plan the task

Start in the root of a Git checkout. Use a trusted task file outside it.
Choose a new private state directory on local storage outside the source.
Keep both directories, logs, backups and JSON output private. They may
contain full files, questions, test output, patches and provider responses.

Here is the shape of a task for a synthetic project. Use the
[provider limits and credential setup](inspect.md#live-provider-boundary).
The example budget is illustrative. Verify the account, cold request
price and token bound before sending. Set `guest` to false for direct
tools. The options in this file replace the inspection profile variable.
Only the process that runs the task needs access to the provider key.

```json
{
  "goal": "Include customers with exactly 50 points in the reward.",
  "files": ["README.md", "loyalty/rules.py", "check.py"],
  "editable": ["loyalty/rules.py"],
  "argv": ["/usr/bin/python3", "-B", "check.py"],
  "models": {
    "route": "zro",
    "options": {
      "revision": "deepseek-v4.1-flash-1214",
      "account": "approved-account",
      "guest": true,
      "approved_non_thinking_tools": true,
      "request_bound_microusd": 40000,
      "max_cost_microusd": 680000
    }
  }
}
```

Every file in `files` must be committed and unchanged. For replacement
plans, grant up to 32 exact files and list the selectable subset in
`editable`. Use a small UTF-8 edit target that fits the [edit request](author.md).
Keep test code outside the editable set. The absolute test executable and
all arguments come from the operator. Tests run in fresh isolated copies of
the committed project, including committed dependencies outside the files
granted to the model. Review the command and the repository inputs.

```sh
kaji work plan "$state" "$task"
kaji work show "$state"
```

Planning performs local checks. Review the base, grants, goal, provider,
expiry and command before using the reported `authorization`. This decision
permits the model to inspect all granted files, receive the entire selected
edit target, propose one literal substitution, run the approved command
on the base and candidate, and send candidate excerpts to the reviewer.
For per-request approval use [separate edit drafting](author.md).

To withdraw a plan before its first run, use
`kaji work cancel "$state" "$authorization"`. Check for a `cancelled`
event with `work show`. Repeating the cancellation is safe. The original
authorization can no longer start work, even after a restart. If a run has
already started, cancellation of the plan is refused.

## Plan several edits in one file

For a change that needs more than one replacement, start a fresh plan
with the same task file and a new state directory.

```sh
kaji work plan-batch "$state" "$task"
kaji work show "$state"
```

Check that `plan.edit_mode` is `batch` before authorizing it. The
[batch rules](author.md#review-multiple-edits-in-one-file) allow 1–16
nonoverlapping replacements against the same original file. The editor
still gets one request. The lead selects one inspected file from
`editable`. The operator's choice survives restart. An ordinary `plan`
omits the mode and accepts only a single replacement. A reply in the
wrong format stops the run before tests.

The test pair and final decision cover the whole patch. The reviewer
must return evidence for the entire range from the first through the
last changed line in the candidate, including intervening lines.
Widely separated edits can exceed the reviewer's read budget.

## Plan edits across several files

For one combined patch, list **two to four distinct paths** in `editable`,
in the order you want to disclose them. Each must also appear in `files`.
The test command should check the combined change.

```sh
kaji work plan-files "$state" "$task"
kaji work show "$state"
```

Check that `plan.edit_mode` is `files` and review the entire ordered list.
This authorizes disclosure of every editable file in full. The lead must
return source evidence for each one and repeat the exact list. The
[editor](author.md#review-edits-to-several-files) gets one request and
must change each file, with up to 16 replacements in total. One test pair
covers the entire patch.

In the `proposed` event, `lines` covers the first file and `additional_lines`
covers the rest in order. Each range is inclusive. A fresh reviewer must
return candidate excerpts covering every range. If the reads exceed the
available budget, the review cannot authorize export. The final decision
applies to the whole patch. Keep a current reader for these sessions.
Existing `plan` and `plan-batch` approvals stay limited to one file.

## Plan one new file

To create a file, put exactly one new path in `editable`. List 1 to 31
distinct, unchanged tracked source files in `files` for the lead to inspect.
The new path must not appear in `files`. Choose a path at the repository root
or under an existing committed directory. It must be absent from HEAD, the
index and the checkout, including ignored files.

```sh
kaji work plan-create "$state" "$task"
kaji work show "$state"
```

Check that `plan.edit_mode` is `create`, and review the destination, inputs,
goal and test command before authorizing the run. The authorization permits
the lead's inspection and an editor request. It also permits isolated tests
and a separate review after any required board approval. The lead must return
a sourced excerpt from the granted inputs and name the exact new path. The
editor's reply must contain only a nonempty `content` string, subject to the
[create-draft limits](author.md#propose-a-new-file).

The neutral reviewer can inspect the granted inputs and the new candidate
file. The reviewer must return evidence covering every added line. The test
must fail on the base and pass on the candidate. Acceptance authorizes patch
export only. The operator's checkout remains unchanged.

Kaji checks for destination collisions during the run and before acceptance,
including entries Git ignores. It cannot exclude other writers. Check the
destination again before applying the exported patch. For team-bound work,
append `--team BOARD TASK` and, if required, `--await-approval`. Follow the
[team claim and approval rules](#use-an-existing-team-claim) before acceptance.

## Use an existing team claim

Append `--team BOARD TASK` to any planning command to bind
the work to the current peer and claim epoch. See the [shared model
budget](team.md#share-a-model-budget) for setup, charges and recovery.
The board must have a limit before any claims. Keep the board available
through acceptance. Use a current reader for team-bound work journals.

### Require board approval before testing

To complete the board task with the same patch that Work generates, add
`--await-approval` at planning time. This choice is part of the authorization.
Using `--team` alone keeps the existing model budget workflow.

```sh
kaji work plan-files "$state" "$task" --team "$board" parser --await-approval
kaji work run "$state" "$authorization"
```

1. Check `plan.team.await_approval` and inspect the last event. A successful
   pause ends at `proposed`. Investigation and editing have already run.
   No test or delegated reviewer has started.
2. Inspect `fix` and submit a [plan action](team.md#share-a-model-budget)
   as the owner. Use the claim epoch, the absolute canonical path to
   `$state/draft/fix`, and the **proposed fix digest** from the event.
   The lead sends `approve` for the revision returned by the board.
3. Repeat the original `work run`. Before approval it returns the pending
   work unchanged. Once approved, it records `team_approved` with the plan
   revision, verifies the candidate and requests a delegated model review.
   A changed claim, mismatched plan or lost approval blocks further stages.
   Keep the same work directory and finish within the original time limits.
4. Use the **reviewed work digest** for `work accept`. Use the resulting
   **accepted fix digest** at `fix.digest` for the board's [peer review
   and completion](team.md#require-independent-review). The delegated
   model verdict cannot substitute for the assigned peer's decision.

If the proposal is abandoned before testing, `work discard` accepts the
current **work digest** at `proposed` or `team_approved` while the fix is
still pending. Discard does not refund the model reservation or send a
board command. The lead can [settle](team.md#limit-team-verifications)
a reserved slot with the cleaned child digest. A release blocks future
stages. It cannot stop work already in flight. If an acceptance already
committed in the child, repeat the original acceptance to recover its
parent receipt.

### Wait for approval in one process

For a task with `models.route` set to `recorded`, you can automate step 3.
After `work run` reaches `proposed`, run the following command in a
foreground process. Send the plan and lead approval from another terminal.

```sh
kaji work supervise "$state" "$authorization"
```

The process checks the board once per second. While waiting it prints
the original work deadline in Unix seconds to stderr. It leaves the
work and board journals available to other processes. Restarting the
supervisor does not extend the 15-minute authorization.

When the lead approves the matching plan, the normal work runner rechecks
the claim, fix, source and deadline before running the isolated tests
and delegated review. Read the JSON result on stdout as you would for
`work run`. Acceptance and board completion still require separate
decisions. A released claim or a changed proposal blocks verification.

While waiting, Ctrl-C exits with code 130 and SIGTERM exits with code
143. Either leaves the proposal pending. Run `work supervise` again with
the same arguments to check for approval, including an approval sent
while the process was down. Once verification starts, let it finish.
For an interrupted test, follow [recovery instructions](#run-and-recover)
before trying again.

This command watches one existing team proposal. It cannot start a new
investigation, grant approval, accept a patch or run a live model.
The [session daemon](daemon.md) runs independently.

### Watch several proposals on one board

Use `supervise-board` when the lead might approve the second proposal
before the first. Start with distinct recorded tasks on the same board.
Plan each with `--await-approval` and run each through `proposed`. Pass
each work directory followed by its original authorization.

```sh
kaji work supervise-board "$board" \
  "$parser_state" "$parser_authorization" \
  "$tests_state" "$tests_authorization"
```

The foreground process checks the entire list before starting work.
It refuses another board supervisor while the first holds
`supervisor.lock` in the private board directory. Leave this file in
place. Dropping the supervisor releases its lock even if a child still
holds a copy of the descriptor. After an abrupt exit, the kernel releases
the lock when the last copy closes. Other terminals can still submit plans,
approve work and read the journals.

The supervisor checks once per second while waiting. It skips pending
entries and runs one approved verification and review at a time. Other
deadlines keep counting down during that run. Each result is one JSON
line on stdout. The zero-based `index` refers to the original input order.

| Status | What to do |
| --- | --- |
| `reviewed` | Read `work show` and check the verdict against the returned `digest`. Acceptance and completion are separate decisions. |
| `blocked` | Check `work show`, the claim and the [verification slots](team.md#limit-team-verifications). Follow the recovery steps below before retrying interrupted work. |

A blocked task leaves the others running. The process exits 1 if any
entry was blocked. No slot is refunded automatically. While waiting,
Ctrl-C exits 130 and SIGTERM exits 143. Let an admitted verification
finish. To resume, repeat the same command. Within the original 15-minute
window, an already reviewed proposal with a matching active approval
returns its digest again without another test or model reservation.
Closing the supervisor ends polling. It never picks up unlisted tasks.

### Resume approved work on a timer

Use `wake-board` when the terminal may close before approval. A host timer
starts a fresh process. Kaji checks the listed proposals, runs ready work
one task at a time and exits when only waiting tasks remain. No Kaji
process needs to wait between calls.

Prepare 1 to 16 distinct recorded proposals as [above](#watch-several-proposals-on-one-board).
Save their **original** work authorizations in a private file outside
the checkout, board and work directories. Replace the example paths and
authorization with your own. Use absolute canonical paths without symlinks.

```json
{
  "board": "/home/lee/kaji/board",
  "proposals": [
    {"dir": "/home/lee/kaji/parser", "authorization": "ORIGINAL_AUTHORIZATION"}
  ]
}
```

Keep the file and its parent under your user account. Use mode 0600 for
the file and 0700 for the directory. Kaji rejects hard links, unknown fields
and files over 64 KiB. Keep the list out of shared logs and version control.
Run it once to check the configuration. **This can start approved tests.**

```sh
kaji work wake-board "$HOME/kaji/private/wake.json"
```

The whole list must pass the same registration checks as
`supervise-board`. A running supervisor holds the same lock. Each run
prints the [result lines](#watch-several-proposals-on-one-board) for reviewed
or blocked tasks and skips waiting tasks. Empty output with exit code 0
means no result was ready. A blocked task makes the process exit 1 after
checking the others. Use `work show` to recover a lost result.

For example, on a host with a running systemd user manager, save
`kaji-wake.service` in `~/.config/systemd/user/`. Point `ExecStart` at
the same trusted binary used to prepare the work.

```ini
[Service]
Type=oneshot
ExecStart=%h/.local/bin/kaji work wake-board %h/kaji/private/wake.json
```

Save `kaji-wake.timer` beside it.

```ini
[Timer]
OnActiveSec=5s
OnUnitInactiveSec=30s
AccuracySec=1s
```

Run `systemctl --user daemon-reload` and `systemctl --user start kaji-wake.timer`.
Check `journalctl --user -u kaji-wake.service`. The timer needs a running
user manager, which may stop on logout. Each invocation reads the list
once. Replace the file atomically to change future invocations. Stop the
timer with `systemctl --user stop kaji-wake.timer` when done. Stopping the
timer leaves an admitted verification running.

The original 15-minute deadline still applies. A timer cannot approve a
proposal, accept a fix, complete a task or call a live model. Remove
finished entries to stop receiving their receipts on subsequent runs.

### Watch several boards together

To wait for approvals across projects, prepare one [private wake list](#resume-approved-work-on-a-timer)
per board. Keep every list outside **all** selected checkouts, board
directories and work directories. Stop any overlapping timers first.

```sh
kaji work supervise-boards "$HOME/kaji/private/parser.json" \
  "$HOME/kaji/private/docs.json"
```

The foreground process reads 1 to 16 lists once at startup. Each must
name a distinct board. It checks the registrations and acquires every
board's supervisor lock before running any proposal. If a check fails
or a lock is busy, the command releases the locks it took and exits.

Kaji skips waiting proposals and runs one verification and review at a
time. After a result it checks the next board first. A finished board's
lock is released even if others are still waiting. The original deadlines
keep running throughout. A long verification can delay another board.

Each [result line](#watch-several-proposals-on-one-board) also has a
`board` field with the board ID. Use the pair of `board` and `index`
to find the original proposal. Indices start at zero in each list.
Use Ctrl-C while waiting and restart to change the lists. To recover
after interruption, pass the same lists again and check each journal.
An existing review can return the same digest again.

## Run and recover

```sh
kaji work run "$state" "$authorization"
kaji work show "$state"
```

Repeat the same run command to recover. Keep the original binary, source,
provider configuration and state. The authorization lasts 15 minutes.
The lead and reviewer each receive at most eight requests and an equal
share of the whole request slots remaining after reserving one for the
editor. A minimal plan needs five slots in guest mode or seven in direct
mode. Allow for extra searches and context limits. Usage is recorded
separately per child. A missing usage report does not imply a free request.

The command stops on incomplete evidence, an invalid reply, a passing
baseline, a failing candidate, a changed binding or an uncertain effect.
Review the parent events and the underlying `lead`, `draft`, `draft/fix`
and `reviewer` journals. Never remove or replace a child to force a retry.
An interrupted request without a settled response requires reconciliation
with the provider. An interrupted test with no result cannot resume
automatically. A committed failing baseline can resume without running
that test again. A completed task reopens without another model request.

## Check work usage

`kaji work usage "$state"` reads the parent and its pinned child journals
without a checkout, credentials or a model request. It returns counts for
the lead, editor, reviewer and their sum. A null role has no pinned journal
yet. A missing or different pinned journal fails the read. If the parent
advances during the read, run the command again. Each role reflects its own
committed position. Repeat after the workers stop for a settled view.

`missing_reports` counts reservations without token counts. `outstanding`
counts unresolved attempts, even if some usage arrived. An unconfirmed
edit also counts toward `reconciliation_required` until its outcome is
recorded. Token totals and `reserved_microusd` are decimal strings. The
latter multiplies the observed reservations by the configured request
bound, or gives zero for recorded replies. It does not determine the
invoice or refund the team's whole-plan reservation.

Each role and the total include a [prompt cache breakdown](inspect.md#check-session-usage).
Use the sum of classified tokens across roles when computing a hit rate.
Include the editor's report even after a rejected edit. A recorded reply
without usage contributes no known input. A report lacking cache counters
contributes its full input as unclassified. Use the current reader for new
drafts that contain cache counters.

## Accept or discard

Review the actual diff, test results and reviewer evidence in `work show`.
Use the **reviewed report digest**, distinct from the initial authorization.

```sh
kaji work accept "$state" "$digest"
kaji work patch "$state" > reviewed.patch
```

A negative verdict blocks `work accept`. With either verdict, you can
instead discard the reviewed candidate using the same report digest.

```sh
kaji work discard "$state" "$digest"
```

Discard removes the private candidate tree and keeps the evidence in
the journals. It remains available after the run authorization expires
or your checkout changes. An unexpected file in the tree blocks cleanup.
Preserve your changes separately and restore the private tree before
retrying. If interrupted at `discarding`, repeat the command with the
original digest recorded in that event's `approval`. A pending or completed
discard blocks acceptance and export.

The nested journals remain local operator data. Do not independently
change the child sessions through the standalone commands. A conflicting child decision can invalidate the
parent. Export writes a unified diff to stdout. Kaji leaves the original
checkout untouched and makes no commit or network publication.

## Offline and Rust use

[The CLI tests](../../apps/cli/tests/work.rs) demonstrate a recorded model with
two response lists and one JSON edit string in each supported format. Run them without credentials
with `KAJI_REQUIRE_SANDBOX=1 forge test --no-llvm-fallback --locked -p kaji --features inspect,author --test work`.
[Crash tests](../../packages/kaji-runtime/src/fix/work/tests.rs) interrupt
the process between child and parent commits.

Rust callers can use `kaji_runtime::fix::work` with `fix,guest,deepseek`.
Use `plan` for one edit or `plan_with_mode` with `author::EditMode::Batch`
for several edits in one file. Use `plan_files` for all editable files.
Use `plan_create` for one new file.
Use `plan_for_team` for model funding or `plan_for_team_approval` for
funding and the board approval pause. Both take an `EditScope`. Use
`EditScope::Create` for a team-bound create plan.
Use `approval_status` to observe an existing recorded proposal.
`Ready` tells the caller to try `run`. It grants no permission by itself.
All plans use `run`, `show`, `accept`, `discard` and
`Work::accepted_patch`.
To revoke live requests, supply a fresh process-local cancellation token to
`run_with_revocation` and keep a clone. Tokens do not survive serialization.
