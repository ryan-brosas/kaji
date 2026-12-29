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
1. The graph is fixed. Each dependency names a task on
this board. Completion pins one accepted fix per task. Dependencies
enforce ordering. The operator chooses whether to combine completed changes.

## Browse the board in a terminal

Build the Linux CLI with `forge build --locked --no-llvm-fallback -p kaji --features fix,terminal`.
Use the private directory and the `board` value from `team create` or
`team show`. Replace `BOARD_ID` with that value.

```sh
kaji team view "$board" BOARD_ID
```

This read-only view shows the current revision and a sorted task list.
Use a terminal at least 48 columns wide and 14 rows tall. Long labels end
in `...`. For full identifiers or when using a pipe, use `kaji team show "$board"`.
That JSON contains the private history.

| Key | Action |
| --- | --- |
| Up or Down | Select a task or scroll the current page |
| Enter | Inspect the selected task's owner, pending offer, reviewer, claim epoch and dependencies |
| F2 | See the lead, peers and how many tasks each peer owns |
| F3 | Return to the task list |
| r | Reload the same board and keep the selected task |
| Esc | Return to the task list or quit from the list |
| Ctrl-C | Quit from any page |

The view stays on one snapshot until you refresh. An offer names a peer
who can claim the task. The owner appears only after a successful claim.
Refresh closes the view if the directory holds a different board or the
revision goes backwards. The panel omits message bodies, plan text, file
paths and artifact digests. It cannot send a command or approve work.

## Integrate completed tasks

For two independent changes on the same base with the same test command,
choose the tasks in order and a new directory outside the board, checkout
and parent fixes. Only run this local command against a trusted board.
It reads the fix directories recorded in the two approved plans.

```sh
combined="$parent/combined"
kaji team integrate "$board" BOARD_ID parser docs "$combined"
```

The Rust API is `fix::team::integrate`. It reopens both accepted fixes and
compares each session, proposal and final digest with its completion.
The [ordinary integration checks](fix.md#integrate-two-accepted-patches)
also verify the source and both candidate trees. The new proposal records
the two parents in the requested order. Neither parent approval authorizes
the combined result.

A merge conflict leaves both parents available. Review the conflict and
supply a complete replacement patch against the common base if appropriate.

```sh
kaji team integrate "$board" BOARD_ID parser docs "$combined" --resolve resolved.patch
```

Inspect the new proposal and use the usual fix verification and acceptance
steps. After a lost response, check `kaji fix show "$combined"` for the
ordered receipts before retrying. The board and checkout stay unchanged.
This command does not claim or complete `followup` or route conflicts to
another peer.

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
| `transfer_lead` with `successor` | Current lead | Retires that identity and hands shared decisions to an unused name |
| `assign` with `task`, `peer` | Lead | Offers a blocked or ready task to one eligible peer. Replaces any pending offer |
| `unassign` with `task` | Lead | Withdraws a pending offer, reopening eligibility |
| `claim` with `task` | An eligible peer with no active claim | Takes one ready task, consumes its offer, increments its epoch and spends one team attempt |
| `plan` with `task`, `epoch`, `text`, `fix_dir`, `digest` | Owner | Records a proposed fix from its absolute session directory and the current proposal digest |
| `reject` with `task`, `epoch`, `plan`, `reason` | Lead on submission or assigned reviewer before completion | Clears the current plan and its decisions. The owner may submit a revised plan |
| `approve` with `task`, `epoch`, `plan` | Lead | Rechecks the pending proposal and approves that plan revision |
| `request_review` with `task`, `epoch`, `plan`, `digest` | Owner on a task with a reviewer | Checks the verified and accepted fix against the approved proposal and requests review |
| `review` with `task`, `epoch`, `plan`, `digest` | Assigned reviewer | Approves that exact accepted digest for completion |
| `complete` with `task`, `epoch`, `fix_dir`, `digest` | Owner | Checks the accepted fix and unlocks any tasks whose prerequisites are all complete |
| `release` with `task`, `epoch` | Owner or lead | Clears the claim and plan. Another claim requires a fresh attempt and fix session |
| `message` with `to`, `text` | Any member | Records a message addressed to another member in revision order. A message cannot approve work |
| `processed` with `message` | Direct recipient | Attests to processing the message at that revision |
| `reply` with `message`, `text` | Direct recipient | Returns one answer after processing, addressed to the original sender |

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

## Transfer a local board

If the lead stops, check `team show` for the current lead, board ID,
revision, claims and pending decisions. Upgrade all readers first. As the
trusted local operator, send a [request](#submit-requests) with the current
lead as `actor` and this action.

```json
{"type":"transfer_lead","successor":"sam"}
```

Choose a fresh name. The board rejects current members, former leads and
revoked peers. A peer cannot promote itself or approve its own submission.
An unchanged retry returns the original receipt. After a conflict, read
the board again before deciding whether to transfer.

Start the successor's [inbox](#read-an-inbox-after-restarting) at zero
to recover shared plan and completion receipts from current peers.
Check the full log for earlier decisions, including work by revoked peers.
Task owners, claim epochs, offers, approvals, review assignments, budgets
and active verification slots stay in place. Peers keep their current
offers and plan decisions. No worker starts, stops or changes hands.
Reconcile outstanding jobs before releasing or reassigning their work.

The prior lead loses membership. Its direct mail disappears from current
inbox views. The private board log still contains the original messages.
The successor inherits no private session or peer grant. This local
operation records the operator's decision. Anyone with unrestricted
board access can still act for any current member.

## Assign future work

To offer `followup` to Ada while its dependencies are still in progress,
send this action as the lead with a new request ID and current revision.

```json
{"type":"assign","task":"followup","peer":"ada"}
```

Check `tasks.followup.assignment` for the peer and offer revision. This
restricts the next claim to Ada. The task stays blocked until its inputs
are complete. The assignment spends no attempt, grants no ownership and
does not start work. An independent reviewer cannot take the assignment.

To change the recipient, send another `assign` with a different peer. To
allow open claims again, send `{"type":"unassign","task":"followup"}`.
Only the current offer appears in the recipient's inbox. The board log
retains earlier decisions. Check the current revision before claiming.
A successful claim consumes the offer. Use `release` for a claimed task.
After release, claims are open unless the lead assigns the task again.

## Share a model budget

For a board that will fund [local work sessions](work.md), make this
action the lead's **first** request at revision 1. This example allows
two recorded sessions and no paid requests.

```json
{"type":"limit_models","budget":{"requests":34,"cost_microusd":0}}
```

The ceiling is fixed. Use the new board revision for subsequent claims.
After a peer claims a task and before it submits a patch plan, the operator
can bind a work plan to that claim. Use the combined `inspect,author` build.

```sh
kaji work plan "$state" "$task" --team "$board" parser
kaji work show "$state"
kaji team show "$board"
```

Check `plan.team` for the board, owner, epoch and maximum charge. Check
`remaining_models` on the board. Planning spends nothing. The usual
`work run` authorization reserves both limits before the first child.
One claim can fund one work plan. Each recorded session reserves 17 request
slots at zero cost. Live plans reserve the full configured cost in millionths
of a US dollar and the bounded request count for both readers and one editor.
Validate the price independently before allowing a live plan.

A `reserve_models` receipt records the charge. Only the work runtime can
create it. If another peer wins a race or a reply is lost, inspect the board
and reopen the same work plan. An existing reservation is reused. Insufficient
funds stop the run before any child starts. Release, cancellation, rejection
and unknown usage never refund an admitted plan. The ledger tracks maximum
exposure. Consult provider invoices for actual charges.

The runtime checks the claim before each work stage and before beginning
acceptance. Releasing a claim cannot recall an in-flight request. Wait for
it to settle before reassigning the task. The budget applies only to plans
bound with `--team`. It cannot meter standalone commands or other hosts.
Work runs still require the operator's independent approval for the editor
and isolated tests. A model reservation grants no task completion or publication.
For a proposal that goes through board approval, add [`--await-approval`](work.md#require-board-approval-before-testing)
after the task name. Only this mode waits for a plan decision before
running the approved test command.

## Limit team verifications

To cap approved test pairs independently of claims, add this optional
field to the creation request.

```json
{"verifications": {"total": 5, "concurrent": 2}}
```

Choose a total from 1 to 32 and a concurrent limit from 1 to the total.
Each lead approval spends one credit and reserves a slot for the submitted
plan revision. A retry with the same request ID and body returns the
original receipt. A replacement needs another credit, even within one
claim. Boards without this field keep their original claim limits.

Use `team show` to inspect `verifications.remaining` and
`verifications.active`. A verified review request or completion frees
the slot. Rejection and release leave a reservation active, including
after restart. To close an abandoned reservation, the lead can send the
following action with its original plan revision and current fix digest.

```json
{"type":"settle","plan":4,"digest":"CURRENT_FIX_DIGEST"}
```

The board checks the original fix session and proposal. It requires a
confirmed [stop](job.md#stop-a-local-job), completed discard or acceptance.
A pending stop request is insufficient. Settlement frees capacity without
refunding the credit, accepting a patch or completing a task. A verifier
with unknown status keeps its reservation.

The host starts tests with a separate command. For a work plan using
`--await-approval`, resume the same work authorization after approval.
Only start work covered by an active approval. These limits govern board approvals. They cannot meter
independent host commands, workspace storage or provider spending.

## Require independent review

To require Bob's approval of the tested parser patch before `followup`
can start, change the parser entry **before creating** the board.

```json
{"id":"parser","requires":[],"reviewer":"bob"}
```

The reviewer must be a peer. At least one other peer must be available
to own the task. Bob cannot claim `parser` and can still work on `docs`.
Omitting `reviewer` preserves the original workflow.

1. Ada claims `parser` and submits a plan. The lead approves that revision.
   The operator verifies and accepts the fix. If the test fails, Bob can
   `reject` the plan so Ada can submit a new proposal.
2. Ada sends the following action with the **accepted** digest and actual
   plan revision. The board checks the session, proposal and test evidence
   and changes the status to `awaiting_review`.

   ```json
   {"type":"request_review","task":"parser","epoch":1,"plan":3,"digest":"ACCEPTED_DIGEST"}
   ```

3. The operator [exports the tested patch](#export-review-evidence) and
   shares it privately with Bob. Bob checks the digest against his inbox
   and inspects the evidence.
   To approve, Bob sends the same fields with `"type":"review"`. The status
   becomes `reviewed`. This records Bob's decision. The board cannot verify
   how he reviewed the patch.
4. Ada sends `complete` with the accepted digest. The board reopens the
   session and compares it with the reviewed evidence before unlocking
   dependents. Without Bob's decision the task remains incomplete.

Bob can reject a submitted plan or withdraw his decision with `reject`
until completion. Rejection and release both invalidate pending reviews
and approvals. A revised plan requires fresh decisions, even within the
same claim. Use a new fix session if the old proposal was already tested.

To let the owner check both the test outcome and the peer's decision,
give a trusted client [read-only status for this request](mcp.md#check-one-verified-patch).
Use the board revision from step 2. The plan revision selects an earlier
action and cannot open this grant.

## Export review evidence

During `awaiting_review`, the local operator can prepare a private snapshot.
Use the absolute fix directory from the approved plan. Take the board ID,
task, claim epoch, plan revision, reviewer and accepted digest from the
current assignment and review request.

```sh
kaji team evidence "$board" "$fix" BOARD_ID parser 1 3 bob ACCEPTED_DIGEST
```

Check for success before sharing the JSON. It contains the request identity,
proposal hash, exact accepted patch and two test outcomes. Each outcome
includes the exit code, success, timeout and output truncation flags. The
export omits captured output, command arguments, host directory fields,
messages and other tasks. **The diff itself can contain private data.**
Check it before sharing. If Bob needs more context, inspect the original
test logs locally and release only the necessary excerpts.

The Rust API is `fix::team::review_evidence`. It holds the board writer lock
while checking the assignment and reopening the fix at the supplied path.
A changed journal, stale plan or closed request prevents a fresh export.
Reading the snapshot neither approves the patch nor changes the board.
The operator handles private delivery. SSH and MCP peers receive no new
access. A previous copy can outlive a rejection, so Bob should check his
current inbox before acting.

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
- Use 1–20 peers and 1–16 tasks. Set the team attempt budget between the
  task count and 32. Each board admits up to 128 direct messages and
  64 plan submissions, including revisions. A full inbox still permits
  processing and replying once per message. Plan decisions, verification
  settlement, release and completion retain their own space. Retrying the
  same request returns its original receipt.
- Each board permits 64 assignments including replacements. Withdrawing
  an offer remains possible at that limit. The log holds up to 1,481 actions
  including one model limit, one reservation per claim, one local reviewer
  admission per message, 20 lead transfers and room to replace a revoked
  reviewer on every task.
  Existing boards reopen with their original revisions. Upgrade all readers
  before using new actions or exceeding previous peer or history limits.
- IDs and member names use 1–64 ASCII letters, digits, underscores, dots
  or hyphens. Request files have a 16 KiB limit. Each plan, message or
  rejection reason allows 2,048 UTF-8 bytes. Keep IDs, paths, requests,
  output and journals private.

Rust hosts can use `kaji_runtime::fix::team::{create, send, show}` with
typed `Create` and `Request` inputs. These functions perform synchronous
local I/O. Use a blocking worker from an async host. Update exhaustive
`Action` matches for `Assign`, `Unassign`, `LimitModels`, `ReserveModels`,
`AdmitReview`, `WithdrawMessage`, `Revoke`, `ReplaceReviewer` and `TransferLead`.
Update `Work` literals for `assignment` and `Board` literals for
`remaining_models`. Both fields are omitted from JSON when unset.

## Trace one member

To check which actions the board recorded for Ada without sharing her
messages or patches, run this command as the local operator. Replace
`BOARD_ID` with the value returned at creation.

```sh
kaji team trace "$board" ada BOARD_ID
kaji team trace "$board" ada BOARD_ID --through CURSOR
```

The first command returns the latest 64 actions or fewer, oldest first.
Only actions attributed to Ada appear. A message **to** Ada is absent.
If Ada processes and replies to it on the same page, the events look like
this.

```json
[{"kind":"processed","seq":1},{"kind":"reply","link":1,"seq":2}]
```

Use the returned `through` as `CURSOR` to repeat a page after new actions.
Use `older` instead to read the preceding page. Stop at `null`. Each
position belongs to one board and member. Kaji replays the whole board
and checks current membership on each call. A revoked peer's saved
position no longer works. Reading never acknowledges mail.

The version 1 `team_trace` result contains an `events` array. Sequence
numbers and task aliases start at one on each page. A `link` points to
the previous event for the same message or plan on that page. A withdrawn
message can still appear as a historical action. The trace omits names,
paths, content, global revisions, budgets and artifact IDs. The `blake3`
checksum covers only the compact JSON array as emitted. It cannot
authenticate a sender or a saved file.

Review activity patterns before sharing. The local operator can choose
any current member, including the lead. For a reader restricted to a
single peer, use the [trace-only server](mcp.md#read-only-action-history).
The Rust entry point for local operators is `fix::team::trace`.

## Read an inbox after restarting

Run `kaji team inbox DIR MEMBER BOARD_ID 0` for the first read. The
operator sees that member's direct messages. The lead also receives plan
submissions and completions. The assigned reviewer receives review
requests for the current plan and claim epoch. The peer who submitted a plan receives the lead's and reviewer's
decisions even if another peer later claims the task.

Reading the inbox never marks a direct message as processed. For example,
after handling message revision 7, submit `{"type":"processed","message":7}`.
An optional answer uses `{"type":"reply","message":7,"text":"Reproduced"}`.
Each action takes a separate request ID and the current board revision.
The sender sees both receipts in order. Only the original recipient may
submit them, once each. On a lost acknowledgement, retry the identical
request. To follow up on a reply, send a fresh direct message.

A local operator can [bind one message to a reviewer](review.md#review-one-inbox-message)
or [watch for the next message from a specific sender](review.md#watch-for-one-future-message).
The internal `admit_review` row in `team show` names the message revision
and review session. It is absent from peer inboxes. `team send` rejects
this action. The recipient still owns the processing and reply decisions.
Keep a current reader for boards using these admissions.

After an interruption, run `kaji team deliveries DIR MEMBER BOARD_ID` on
the host. Rust callers can use `Board::deliveries`. Both return the
recipient's visible direct messages in the order they arrived. For example,
this review reserved message 7 before message 10 arrived.

```json
[
  {"message":7,"status":"admitted","revision":9,"session":"123"},
  {"message":10,"status":"stored","revision":10}
]
```

| Latest board status | How to proceed |
|---|---|
| `stored` | Read the inbox. The board has no review admission or acknowledgment for this message. |
| `admitted` | Match `session` against `view.session` from `kaji review show DIR` in the original review directory. Check the private outcome before retrying. |
| `processed` | The recipient acknowledged the message. A reply is optional. |
| `replied` | The board recorded the reply. Send a new message for follow-up. |

`revision` identifies the receipt for that status. A review session ID
stays visible after acknowledgment. A private report alone leaves the
board at `admitted`. Keep these IDs on the host. This read returns no
message text, reply text or report and never advances the inbox cursor.

These receipts record the recipient's statements. They never verify an
external action, start a model turn, approve a plan or complete a task.
After using these actions, keep a runtime that understands them for replay.

Each delivery revision marks one message's status. For the inbox cursor,
save the board ID and revision from `team inbox` after processing its entries.
Pass that revision as the last argument on the next read. An old cursor
replays receipts that are still visible. Deduplicate by board and request ID if a client
could stop between processing an entry and saving its cursor. A cursor
from another board is rejected. This filtered view is for navigation.
All local commands share one operator trust boundary.

After approval you can use [a detached job](job.md) instead of foreground
verification. The job ID is the fix session. Collecting a patch requires
the same explicit acceptance and submitting the matching completion still
requires the current task epoch.

## Render a member's context

Use the local board ID returned by `create` and a current member name.

```sh
kaji team context "$dir" ada "$board"
kaji team context "$dir" ada "$board" --search "test failed"
```

The Rust call is `kaji_runtime::fix::team::context(dir, member, board, search)`.
The version 1 object contains the member's unfinished assignments, offers
and review duties, with status, epoch and current plan revision where present.
It omits the global revision, unrelated tasks, plan text and fix paths.
Activity elsewhere on the board leaves the rendered bytes unchanged.

`messages` contains up to eight recent direct messages and replies in
revision order, including processed history. Each carries its sender,
revision, text and original message revision (`reply_to`, null for a
direct message). The optional case-sensitive literal filters text after
checking visibility. Use 1–2,048 UTF-8 bytes with some non-whitespace.
Only tabs and newlines are allowed as control characters. The compact JSON
object fits in 8 KiB including escaping. `omitted` counts older matching
messages excluded by either limit. Use the inbox to page through receipts.
Reading leaves the board unchanged. Treat messages as untrusted input.
The operator decides what to share with a model.

## Withdraw a message or revoke a peer

Use these action bodies inside ordinary `team send` requests.

- A sender can withdraw a direct message with
  `{"type":"withdraw_message","message":7}` before processing or review
  admission. This hides it from subsequent reads and prevents processing,
  replies and new review admissions. The message still counts toward 128.
- The lead can permanently remove a peer with `{"type":"revoke","peer":"bob"}`.
  Future peer access fails. Inboxes, context and searches omit that author's
  entries. Pending offers to Bob lapse. Unfinished claims owned by Bob or
  needing his review are released. Completed work remains valid. Attempts
  and model reservations stay spent. Settle outstanding verification slots
  separately after confirming the outcome.
- Before anyone can claim work with a revoked reviewer, the lead must choose
  a current peer with `{"type":"replace_reviewer","task":"build","peer":"eve"}`.
  The replacement must differ from any pending assignee. The next claim
  starts a new epoch and needs a new plan. Check remaining attempts and
  independent reviewers before revoking a peer. Membership cannot grow,
  so a board can run out of eligible owners or reviewers.

These actions preserve the local operator's full `team show` history.
They cannot recall copies, cancel work already running, erase committed
reports or disable an SSH credential. Manage host access separately.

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
team attempts. A pending offer adds `assigned_to_me` without naming the
recipient to other peers. Check `mine` for ownership. Owners also see their claim epoch
and the revision of a plan in their assigned root. A task with a required
review shows `review_required: true`. Only the assigned reviewer sees
`reviewer: true` and can read the current plan revision, epoch and tested
digest across roots. The view omits plan text, reports, paths and session
IDs. Inbox pages contain up to 64 entries including direct messages, processing receipts, replies, decisions for the
current claim and root, current assignments and outstanding review requests.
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

Use `claim`, `release`, `message`, `withdraw_message`, `processed` and `reply`
as above. For `plan` and `complete`,
replace `fix_dir` with a single label such as `"fix": "parser-1"`. The
operator provides the relevant digest and prepares the session directly
under the bound root. A label follows the ID rules and cannot start with
a dot. For `request_review`, `review` and `reject`, use the fields above
without a label or path. Lead approval, test execution and fix acceptance
remain separate host actions. The peer receives an acknowledgement with
the request ID and committed revision. The full evidence stays on the host.

Each call exchanges one JSON request through EOF within 30 seconds. The
`kaji-team/1` envelope checks the runtime, OS, architecture, board and member.
The body has `op` set to `view`, `inbox` with `after`, or `send` with the
request fields. Limits are 16 KiB for the body, 20 KiB for the envelope
and 512 KiB for the reply containing `request` and `result`. Failure can
mean a lost acknowledgement. Retry only the unchanged request on the same
profile. IDs are scoped to one peer and board. An old acknowledgement
confirms the original revision. Check the current view before continuing.

[Protocol tests](../../apps/cli/tests/peer.rs) exercise local processes and real fix
journals offline. Verify SSH identity restrictions and host pinning on the
intended host before granting access.
