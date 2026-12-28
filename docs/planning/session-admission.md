# Session admission and recovery for release A

[Public interface](rust-architecture.md#public-rust-interface) · [Journal schema](storage.md#logical-schema) · [Restart decisions](local-recovery.md) · [Change sequence](release-a.md)

A caller submits `Resume` at revision 7. The writer commits **two visible changes** at revision 8 and the process disappears before returning its receipt. Two decisions matter on restart. The caller needs to know whether the command took effect. A viewer that saw the first change still needs the second. A single “last revision” cannot answer both questions.

## A1 · Freeze the observable contract

Own the ID and payload types in `packages/kaji-runtime/src/session/command.rs`, the projection in `session/event.rs` and the generic handle in `session/mod.rs`. Keep the exports behind `local`. Make `packages/kaji-runtime/tests/session_contract.rs` a separate consumer of the public module. Compile a good sendable future, and a compile-fail example passing a `Revision` where a `Cursor` is required. Use a typed fake and fixed inputs until the owner exists.

| Identity | Scope and comparison | Who issues it |
|---|---|---|
| Session, branch, turn | A session selects one branch in A. Each promoted user question has one turn ID across stop and resume | Owner, persisted before notification |
| Command | Project incarnation + authenticated caller + session + command ID. Binding, branch, command version, kind and typed fields including expected revision are part of the immutable request | Caller before first submission. Distinct commands get distinct IDs |
| Revision | Monotonic branch head. Multiple transitions in one append advance the head once | Writer under ownership epoch and expected head |
| Cursor | Exclusive position after a visible record in a particular authorized feed. Bind to project incarnation, branch, principal, view version and retention generation | Reader. An opaque token maps to a sequence. Never accept an unchecked sequence supplied by a viewer |
| Attempt and operation | Each paid send has a distinct reservation. Each child has a persisted ID under the admitted outer call and dynamic ordinal | Owner before dispatch. A provider wire ID only correlates protocol messages |

The [local journal](../../packages/kaji-runtime/src/journal/mod.rs) has one
authorized reader scope across all question branches. It checks a durable
cursor against the session incarnation and event position. The
[delivery report](../releases/inspect.md#check-repeated-event-deliveries)
uses that same scope. Separate feeds by branch, principal, view version,
and retention generation remain open.

Persist a canonical versioned encoding of the typed command, or its domain-separated digest. Fix field order and numeric widths, length-prefix variable data and bind the exact UTF-8 bytes including whitespace. Reject malformed or duplicate fields first. Exclude transit metadata such as request time, display options and reconnect count. Do not treat arbitrary serialized JSON key order as intent.

Keep fixture version 1 in `tests/fixtures/inspect/`. Pin a copy of the rejection branch, its covering test, a similarly named distractor and a unique private marker. The answer must name the branch and test and correctly describe exit code 2. Reject credit for a claim that the test asserts stderr. The [dependent-read trace](complete-loop.md) is a separate, narrower case with one known file.

## A2 · Give every transition one owner

Use one Tokio task for admissions and a pure reducer for committed facts. Start with a memory implementation of the same compare-and-append contract as disk. A model, a workspace and a clock can be replaced by deterministic fakes in `driver/hosting_tests.rs`. Keep real adapters out of reducer tests.

| Current state and input | Durable transition | Work allowed after commit |
|---|---|---|
| Idle or finished + Ask | Admit command and new running turn | Freeze the first projection |
| Running + Ask | Return Busy without admission | Offer an explicit FollowUp |
| Running + Steer | Record instruction and invalidate unsent preparation | Rebuild before reservation or use at next safe boundary |
| Running + FollowUp | Record ordered queue entry and receipt without a turn ID | Promote exactly once after success, assigning an ID linked to the original command |
| Running + Stop | Close admissions for this turn, record stop requested | Cancel scoped work and drain verified completions. Hold follow-ups |
| Stopping + drain complete | Record held or uncertain with remaining operation IDs | Only status lookup and permitted reconciliation while uncertain |
| Held + Resume | Compare target and head, stamp fresh activation, keep settled operations and remaining credits | Create a new cancellation scope and dispatch only justified pending work |
| Uncertain + Resume | Refuse a new send and return the unresolved attempt reference | Read-only reconciliation. Conclusive evidence can make the turn held or finished |
| Running + final validated answer | Commit one terminal answer with citations and usage | Publish the answer and consider the oldest eligible follow-up |

Treat stopping as a private substate. Show it as running with a pending stop marker until settled. A late stop cannot overwrite an already committed answer. A resumed turn may have multiple stop receipts and at most one final answer. If a queued prompt is promoted, the old turn's stop cannot target it.

Start with 32 admission slots, 8 concurrent effect slots including at most one model send, 8 reserved completion slots and 32 bounded preview fragments. These are proposed test limits. A coalescing wake signal alerts the owner to a pending stop, whose command ID is retained separately. Bound pending stop IDs too. Reject excess distinct requests with Busy. Repeated IDs share a decision. Service stop and completions ahead of new admissions. Never spend a completion permit on a preview. Test a full queue using barriers, including a blocked writer. A wakeup alone cannot acknowledge a durable stop.

On activation failure discard unpublished bindings and drain acquired resources in reverse order. On shutdown stop new work, persist the hold, signal children, drain or classify outstanding effects, flush the writer and release ownership last. An expired deadline yields an incomplete report. A still-live writer keeps its lock. A crashed owner leaves enough durable evidence for the next owner to fence it.

## A3 · Append once and recover by identity

Use a private project directory outside the checkout. Bind its workspace identity using the opened root and stored configuration. Own the exclusive project lock across the writer lifetime. Use a local database with foreign keys on, WAL and FULL synchronous writes. Verify effective settings. Reject an incompatible schema or unsupported filesystem before taking work. Use a short read transaction for inspection. Never run a migration or silently create an empty database on a read path.

1. Authenticate the caller and authorize access to the target session. Read any existing command record under the scoped unique key. Same digest returns its immutable receipt under current disclosure rules, even when the head has advanced. A different digest conflicts. A revoked caller cannot retrieve a previous response.
2. For a new request acquire the writer transaction, repeat the lookup, compare the owner epoch, branch, expected revision and eligible state. A stale writer cannot append. A loser of a race reloads the receipt or reports conflict.
3. Append facts, assign ordered project sequences, update state and pending work, persist the command digest, accepted turn, revision and sequence range. Advance the head once. Publish only after commit. Release the transaction before starting new effects.
4. On a lost reply, resubmit the **original command** with the same ID. Check receipt identity before checking for a stale revision. Never rewrite its expected revision to make a retry succeed. On an uncertain write failure reopen and inspect the record before admitting more work.
5. Recover the durable prefix under a new epoch. Verify retained image, workspace and grants. Restore running work as held after a process loss when continuation is safe. An unsettled send becomes uncertain. Preserve settled receipts, budgets and queue order. A read-only open leaves the original state unchanged.

Receipt retention must outlive any supported retry. For A keep command IDs and receipts for the session lifetime. Expired projections require a snapshot. Discarding a projection cannot make a command ID reusable. Back up a consistent SQLite snapshot and referenced artifacts before schema changes. Check restore on a separate path, fence the prior authority and reconcile external effects before any restored copy can schedule.

## A8 · Reconnect without skipping an event

The CLI must retain the session and command IDs before submitting work. For a fresh question, open a durable empty session and expose its ID first. A resumed CLI opens the owner, then checks that session and the original receipt via `handle.receipt(id)` before deciding what to submit. A fresh `ask` invocation always means a new request. A missing receipt after a confirmed lookup allows re-submission only with the original payload and ID. If these are unavailable, show the empty session and require a fresh decision. Never reconstruct the prompt from terminal logs. Persist the last **processed** event cursor per consumer. A receipt reports admission and its commit position. It grants no evidence that the viewer processed earlier events.

Two illustrative JSON Lines from a single successful resume are shown below. IDs and cursors are fixture strings. The output schema version evolves independently of the schema in the database.

```jsonl
{"v":1,"kind":"accepted","session":"s1","turn":"t1","revision":8,"cursor":"c11","payload":{"command":"q7"}}
{"v":1,"kind":"resumed","session":"s1","turn":"t1","revision":8,"cursor":"c12","payload":{"command":"q7"}}
```

A reader returning with `c11` sees `resumed`. Filtering by `revision > 8` drops that row. For a stale cursor, atomically read the authorized snapshot and its high-water cursor, install the snapshot, then request changes strictly after that cursor. Retry with the same processed position after a disconnect. Redelivered records are idempotent display updates. Preview frames never advance it. Subscription and receipt lookup perform zero external work.

Map unsupported input to usage 2, admission denial to failure 1, unresolved work or incomplete shutdown to 3, confirmed interruption to 130 and a completed answer to 0. For `session show`, success means the view was returned even if the turn is uncertain. Use structured reason codes. A broken output pipe drops the renderer. The foreground process must perform explicit shutdown if it exits.

### Recovering an opening record

The [inspect CLI](../releases/inspect.md#recover-a-lost-command-reply)
flushes both IDs before submitting an ask, branch or resume. The
[broken pipe test](../../apps/cli/src/inspect.rs) drops the opening or acceptance
flush and checks the durable receipt after the owner shuts down.
The [process tests](../../apps/cli/tests/inspect.rs) recover an admission in both
modes. They reject a superseded ask after branching and refuse unrelated
IDs without advancing a held turn. Each invocation chooses a fresh ID
even when a previous rejection left the revision unchanged.

`Session::receipt` reads one command. `Session::reconnect` returns the
snapshot and latest execution receipt from the same committed prefix.
The [journal](../../packages/kaji-runtime/src/journal/mod.rs) checks the
retained events, including promoted follow-ups, beyond the snapshot's
32-event window. The CLI rechecks the receipt after acquiring ownership.
It accepts an unchanged position or one recovery transition for the same
turn. A held turn needs a new resume command with the current revision.
The CLI does not replay a lost prompt. Saving a viewer's processed cursor
still belongs to the consumer.

## Rollback boundaries

| Unit | First isolating check | Rollback |
|---|---|---|
| A1 | Existing CLI golden outputs plus an external compile test | Remove the gated exports. Leave replay signatures and fixtures untouched |
| A2 | Cancel at every activation boundary and check resource counts | Select the memory fixture profile and disable new interactive admissions |
| A3 | Run identical accepted-prefix cases against memory and SQLite | Stop the writer. Retain data and use the last compatible reader. Never replace a durable project with an empty memory store |
| A8 | Compare the two renderers after disconnect and replay | Disable the CLI feature. Preserve the session directory and provide the matching read-only inspector for existing users |

## Offline evidence

The Linux [owner test](../../packages/kaji-runtime/src/driver/hosting_tests.rs)
`backup_with_a_blocked_writer_preserves_only_confirmed_receipts` holds a
second SQLite write transaction while a model attempt is reserved. It fills
ordinary admissions, submits the same stop twice and waits for the owner to
take it. Both callers get `Unconfirmed`. No queued command gets a receipt.
The published snapshot, diagnostic backup and live journal agree on the last
confirmed cursor. Reopening returns the original ask receipt and keeps the
attempt uncertain. This exercises lock contention. Disk exhaustion and
power loss need separate checks.

Run `python3 -B docs/planning/examples/session_receipts_test.py -v`. The [SQLite fixture](examples/session_receipts_test.py) uses one synthetic project and a single branch per session. In the smaller trace, a resume at revision 3 appends events 4 and 5 at revision 4. Querying after **cursor 4** must return the second row. An identical retry returns receipt `(4, 5)` even after reopening the file. A changed payload conflicts. Two concurrent distinct resumes produce one winner, whereas two concurrent identical requests share one receipt.

The fake provider models a reservation as already uncertain before the external call. It records exactly one submission through a lost reply, a retry and a reconnect. The fixture uses numeric positions, preauthorized callers and threads in one process. It cannot prove opaque cursor validation, lock behavior between independent processes, actual provider delivery or power-loss durability. Pair it with the [child-process crash matrix](local-recovery.md#run-the-restart-experiment).
