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

1. Build a `pi::Prompt` from the trusted assignment.
   The project, actor, attempt, external session, and message ID each occupy 1 to 256 bytes.
   The program generation must be positive.
   The text must be nonempty and fit in 4,000 bytes as a JSON string, including quotes.
2. Give `pi::Peer::new` the child's stdin and stdout before submission.
   Call `pi::Delivery::open(dir, Target::New, &prompt, &mut peer)` with a fresh private journal path.
   Save `delivery.id()` against the assignment before sending anything.
3. Call `delivery.submit(deadline)` once. Pass an absolute `std::time::Instant` to each pipe operation.
   The deadline bounds pipe waits. A local SQLite commit can take longer.
4. Call `delivery.observe(deadline)` until the returned status reports `is_finished()` or the call fails.
   Each call skips progress and returns the next receipt or settlement.
   A timeout preserves any partial frame.
5. To detach, drop the delivery and retain the peer.
   To resume, reopen the same directory with `Target::Existing(id)`, the original prompt, and that peer.
   The peer retains buffered events. A different binding or replacement journal fails the check.
   Use `pi::status(dir, id, &prompt)` for a read-only view without a peer.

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
