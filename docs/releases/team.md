# Coordinate local fixes on a team board

Use the Linux `fix` feature and the [local fix workflow](fix.md). One
trusted operator chooses a lead, names peers and submits their commands.
Actor names record attribution. Anyone with access to the private board
can act for any member and see its entire history, including messages.

The board records coordination decisions. The operator starts each fix,
authorizes [foreground or detached verification](job.md) and accepts or
discards it separately. Claims never expire on a timer. Completing a task
leaves the source branch unchanged.

## Create a board

Choose a private directory outside the checkout. Save this graph as
`team.json`. Both tasks must complete before the final task can be claimed.

```json
{
  "id": "init",
  "lead": "lee",
  "peers": ["ada", "bob"],
  "attempts": 5,
  "tasks": [
    {"id": "parser", "requires": []},
    {"id": "docs", "requires": []},
    {"id": "followup", "requires": ["parser", "docs"]}
  ]
}
```

```sh
parent=$(mktemp -d)
board="$parent/board"
kaji team create "$board" team.json
kaji team show "$board"
```

Copy the returned `board` string exactly. A new board starts at revision
1. The graph and membership are fixed. Each dependency names a task on
this board. Completion pins one accepted fix per task. Dependencies
enforce ordering. They do not merge patches into another task's checkout.

## Submit requests

Put one request in a file. In this example replace `BOARD_ID` with the
returned string and save the file as `claim.json`.

```json
{
  "id": "claim-parser",
  "board": "BOARD_ID",
  "expected": 1,
  "actor": "ada",
  "action": {"type": "claim", "task": "parser"}
}
```

```sh
kaji team send "$board" claim.json
kaji team show "$board"
```

Each new request needs a fresh `id` and the latest `expected` board
revision. A successful send returns a receipt and advances the board by
one revision. The first claim sets `tasks.parser.epoch` to 1. Check the
current epoch after a release or reassignment.

| Action and fields | Who can send it | Effect |
| --- | --- | --- |
| `claim` with `task` | A peer with no active claim | Takes one ready task, increments its epoch and spends one team attempt |
| `plan` with `task`, `epoch`, `text`, `fix_dir`, `digest` | Owner | Records a proposed fix from its absolute session directory and the current proposal digest |
| `reject` with `task`, `epoch`, `plan`, `reason` | Lead | Returns the task to claimed. The owner may submit a revised plan |
| `approve` with `task`, `epoch`, `plan` | Lead | Rechecks the pending proposal and approves that plan revision |
| `complete` with `task`, `epoch`, `fix_dir`, `digest` | Owner | Checks the accepted fix and unlocks any tasks whose prerequisites are all complete |
| `release` with `task`, `epoch` | Owner or lead | Clears the claim and plan. Another claim requires a fresh attempt and fix session |
| `message` with `to`, `text` | Any member | Records a message addressed to another member in revision order. A message cannot approve work |

For a plan, first run `kaji fix propose` in a separate fix directory
and inspect its patch, base and command. Use the proposal digest in the
request. The receipt records the fix session, digest and hash of the
full proposal. In an approval or rejection, `plan` is the submitted
plan's numeric revision from `tasks.parser.plan.revision`. A rejected
plan can reuse a still-pending proposal within the same claim.

After approval, use the separate `fix verify` and `fix accept` commands.
Use the **accepted** digest in `complete`. Kaji requires a failing
baseline and a passing candidate from that same proposal. The completion
receipt records the accepted digest. Releasing a claim does not stop
an external process or refund its attempt. Confirm any outstanding work
has stopped before reassigning it.

## Recovery and limits

- On a lost reply, resend the original request unchanged, including
  `expected`. The same ID and payload recover the original receipt.
  Repeating creation returns the original revision-one view. Use `show`
  for current state. A competing writer can return busy. After a conflict,
  inspect the log before choosing a new command.
- Read `log` in revision order. For example, a lead can save the last
  processed revision and inspect later receipts containing `completion`.
  Reopening the board uses recorded evidence without rerunning tests or
  reopening the original fix directories. Retain each fix directory for
  detailed evidence and patch export.
- Use 1–8 peers and 1–16 tasks. Set the team attempt budget between the
  task count and 32. A board holds up to 128 successful sends, including
  messages. Exhausted limits require manual review. Earlier receipts
  remain available.
- IDs and member names use 1–64 ASCII letters, digits, underscores, dots
  or hyphens. Request files have a 16 KiB limit. Each plan, message or
  rejection reason allows 2,048 UTF-8 bytes. Keep IDs, paths, requests,
  output and journals private.

Rust hosts can use `kaji_runtime::fix::team::{create, send, show}` with
typed `Create` and `Request` inputs. These functions perform synchronous
local I/O. Use a blocking worker from an async host.

## Read an inbox after restarting

Run `kaji team inbox DIR MEMBER BOARD_ID 0` for the first read. The
operator sees that member's direct messages. The lead also receives plan
submissions and completions. The peer who submitted a plan receives its
approval or rejection even if another peer later claims the task.

Save the returned board ID and revision after processing the entries.
Pass that revision as the last argument on the next read. An old cursor
replays the same receipts. Deduplicate by board and request ID if a client
could stop between processing an entry and saving its cursor. A cursor
from another board is rejected. This filtered view is for navigation.
All members still share one operator trust boundary.

After approval you can use [a detached job](job.md) instead of foreground
verification. The job ID is the fix session. Collecting a patch requires
the same explicit acceptance and submitting the matching completion still
requires the current task epoch.
