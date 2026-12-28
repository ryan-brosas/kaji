# Serve read-only tools over MCP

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
  authority. This local transport has no listener, client authentication,
  shared session store or durable operations.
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
an omitted or empty `arguments` object. Optional `_meta` accepts only
`progressToken`. Each request ID must be an integer or a string up to
128 UTF-8 bytes.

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

Run the [pipe tests](../../tests/mcp.rs) from the repository root with
`cargo +stable test --locked --offline -p kaji --features inspect --test mcp`.
They exercise concurrent bindings, rejected handle reuse, revocation and
limits. The wider [gateway plan](../planning/gateway.md) covers remote
authorization, durable workflows and qualification of individual clients.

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

This mode advertises two read-only tools. It has no prompt, program,
message submission, claim or approval tools. Both results contain JSON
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

A cursor from another binding is invalid. Changing the binding or losing
access revokes the connection when Kaji next checks it. Reconnect with an
operator-approved binding and start from the beginning after a replacement.
Deduplicate already processed entries by board, peer and revision. A reader
with access to the local account may have other permissions outside MCP.

The Rust entry point is `kaji_runtime::fix::team::peer::Observer`. The
[stdio tests](../../tests/mcp.rs) use synthetic boards, concurrent clients,
reassignment, replacement and restart. External client installations and
network transports have separate qualification gates.
