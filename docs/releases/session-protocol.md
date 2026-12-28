# Session protocol v1 over stdio

With [inspect enabled](inspect.md#install-a-private-copy), a trusted local
client can check admissions and verify one existing journal over a pipe.

```sh
"$bin" session stdio "$id" --state-dir "$state"
```

The launcher grants access by choosing the session, state directory and
peer. Keep the pipes private. Anyone who can write requests and read
replies can check any command ID in that session. The process verifies
the session before reading input. It exits on a mismatch.

The reader runs alongside the CLI owner. It opens no workspace, starts
no model and commits no events. SQLite may use shared memory and log
files while the owner runs. Closing the pipe ends the reader. The owner
continues independently. Each new connection starts with `hello`.

The [local daemon](daemon.md) can also accept commands on its private
Unix socket. The stdio reader stays read-only in both builds.

## Exchange records

Write a UTF-8 JSON object followed by LF. CRLF also works. The limit of
65,536 bytes includes the line ending. Each reply on stdout ends in LF.
Diagnostics go to stderr. Clean EOF ends the process successfully.
A truncated or oversized record closes the connection with an error.
Discard a partial reply and reconnect.

Each request contains only `id` and `body`. Use a fresh string ID for each
outstanding request. Replies contain the same ID and either `ok` or
`error`. The Rust codec allows 32 outstanding requests per connection.
The stdio adapter processes one record at a time and flushes each reply
before reading the next. Reuse an ID only after its reply arrives.

Request IDs and feature names take 1 to 64 UTF-8 bytes without whitespace
or control characters. Object keys must be unique after JSON decoding.
Each object or array holds at most 32 entries. Use only the fields shown
below. Only `features` and `required` accept arrays. Each entry must be a string.

## Negotiate access to operations

```json
{"id":"h","body":{"op":"hello","major":1,"minor":0,"features":["verify"],"required":["receipt"]}}
```

Major and minor are unsigned 16-bit integers. The server supports 1.0.
It selects minor zero for any v1 client. Both lists are optional.
Unknown entries in `features` are ignored. All entries in `required`
must be supported. The reply includes the selected features in server
order. The opaque `instance` labels this connection and grants no access.

```json
{"id":"h","ok":{"major":1,"minor":0,"features":["receipt","verify"],"max_bytes":65536,"instance":"0123456789abcdef"}}
```

## Query the journal

- `{"id":"r","body":{"op":"receipt","command":"123"}}` checks one
  [command admission](inspect.md#stop-inspect-and-resume). Copy the
  decimal string from the opening record. It must fit an unsigned 128-bit
  integer with no sign or redundant leading zeros. Keep it separate from
  the request ID. The reply includes `command`, `admitted`, `turn` and
  `revision`. A queued input may have no turn yet. If `admitted` is false,
  both fields are null. The command was absent at the time of lookup.
  Check again after the owner stops before considering a retry.
- `{"id":"v","body":{"op":"verify"}}` runs
  [full journal verification](inspect.md#verify-a-session-journal).
  The reply includes `revision`, `commands`, `events` and `checkpoints`.
  Each request reads the session afresh. Two requests may see different
  revisions.

Command IDs, turn IDs, revisions and counts use decimal strings. The
response omits journal cursors, session IDs, paths and conversation text.

## Handle errors

| Error | Meaning |
| --- | --- |
| `invalid_record` | Bad encoding, structure, field, operation, ID or value. A null ID means the envelope could not be validated. |
| `hello_required`, `already_ready` | Send one successful hello per connection. |
| `incompatible`, `unsupported_feature` | Check the major version or required features before negotiating again. |
| `feature_required` | Open a new connection and request the operation in hello. |
| `duplicate_id` | The ID is still in use. This error carries a null ID. Keep waiting for the original reply. |
| `busy` | Wait for an outstanding reply before sending another request. |
| `unavailable` | The journal read failed. Check the state directory and access before retrying. |

## Client examples

The [golden exchange](session-protocol.jsonl) alternates requests and
expected replies. It starts with an empty session. Between the two receipt
queries the owner admits a command with the largest unsigned 128-bit ID.
The last request shows rejection of a scope change. The example instance
varies on every run.

The [Rust test](../../packages/kaji-runtime/tests/protocol.rs) drives the
same exchange against a running owner. A Rust client using `serde_json`
can encode the first receipt query like this.

```rust
let command = u128::MAX.to_string();
let query = serde_json::json!({"id":"問","body":{"op":"receipt","command":command}});
let wire = format!("{query}\n");
```

In a browser, preserve the ID as a string. This example only encodes a
record. The browser cannot open the local pipe.

```js
const command = "340282366920938463463374607431768211455"
const query = { id: "問", body: { op: "receipt", command } }
const wire = new TextEncoder().encode(JSON.stringify(query) + "\n")
```
