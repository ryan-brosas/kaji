# Pi RPC delivery on Linux

The `pi` feature of `kaji-runtime` tracks one prompt on a dedicated pair of pipes.
The [peer tests](../../packages/kaji-runtime/tests/pi.rs) use a separate scripted process.
The [qualification plan](../planning/external-agents.md#qualification-order) lists the remaining client checks.
The CLI has no Pi command.

## Host responsibilities

The host supplies one idle, authenticated Pi process for the attempt.
Only that process may write to the RPC stream. Pi settlement events lack a Kaji message ID.
Other work on this session would make settlement ambiguous.

The host checks the workspace, permissions, budget, and current lease before a send.
It owns the child, drains stderr separately, and handles cleanup.
Only stdout carries RPC frames. The runtime cannot enforce permissions inside Pi.

## Delivery and recovery

| Input or operation | Contract |
| --- | --- |
| `pi::Prompt` | The host supplies the project, actor, attempt, external session, and message ID. Each occupies 1 to 256 bytes. The program generation is positive. Nonempty text must fit in 4,000 bytes as a JSON string, including quotes. |
| `pi::Peer::new(stdin, stdout)` | Takes ownership of the child's pipes before submission. The peer retains buffered events when a client drops the delivery. |
| `pi::Delivery::open(dir, Target::New, &prompt, &mut peer)` | Opens a fresh private journal. The host saves `delivery.id()` with the assignment before the first send. |
| `delivery.submit(deadline)` | Records intent before one write. All pipe deadlines use an absolute `std::time::Instant`. A local SQLite commit can take longer. |
| `delivery.observe(deadline)` | Skips progress and returns the next receipt or settlement. A timeout preserves any partial frame. Observation ends when `status.is_finished()` returns true or the stream fails. |
| `Target::Existing(id)` | Reopens a delivery with the original prompt and peer. The runtime rejects a changed binding or replacement journal. |
| `pi::status(dir, id, &prompt)` | Reads the latest committed state without a peer. |

The [journal](../../packages/kaji-runtime/src/pi.rs) stores a digest of the assignment and the state changes.
It omits the prompt text, session locator, progress, and vendor error text.
The host must enforce one journal per assignment. Creating another journal permits another send.

## Status meanings

| Observation | Consequence |
| --- | --- |
| `Ready` | No intent has committed. A full pipe can time out here. |
| `Unknown` | Intent committed before the write. Even a crash before the write can leave this state. Repeating the command never sends it again. |
| `Handled` or `Rejected` | The prompt has a final receipt. No settlement is expected. |
| `Started` or `Queued` | The prompt has a receipt. A later retry can follow `agent_end`. Only `agent_settled` records settlement. |
| `delivery.abort(deadline)` | One cancellation request is available while the acknowledged prompt is active. Its receipt and settlement can arrive in either order. |
| `Settled` or `Aborted` | Pi reports the run has ended. An outstanding cancellation receipt keeps the delivery open. The verifier still decides whether the work passed. |

The [reader](../../packages/kaji-runtime/src/pi/wire.rs) accepts UTF-8 JSON records up to 64 KiB including LF.
CRLF is valid. The decoder limits nesting to 32 levels and each container to 1,024 entries.
Pi can compact the conversation and retry its summary after `agent_end`.
These [progress events](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/json.md#compaction-events)
leave a running prompt open until `agent_settled`.

An extension can [set or clear a footer](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/rpc-extension-ui.md#setstatus)
before the prompt receipt. Kaji discards these `setStatus` updates without replying.
For an `extension_ui_request`, the reader accepts only `method: "setStatus"`,
nonempty strings for `id` and `statusKey`, and an optional string `statusText`.
Omitting the text clears the entry. Extra fields and other UI methods,
including permission dialogs, stop observation. The host still owns the child.

An invalid record, unsupported event, or lost stream stops observation.
The host must reconcile the last committed status before it attaches a replacement stream.
Process exit alone leaves an unfinished turn open.

## Offline checks

The [Forge setup](../../README.md#run-locally) and Python 3 are required.
The [runtime tests](../../packages/kaji-runtime/src/pi/tests.rs) interrupt journal commits and exercise protocol limits.

```sh
export FORGE_NO_LLVM_FALLBACK=1
forge doctor
forge test --locked --offline --no-llvm-fallback -p kaji-runtime --features pi --lib -- pi::
forge test --locked --offline --no-llvm-fallback -p kaji-runtime --features pi --test pi
```
