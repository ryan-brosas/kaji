# Run a local fix after disconnecting

Build with `forge build --no-llvm-fallback --release --locked --features fix` on Linux. Use the
[local fix workflow](fix.md) to propose a patch in a new private state
directory outside the repository. Review the full proposal, test arguments,
committed base, exclusions and 15-minute deadline before starting.

```sh
kaji fix show "$state"
kaji job start "$state" PROPOSAL_DIGEST
kaji job show "$state" ID
```

`start` authorizes one verification of the exact proposal. It returns JSON
with `id`, `status` and `reused`. The ID is the original fix session's
`session` value. If the response is lost, look it up with `fix show`.
Repeating `start` with the original digest returns the same ID and current
status. A new attempt requires a fresh proposal.

The local worker runs the same Kaji executable in a separate process group
with a cleared environment and null standard streams. The host must keep
running, provide /proc and reap orphan processes through its init or a
subreaper. A logout policy that kills the entire user session can also
terminate the worker. Reboot recovery is unavailable. For a prearranged
job on an existing SSH host, enable both `fix` and `remote` and follow the
[remote job guide](remote.md#verify-a-prepared-fix-on-an-existing-host).

## Reattach and review

Use `job show` from another process with the same directory and ID.
The JSON includes the latest fix `review`, worker `error`, any
`test_copies` and a `cleanup_pending` flag. Treat test output as untrusted.

| Status | What to do |
|---|---|
| `submitted` | The launcher started the worker. Check `show` for progress. |
| `running` | The worker holds its launch receipt lock. Check again later. |
| `stopping` | A stop request exists while the worker still holds the receipt. Wait for a terminal outcome. |
| `stopped` | The worker confirmed a stop. Discard the proposal with its current digest. A new attempt needs a fresh proposal. |
| `uncertain` | There is no live lock or confirmed outcome. Check again if the worker is just starting. Inspect the last journal step before taking any action. |
| `start_failed` | Launch or validation failed before the first test intent. Inspect `error`. |
| `failed` | Review the failure and any test reports in `review.steps`. |
| `awaiting_acceptance` | Review both test reports and the patch, then explicitly accept or discard. |
| `accepted` | Collect the accepted patch. |
| `cleanup_pending` | Discard was recorded. Inspect the workspace and leftover copies before retrying cleanup. |
| `cleaned` | The verified private workspace was removed. The journal remains. |

The private launch receipt binds the fix session and original digest.
Keep it and the journal together. A worker interruption never triggers an
automatic retry. After a confirmed failing `baseline` or during `applying`,
use [explicit recovery](fix.md#scope-and-recovery) with
`kaji fix resume "$state" CURRENT_DIGEST`. An interrupted test has unknown
effects. Inspect the session and any `test-copy-*` leftovers before using
`kaji fix discard "$state" CURRENT_DIGEST`.

## Stop a local job

```sh
kaji job stop "$state" ID
kaji job show "$state" ID
```

The request persists beside the launch receipt. Repeat it with the same ID
if the response is lost. The worker checks before launching either test and
while supervising the sandbox. It reaps the sandbox and its descendants
before recording `stopped`. The test copy is removed. The private proposal
and prior evidence remain available for inspection and discard.

A true `stop_requested` records a request only. A result that wins the race
with cancellation stands. If the worker disappears, `uncertain` still needs
reconciliation. An explicit resume at `baseline` or `applying` honors a
pending stop. If the launcher exits without confirmation of sandbox shutdown,
inspect the failure and preserved test copy. Check `cleanup_pending` before
removing any private data.
The SSH client can observe a host operator's stop. It cannot request one.

## Collect the patch

Use the latest `review.digest` after checking both test results. Acceptance
still requires a current source and an unexpired decision window.

```sh
kaji fix accept "$state" CURRENT_DIGEST
kaji job collect "$state" ID > "$parent/accepted.patch"
```

`collect` writes only the accepted patch. Check its exit status before
using the file. An interrupted or failed write leaves the acceptance intact.
Run the same command again with `>` to replace the incomplete output.
Neither verification nor collection changes the original checkout.
