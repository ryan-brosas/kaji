# Observe a Codex turn

The optional `codex` feature of `kaji-runtime` tracks one turn from the
[Codex app server](https://developers.openai.com/codex/app-server/).
The [offline pilot](../planning/external-agents.md#offline-codex-pilot)
used `codex-cli 0.172.0-alpha.2`. Check the protocol of the installed
client before using it. There is no Kaji CLI command for this feature.

## Route records

1. Authenticate a dedicated process and use private stdio. The host
   initializes the connection and starts or resumes one idle thread.
   Reserve a fresh nonnegative signed 64-bit request number.
2. Create `codex::Turn::new(thread_id, request)` before sending `turn/start`.
   Route its reply and all `turn/started`, `error` and `turn/completed`
   notifications for that thread to `observe`, in order. Pass one UTF-8
   JSON record per call. Keep the original bytes for duplicate-key checks.
3. Save the thread ID and the acknowledged `turn_id()` with the assignment
   and process generation. A notification can arrive before the reply.
   The [observer](../../packages/kaji-runtime/src/codex.rs) waits for both
   start records and a matching terminal event before returning an outcome.

The host routes other replies, progress and server requests separately.
It must enforce deadlines, workspace access, budget, approvals and cleanup.
Passing an approval request to the observer closes it with an error.
The observer has no write channel. It retains no messages or vendor error text.

Identifiers occupy 1 to 256 UTF-8 bytes without control characters. Records
are limited to 64 KiB including any line ending, 32 levels of nesting and
1,024 entries per container. The observer checks routing fields, status,
error shape and the presence of the items array. It leaves item content
and other metadata to the host. Invalid JSON or a mismatch ends observation.
Process exit or a lost connection alone leaves the outcome unknown.

## Check a saved turn

After authenticating a replacement connection, obtain a `thread/resume`
reply that includes turns or a `thread/read` reply with `includeTurns`
enabled. Call `codex::reconcile(thread_id, turn_id, request, frame)`
with the saved IDs and the new request number. Exactly one turn must match.
An absent turn, repeated ID or oversized history requires separate
reconciliation. Never resend work based on an incomplete observation.

| Result | Meaning |
| --- | --- |
| `None` | Live observation needs another record, or the selected saved turn is in progress. |
| `Completed` | Codex completed the turn without a terminal error. The host still verifies the work. |
| `Failed` | Codex reported a failed turn with an error. |
| `Interrupted` | Codex reported an interrupted turn. Earlier effects may remain. |

## Offline checks

Use the [pinned Forge toolchain](../../README.md#run-locally).

```sh
export FORGE_NO_LLVM_FALLBACK=1
forge doctor
forge test --locked --offline --no-llvm-fallback -p kaji-runtime --features codex --lib -- codex::
forge test --locked --offline --no-llvm-fallback -p kaji-runtime --features codex --test codex
```
