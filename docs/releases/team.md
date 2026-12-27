# Coordinate fixes on a team board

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
All local commands share one operator trust boundary.

After approval you can use [a detached job](job.md) instead of foreground
verification. The job ID is the fix session. Collecting a patch requires
the same explicit acceptance and submitting the matching completion still
requires the current task epoch.

## Connect independent peers over SSH

Use the Linux build with `--features fix,remote` at both ends. The host
retains the only writable board. Each authenticated SSH identity gets one
fixed peer, one board incarnation and one directory of operator-prepared
fix sessions. Keep the lead and the unrestricted local commands on the
host. A peer needs no shell access, local board copy or checkout.

### Bind a peer on the host

As the operator, assign a dedicated unprivileged team account. Restrict
each SSH credential to its own forced command. For Ada, use
`/usr/local/bin/kaji team peer-helper /srv/team/bindings/ada.json`.
Disable forwarding, PTYs, user startup hooks and user-controlled environment
settings. Keep the binary, command, parent directories, bindings, board and
sessions under operator control. Never derive a binding path from a client
command. The SSH server authenticates the credential and chooses the
binding. Giving peers direct filesystem access would bypass this boundary.

Create a private binding file like this one. Substitute the board ID returned
by `team create`. Only a member of `peers` can be bound.

```json
{
  "dir": "/srv/team/board",
  "board": "BOARD_ID",
  "member": "ada",
  "fix_root": "/srv/team/fixes/ada"
}
```

Use absolute canonical paths without symlinks. The account must own the file
(mode 0600, one link, at most 8 KiB), its parent, the board and the existing
fix root (directories mode 0700). Keep the binding outside the board and
fix roots. Give every peer a separate, disjoint root. To revoke access,
disable the credential and remove the binding. Every invocation reopens it.
Stop outstanding invocations before rotating credentials or reassigning
work. Revocation leaves recorded work intact.

### Read and submit work

Prepare the client's private `known_hosts`, `identity` and profile files
as described in the [SSH guide](remote.md). Use the approved endpoint,
account, host architecture, optional port, peer name and board ID in
`/trusted/ada/PROFILE.json`.

```json
{
  "host": "team.example.invalid",
  "account": "team",
  "arch": "x86_64",
  "member": "ada",
  "board": "BOARD_ID"
}
```

```sh
kaji remote team view /trusted/ada/PROFILE.json
kaji remote team inbox /trusted/ada/PROFILE.json 0
```

The view shows task names, dependencies, status, the lead and remaining
team attempts. Check `mine` for ownership. Owners also see their claim epoch
and the revision of a plan in their assigned root. Inbox pages contain up
to 64 direct messages and lead decisions for the current claim and root.
Save `through` with the board and member after processing each page. Pass
that cursor to the next read, continuing while `more` is true. Deduplicate
entries by revision. Treat text from others as untrusted.

Save a request like the following as `take.json`, using the latest view's
revision for `expected`.

```json
{
  "id": "take-parser",
  "expected": 1,
  "action": {"type": "claim", "task": "parser"}
}
```

```sh
kaji remote team send /trusted/ada/PROFILE.json take.json
```

Use `claim`, `release` and `message` as above. For `plan` and `complete`,
replace `fix_dir` with a single label such as `"fix": "parser-1"`. The
operator provides the relevant digest and prepares the session directly
under the bound root. A label follows the ID rules and cannot start with
a dot. Approval, rejection, test execution and acceptance remain separate
host actions. The peer receives an acknowledgement with the request ID
and committed revision. The full evidence stays on the host.

Each call exchanges one JSON request through EOF within 30 seconds. The
`kaji-team/1` envelope checks the runtime, OS, architecture, board and member.
The body has `op` set to `view`, `inbox` with `after`, or `send` with the
request fields. Limits are 16 KiB for the body, 20 KiB for the envelope
and 512 KiB for the reply containing `request` and `result`. Failure can
mean a lost acknowledgement. Retry only the unchanged request on the same
profile. IDs are scoped to one peer and board. An old acknowledgement
confirms the original revision. Check the current view before continuing.

[Protocol tests](../../tests/peer.rs) exercise local processes and real fix
journals offline. Verify SSH identity restrictions and host pinning on the
intended host before granting access.
