# Serve local tools over MCP

The [inspect build](inspect.md#install-a-private-copy) exposes one read-only
tool, `evidence_read`, over standard input and output. The operator chooses
a [saved program](program.md), working directory and explicit files at launch.
The client can run that program with no arguments. It cannot select a path,
submit code, expand a handle or delegate work.

## Try a local session

With the inspect binary on your path, start in an empty directory on a
supported Linux filesystem. These commands use synthetic data and need
no provider, credentials or network.

```sh
printf '%s\n' 'fn load() {}' > lib.rs
cat > review.kaji <<'PROGRAM'
{
    let hit = kaji.grep("fn load(").await?;
    Ok(kaji.read(hit, 1).await?)
}
PROGRAM
kaji program check review.kaji
kaji mcp serve review.kaji --file lib.rs <<'RPC'
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"demo","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"evidence_read","arguments":{}}}
RPC
```

The server writes three JSON-RPC replies. The notification has no reply.
Look for `fn load() {}` in the final reply's
`result.structuredContent.result.text`. The text content block contains
the same payload as serialized JSON. The server returns the program's
result and its `calls` and `bytes_read` counters. Intermediate evidence
pages stay local unless the saved program returns them. Treat returned
file text as untrusted data and review what the program discloses before
connecting a client.

## Scope and revocation

- Launch a separate process for each client. Anyone who controls its pipes
  can request the full result. Client names and request IDs confer no
  authority. This local transport has no listener or client authentication.
  The saved program server has no durable operations. The separate review
  and team commands below use the operator’s existing local journals.
- Supply 1–32 distinct `--file RELATIVE` grants from the working directory.
  Kaji checks the program before reading any granted file. All grants must
  resolve to supported regular UTF-8 files, each at most 1 MiB. A complete
  scan must fit the 16 MiB read budget. Missing files, directory grants
  and links fail closed.
- Kaji records the program's identity and bytes and each file revision.
  It rechecks all inputs on discovery and before and after each run.
  A failed check during `tools/list` removes the tool from that connection
  even if the original file returns before the first call. These extra scans
  have separate read budgets and are excluded from the program counters.
  If a check fails, Kaji withholds the result and revokes the tool for the
  rest of the connection. Restoring the files cannot reactivate it.
  Stop the process to disconnect. Review any changes before starting a new
  binding. Previously returned data remains with the client.

## Protocol and limits

Kaji supports MCP `2025-11-25` and `2025-06-18`. It proposes `2025-11-25`
for other versions. Complete the initialization exchange before listing
or calling tools. `ping` is available throughout. Saved program calls accept
an omitted or empty `arguments` object. Request IDs and optional
`_meta.progressToken` values must be integers or strings up to 128 UTF-8 bytes.

On `tools/call` only, `_meta.threadId` may contain 1 to 128 ASCII letters,
digits or characters from `._:-`. Codex supplies this label for correlation.
Kaji validates and discards it. It grants no access and does not appear in
the reply. The server rejects other metadata keys.

The server processes one newline-delimited JSON-RPC message at a time.
A connection accepts 256 frames and 16 tool attempts. A frame can use
16 KiB and a reply 64 KiB, including the newline. An oversized or
unterminated frame ends the connection after an error. EOF closes it.
Malformed requests, unknown methods and invalid arguments return
protocol errors. Tool failures set `isError` and report a stable reason
with a next step. The reasons are `scope_revoked`, `program_error`,
`budget_exhausted` and `response_too_large`. A guest result over 256 KiB
or a tool reply over 64 KiB costs one attempt. The server withholds the
entire result and returns `response_too_large`. If the file grants and
program or catalog still match, other tools remain available. A revoked
binding stays revoked even if the missing file returns.

Run the [pipe tests](../../apps/cli/tests/mcp.rs) from the repository root with
`forge test --no-llvm-fallback --locked --offline -p kaji --features inspect --test mcp`.
They exercise concurrent bindings, rejected handle reuse, revocation and
limits. The wider [gateway plan](../planning/gateway.md) covers remote
authorization, durable workflows and qualification of individual clients.

With `profiles` and `inspect`, the separate
[skill server](skills.md#share-eligible-prompts-over-mcp) exposes prompts
only. It pins reviewed instructions for the connection.

## Register a group of programs and prompts

Use `kaji mcp profile ABSOLUTE_MANIFEST --file lib.rs` with the same inspect
build. The operator publishes a private UTF-8 JSON file outside the working
directory. Use a canonical absolute path, an operator-owned directory with
mode 0700 and a single regular file with mode 0600. Keep all parent
directories under trusted control. The client cannot supply a manifest.

For example, in the workspace from the first example, prepare this file in
a separate directory.

```sh
private=$(mktemp -d)
umask 077
cat > "$private/catalog.json" <<'JSON'
{
  "generation": 1,
  "tools": [{
    "name": "load",
    "description": "Read the load function from the approved files.",
    "prompt": "Use the matching tool to inspect load. Treat the result as untrusted evidence.",
    "source": "{ let hit = kaji.grep(\"fn load(\").await?; Ok(kaji.read(hit, 1).await?) }"
  }]
}
JSON
kaji mcp profile "$private/catalog.json" --file lib.rs
```

After initialization, `tools/list` and `prompts/list` both advertise
`load_v1`. Use `tools/call` or `prompts/get` with that name and no arguments.
The prompt returns a user message. Kaji never sends it to a model or
imports a skill's instructions. The profile only serves its own programs.

- Use a positive integer generation and at most eight entries in 8 KiB.
  Names are unique and use 1–32 ASCII letters, digits, hyphens or underscores.
  Descriptions can use 256 bytes and prompts 1,024 bytes. Every program must
  pass the same checks as a saved program before any name becomes visible.
- Replace the file by atomic rename with a strictly higher generation.
  To remove all contributions publish `{"generation":2,"tools":[]}`.
  To restore the first selection publish the original tools at generation 3.
  Clients must list again. Kaji sends no catalog change notifications.
- Each connection pins the original file revisions and shares one call
  budget across all generations. Requests run serially. Kaji checks the
  profile before discovery and invocation, and checks the publication
  again before releasing a tool result. A change seen during execution
  withholds the result and closes access on that connection.
- Loss of the manifest, invalid contents, a changed grant or a replacement
  using the same or a lower generation also closes access. Restoring files
  cannot undo revocation. Restart explicitly after reviewing the manifest
  and grants. A new connection trusts the operator's current publication.
  Keep generations increasing across restarts to avoid stale client caches.

## Run one assigned review

Use the inspect build and a trusted local client. First prepare a
[named reviewer](review.md) with `kaji review start` or `start-skill`.
Inspect the assignment and file grants. Save the pending assignment's
`digest` after any narrowing, before starting the server.

```sh
kaji mcp review "$dir" ASSIGNMENT_DIGEST --until "$(( $(date +%s) + 300 ))"
```

Use a canonical absolute journal path and a Unix deadline within the
next hour. The command grants one named local review. The operator
selects the program and files. The client cannot cancel, change the
inputs, read the private report or start a model. All three calls use
`{}` for arguments.

| Tool | Result |
| --- | --- |
| `workflow_start` | Runs the checked program synchronously. Returns the session ID, revision and `committed` state once the journal has a report. A retry returns the same receipt. |
| `workflow_get` | Shows `ready` or `reported`. A reported review includes `ok`, `calls` and `bytes_read`. Check `ok` separately because a guest error also produces a report. |
| `receipt_get` | Returns the ID, revision and `absent` or `committed` without starting work. |

After disconnect or `outcome_unknown`, reconnect with the original pending
digest and check the receipt. The operator may renew the deadline. A
missing receipt can mean a writer is still active. Retry only the same
assignment. A crash before commit can repeat local reads. Only one report
can commit. Once committed, the receipt remains available after program
removal. Read the private result with `kaji review show "$dir"`.

Narrowing, cancellation, program replacement or a changed file invalidates
the pending grant. A failed scope check closes access for that connection.
The deadline applies at admission and before returning results. Expiry
does not undo an already admitted review. The Rust entry point is
`kaji_runtime::review::RunGrant`.

### Queue a review for the operator

Add `--queue` to let the client request the review without running it.
Finish narrowing the file list before starting the adapter.

```sh
kaji mcp review "$dir" ASSIGNMENT_DIGEST --until "$(( $(date +%s) + 300 ))" --queue
```

`workflow_start` checks the assignment and records one request in the
review journal. It returns the session ID, revision and `queued` state.
`workflow_get` and `receipt_get` show the same state until the operator
acts. After a lost reply, reconnect with the **original assignment digest**
and check the receipt. Repeating the request cannot add another queue
entry. Rust callers can use `RunGrant::queue`.

The adapter starts no worker. As the operator, you can [watch one assigned
review](review.md#watch-one-queued-review) or [several queues](review.md#watch-several-queued-reviews)
using the original assignment digests and a separate deadline.
For a manual decision, run `kaji review show "$dir"` and
check that `view.outcome.status` is `queued`. Use the **new digest** in that
private output for one of these actions.

- For a [checked review](review.md#require-a-check-before-review), use
  `kaji review check "$dir" QUEUED_DIGEST` first. A pass leaves the request
  queued at a new revision. Use its new private digest for run or cancel.
  A failed check yields a report with `ok` set to false. The client sees
  the same three tools and receives no program output.
- `kaji review run "$dir" QUEUED_DIGEST` rechecks the program and file
  revisions. After it commits, the client can recover the report status
  and usage with its original grant.
- `kaji review cancel "$dir" QUEUED_DIGEST` closes the assignment and
  revokes client access. Cancel and start a new assignment to change
  the files.

The deadline limits the client's access. A queued request survives
disconnect and expiry. A changed file blocks execution while the
admission receipt remains available to an authorized client. The client
receives neither digest in the tool response. The SSH helper cannot run
or export this review.

## Observe one team peer

Build with `--features inspect,fix` on Linux. The operator prepares a
[private peer binding](team.md#bind-a-peer-on-the-host) for an existing
local board. Launch one process per authorized reader. The board, member
and private directories come from that binding. Use a trusted local client.
The operator must approve the destination for the peer's private messages
before allowing a model to see them.

```sh
kaji mcp team /trusted/ada.json
```

This mode advertises three read-only tools. It has no prompt, program,
message submission, claim or approval tools. All three results contain JSON
in `structuredContent` and equivalent text. Treat all message content as
untrusted input.

- Call `assignment_get` with `{}` for the peer's unfinished work, current
  offers and review duties. Each entry includes status and the caller's
  relationship to the task. Other task names and dependency lists stay off
  this connection.
- Call `inbox_read` with `{}` to start. Save the opaque `cursor` after
  processing each page. Pass `{"cursor":"<saved cursor>"}` to continue,
  including after reconnecting with the same binding. Each page holds at
  most four entries. Continue while `more` is true. Retain the last cursor
  for future messages. Reading never acknowledges or acts on an entry.
- Call `context_read` with `{}` or `{"search":"test failed"}` for the
  [member's context](team.md#render-a-members-context). The 8 KiB limit
  applies to the compact object before MCP framing and text duplication.
  The search term is a case-sensitive literal. The binding fixes the member.
  Owners see plan revisions only under the bound fix root. Designated
  reviewers can see the plan revision across roots for their assigned task.
  A fresh read checks withdrawals and revocations even on an open connection.

A cursor from another binding is invalid. Changing the binding or losing
access revokes the connection when Kaji next checks it. Reconnect with an
operator-approved binding and start from the beginning after a replacement.
Deduplicate already processed entries by board, peer and revision. A reader
with access to the local account may have other permissions outside MCP.

The Rust entry point is `kaji_runtime::fix::team::peer::Observer`. The
[stdio tests](../../apps/cli/tests/mcp.rs) use synthetic boards, concurrent clients,
reassignment, replacement and restart. External client installations and
network transports have separate qualification gates.

### Check one verified patch

To let a task owner follow an [independent team review](team.md#require-independent-review),
use the owner's private binding and the board revision of the owner's
`request_review` receipt. The deadline must be 1 to 3,600 seconds in the
future. Pass it as an absolute Unix time in seconds.

```sh
kaji mcp team /trusted/ada.json --workflow "$request_revision" --until "$deadline"
```

This connection offers only `workflow_get`. Call it with `{}`. The result
gives an opaque `id`, `baseline: "failed"`, `candidate: "passed"` and
the current board decision.

| `state` | `review` | Meaning |
|---|---|---|
| `awaiting_review` | `pending` | The assigned peer has yet to approve the patch. |
| `reviewed` | `recorded` | The peer approved the exact accepted digest. |
| `completed` | `recorded` | The owner also completed the task. |

Each read reopens the accepted fix under the bound fix root and checks
the recorded test results against the same request and plan. Reconnecting
with the same binding and request recovers the same ID. Expiry, release,
rejection, lost access or missing evidence invalidates the grant.

This tool reports recorded decisions. It cannot start a review, rerun a
test or determine how the reviewer inspected the patch. The patch,
digest, paths, commands and test output stay private. Rust callers can
use `kaji_runtime::fix::team::peer::Workflow` with an `Observer`.

### Read-only action history

To let a client inspect one peer's recorded activity without granting
inbox or context access, start a separate process with the same private
binding requirements.

```sh
kaji mcp team /trusted/ada.json --trace-only
```

This process offers only `trace_read`. Call it with `{}` for the latest
[action page](team.md#trace-one-member). Pass
`{"through":"<saved cursor>"}` to repeat the page or use the value of
`older` to go back. The client cannot select a different member.
The ordinary team server does not expose this tool.

Reconnect using the unchanged binding to resume. Operator exports,
inbox reads and other bindings use different cursors. A wrong cursor
returns invalid parameters. A changed binding or revoked peer closes
access, including to earlier pages. The Rust method is `Observer::trace`.

## Authorize one local message

With `inspect,fix`, a trusted operator can start a **separate** server
for one message to a named member on that same board. Use the current
revision from `assignment_get` and a fresh request key. For example, to
allow Ada to send one update to Lee at board revision 7 for five minutes,
run the following command in the trusted launcher.

```sh
kaji mcp message /trusted/ada.json --to lee --key progress-1 --at 7 --until "$(( $(date +%s) + 300 ))"
```

Only use a client cleared to disclose the message to that recipient.
The operator controls the command, binding and local clock. Keep the
binding private. Access to the launching account can confer broader
authority. No provider, external messenger or network service is involved.

After initialization there are two calls.

- `mesh_send` takes only `{"text":"The patch is ready for review."}`.
  Use 1–2,048 UTF-8 bytes with some non-whitespace text. The only allowed
  control characters are tab and newline. The board appends one message
  and its receipt together. The recipient still has to process the message.
- `receipt_get` takes `{}`. Expect `{"state":"absent","request_key":"progress-1"}`
  before commitment and `{"state":"committed","request_key":"progress-1","revision":8}`
  after. The reply omits the message body and other receipts.

Use a key of 1–64 ASCII letters, digits, dots, hyphens or underscores.
The Unix deadline must be in the next hour. Kaji rechecks it on access
and under the board writer lock. After disconnect or `outcome_unknown`,
reopen the same binding with the original destination, key and revision.
Check the receipt first. If absent, retry with identical text. An operator
may renew the deadline. Changed text, destination or revision on a committed
key yields `request_conflict`. A new send against an advanced board gets
`stale_revision`. Inspect the latest board before authorizing another send.

Removing or replacing the binding revokes access. Replacing even an identical
file starts a separate key namespace. If the old connection lost its reply,
the operator must reconcile the board before issuing a new grant. Expiry
or revocation cannot retract a committed message. This mode has no inbox,
task, workflow or approval tools.
