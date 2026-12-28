# Resources and effects in kaji-rust/1

[Planning index](README.md) · [Type system](guest-types.md) · [Unified VM](unified-vm.md) · [Security](security.md) · [Run the experiment](#run-the-experiment) · [Async guest runtime](guest-async.md)

**Compute a conservative bound before execution, reserve shared capacity at admission and recheck authority at dispatch.** These checks answer different questions. Can this program fit? Is capacity still available? May this actor perform this exact operation now?

The [Rust experiment](examples/native-guest/tests/bytecode/unified/resources.rs) analyzes verified words emitted by the [recursive frontend](guest-frontend.md) and runs them through the [SQLite interpreter](examples/native-guest/tests/bytecode/unified.rs). It covers one trusted read-only snapshot. The wider contract below includes production concerns such as shared quotas, remote workers and physical memory isolation.

## Follow one program through admission

The [collection example](examples/native-guest/collection-guest.rs) iterates over two pairs. Each pair creates two lookup descriptors and submits one `join2`. A completed miss advances the inner loop. Each hit moves into a four-slot collector.

| Quantity | Preflight | Observed or enforced by the fixture |
|---|---:|---|
| Guest tool invocation | 1 | One program, independent of internal requests |
| Operation groups | 2 | One durable ordinal per join |
| Logical tool calls | 4 | Four SQLite operation rows, including the miss |
| Peak lane width | 2 | Two slots reserved together. The test host services them sequentially |
| Collector pushes | At most 4 | Three hits in source order |
| Instruction fuel | 40 | 38 consumed. The miss skips a move and push |
| Peak logical payload | 376 bytes | Conservative register and staging allowance, checked before each new instruction |
| Required tool | `Lookup` | Rechecked for the bound CLI fixture before servicing each lane |

With three call credits, reject before the first lookup. With four credits and only one available lane, do not secretly serialize the join. A hard width limit requires a new program or profile. Temporary contention can wait within a deadline. With two collector slots, the program can deliberately accept a fallible push. The third hit fails after four paid reads. A smaller collector cannot reduce the required lookup budget.

The 40-unit bound counts one unit per newly executed word, including cursor exhaustion, drops and jumps. The successful execution adds four receipt transitions and two group resumes to its 38 charged instructions. That explains the [44 SQLite transitions](unified-vm.md#run-the-crash-matrix). Production also meters serialization, receipt processing and storage independently.

## Who owns each decision

| Component | Input | Output or invariant |
|---|---|---|
| SDK catalog | Pinned tool schema and host implementation | Argument bounds, possible effects, resource formula, required grant and result envelope |
| Compiler | Typed blocks, specializations and origins | Per-operation requirements and a whole-program upper bound |
| Image verifier | Decoded words and versioned cost schedule | Reconstruct bounds or reject an unverifiable image |
| Harness supervisor | Verified requirements, actor budget, live policy and approval evidence | Admission decision and fenced invocation identity |
| VM | Admitted frame and remaining local counters | Pure transitions, typed suspension requests or terminal stop |
| Tool broker | Concrete request, reservation and current authority | Dispatch decision and correlated receipt |
| Journal | Frame revisions, reservations, outcomes and leases | Single authoritative accounting history across retries and migration |

A single weighted score would let a cheap operation compensate for a permission failure or an oversized buffer. Use separate limits. Every applicable dimension must fit. A compiler estimate carries no authority. Keep production entry points narrow.

```text
analyze(VerifiedImage, CostSchedule) -> Requirements | Diagnostic
admit(Requirements, RunContext)      -> AdmittedRun | Denied | Wait
step(AdmittedRun, Quantum)           -> Yield | Await | Return | Stop
reserve(Group, LedgerRevision)       -> Tickets | Denied | Wait
dispatch(Ticket, LivePolicy)         -> Receipt | Refused | Uncertain
```

Keep the constructors of admitted runs and tickets private to the host. The guest supplies neither counter values nor capability tokens. The fixture keeps an unrestricted path for existing trusted tests. Production must require an admitted run on every live execution path.

## Effect inference

Model a requirement as an operation kind, target constraint, argument limits, observable inputs, result class and replay rule. Use stable catalog IDs. Never infer permission from a tool's display name or its Rust return type.

| Expression | Effect summary | Execution rule |
|---|---|---|
| Arithmetic, pattern test, field projection | Pure computation | Charge fuel even if unused |
| `out.push(hit)?` | Local mutation of a unique owner | Charge growth before mutation and keep the previous contents on failure |
| `kaji.lookup(q)` | Construct an inert descriptor | Validate arguments and charge local work. No operation ticket yet |
| `join2(a, b).await?` | Union of both reads plus suspension | Require independent, bounded reads on the same snapshot |
| Read of mutable external state | Observation with a recorded result | Pin a revision or record the result for replay. Do not assume repeatability |
| Edit, shell, network or unknown MCP behavior | External effect or unknown | Outside the initial guest profile. Require an explicit host contract and sequential barrier before any future extension |

Propagate effects from concrete callees through the acyclic call graph. A generic helper inherits the effects of its selected instance. Check callback bodies even when the collection might be empty. Reject hidden submissions from a synchronous callback. Reject an unknown effect at catalog construction or source check. The [type checker](guest-types.md#tool-effects-and-durable-execution) owns value compatibility. The broker owns authorization.

At a branch compute the union of **possible effects** and the maximum of **exclusive costs**. A conditional with a read in one arm and a lookup in the other needs permission for both, but only one branch call credit plus the condition's own cost. Narrow a requirement only with a proof over immutable inputs. Never use an earlier run's branch choices to reduce a new invocation's bound.

## Static cost analysis

Split the summary into additive work, peak demand and possible effects. For production, retain a witness for each maximum so [diagnostics](guest-diagnostics.md) can identify the expression that exceeded a limit.

- **Additive work** includes fuel, groups, logical calls, per-tool calls, bytes scanned, bytes decoded, bytes emitted, host processing and journal growth.
- **Peak demand** includes live slots, guest heap bytes, pending result buffers, concurrent lanes and checkpoint size.
- **Possible effects** retain all required scopes and barriers, including resources used by cleanup and error paths.

For work vectors `W` use componentwise checked arithmetic. For each region track an upper bound `D` on additional bytes retained at exit and `P` on peak additional bytes during the region. The following conservative formulas ignore releases of incoming storage. Use liveness to tighten them when needed.

| Composition | Work | Peak and retained space |
|---|---|---|
| Sequence A then B | `W(A) + W(B)` | `P = max(P(A), D(A) + P(B))`, `D = D(A) + D(B)` |
| Exclusive arms | Componentwise `max(W(A), W(B))` | Maximize peaks and exit bounds separately. Add the condition as a preceding sequence |
| Bounded loop with N trips | Setup once, `N + 1` cursor checks, up to `N` bodies and back edges, cleanup once | For N > 0, body peak is bounded by `(N - 1) × D(body) + P(body)`. Add cursor state and surrounding live owners |
| Parallel reads | Sum lane work and group overhead | Sum simultaneously reserved lane buffers and scratch, then include ordered materialization |

For zero trips charge setup, the failed cursor test and cleanup. Charge a collector's capacity once when preallocated. For a growing collector bound its retained size after each iteration. Avoid counting both full preallocation and later growth of the same allocation. Distinguish a total call cap from per-tool caps. The sum of the per-tool branch maxima can exceed the maximum number of calls along any one path.

### From verified words to a bound

The fixture memoizes suffix costs by `(PC, cursor offsets, remaining lane counts)`. It follows both outcomes of `Choose` and `Match`. `PairAt` advances within a verified constant range. `Join` installs two lanes, `Assign` moves lane state and `Next` decrements it. An exhaustion edge leaves no new item. A return terminates the path. Merge alternatives by maximum and add the current instruction once. This explores possible control flow without performing a lookup.

The analysis rejects revisiting an active state, more than 4,096 distinct states, an unpriced opcode or a path beyond the fixture's 128-unit ceiling. The verifier already bounds the image to 128 words and 32 registers. These structural limits alone cannot bound dynamic execution. In production, summarize structured loops symbolically before encoding, then validate loop regions, trip proofs and cost expressions from the image. Bound the analyzer's own time, memory and proof size. Reject overflow or an unknown upper bound rather than substituting an optimistic zero.

Pin a cost schedule to each image. One instruction is a useful fixture unit. For real data-dependent operations charge a base cost plus a size term such as `ceil(bytes / chunk_size)`, with a separate maximum for the operation. Meter pattern work, UTF-8 validation, formatting, serialization, cleanup and failed operations. Limit expensive tools by bytes scanned and a host deadline even when they return a single small hit. Suspend at a deterministic fuel quantum. A scheduling yield preserves the remaining invocation budget.

## Budget and reservation ledger

Use a tree of budget owners from session to turn, actor allocation, guest invocation and operation group. A delegated actor spends from its parent's allocation. A new worker or a compiler repair cannot grant it a fresh parent budget. Track model tokens and the outer code-mode tool separately from inner operations. For every consumable dimension maintain the following invariant.

```text
available = limit - spent - outstanding_reservations
0 <= spent + outstanding_reservations <= limit
```

Reserve a child allocation by transfer from its parent. Spend inside the child from that allocation, never by charging the parent twice. When the child closes, release only unused reservations that cannot still be claimed. For shared pools use a single writer or transactional conditional updates across all affected owners. A preflight fit check is advisory until reservation commits.

1. **Prepare.** Bind each normalized request to invocation, group ordinal, lane, tool version, snapshot, argument digest, budget owner and writer epoch. Check all grants and envelopes.
2. **Reserve.** In one transaction check the current frame and owner revisions, available call credits, slots and byte allowances. Insert every lane and persist the pending frame. On failure insert none. Duplicate group IDs must match the original request set.
3. **Dispatch.** Revalidate authority and lease immediately before each lane. Count logical calls once on durable group admission, including later misses or cancellations. Count transport attempts separately. A retry consumes another attempt allowance and any additional metered work.
4. **Settle.** Accept a matching receipt once. Record actual usage and release safe unused byte allowances. Release a running slot only when its work has stopped. Keep result storage charged until consumed or transferred. Conflicting duplicate receipts stop the run.
5. **Resume.** Consume results in lane order, advance the PC and commit the frame and counters together. A crash before commit restores the previous transition. A crash after commit reloads the advanced frame.

The fixture's single invocation counts all SQLite `ops` rows, including settled rows, inside the immediate transaction that inserts the next group. It does not implement shared pools. The reopen test reserves two calls, reopens the file with a ceiling of three and refuses the next pair. No worker-local reset can make the remaining single credit fund two reads.

An admitted group can be **partially dispatched**. If access is revoked after one lane settles, preserve its receipt and the other intent. Production records the undispatched lane as refused once its state is known. An uncertain external effect remains charged and requires reconciliation. Never infer nonexecution from an absent receipt.

## Capability enforcement

Intersect the profile allowlist, actor grants, parent delegation scope, environment policy, current user decision and concrete workspace binding. An empty intersection denies the operation. A guest can request less authority. It cannot name a different principal, turn a resource handle into a grant or make approval durable by copying it into a value.

| Boundary | Check | Failure behavior |
|---|---|---|
| Compile | Member is visible, signature is pinned and effect allowed by the profile | Reject without exposing hidden tool names |
| Admit | All possible requirements fit the actor's current authority and ceilings | Reject or surface an explicit approval request for an eligible host action |
| Reserve | Resolve scopes against the actual target and snapshot. Check every lane | No partial group reservation |
| Dispatch | Recheck revocation, expiry, environment identity, target version and current lease | Stop further launches and retain earlier evidence |
| Resume or migrate | Verify image, catalog, frame, writer epoch and destination grants | Remain paused if the new worker lacks authority |
| Project | Recheck access to evidence references and apply redaction and output limits | Withhold restricted fields even if the original read was allowed |

For a file tool, bind the grant to a workspace root and revision, operation and allowed resource set. Resolve the actual resource through the [workspace tool boundary](core-tools.md) and keep that binding through use. For an MCP adapter require a host-reviewed descriptor for the exact server and tool version. An annotation from a server is insufficient to classify an action as a parallel read. Keep credentials in the [broker](credentials.md). Persist opaque references and policy evidence only.

The fixture models a tool allowlist and one snapshot label. It exercises revocation by changing the live allowlist between receipts. It has no real accounts, filesystem grants or network broker. The test establishes when the checks occur.

## Memory and output limits

Separate logical guest accounting from physical worker capacity. A VM that charges only the final return value can still exhaust memory while decoding two replies, copying an accumulator or serializing a checkpoint.

The experiment uses the verifier's **possibly live** register mask before each instruction and adds room for the incoming value or join staging. The fixed logical slot sizes are 1 byte for a Boolean, 8 for a hit, 16 for a pair or item, 32 for two lanes, 72 for an eight-hit collector and 1,024 for a page. A join allows two 128-byte query buffers. The example reaches its peak while staging a join.

```text
 72  collector allowance
 16  live query pair
 32  incoming result slots
256  two query buffers
---
376  logical bytes
```

The verifier may include owners from mutually exclusive paths. This conservative overestimate is acceptable. The fixture excludes the constant pool, cursor metadata, SQLite pages, JSON temporaries, Rust allocator capacity and the embedded source file. The number is illustrative and must never be advertised as the process's resident memory limit.

For production, enforce limits in layers.

1. **Compiler.** Cap decoded source, token count, AST depth, constraint solving, specializations, proof states, image bytes and diagnostic output. Put parsing and compilation in a bounded worker when handling untrusted input.
2. **Guest.** Reserve capacity before allocation. Charge actual backing capacity, metadata and temporary copies. Moving an owner transfers its charge. Copying data charges both allocations until the old one is released. Reject growth before mutation and use fallible allocation.
3. **Broker.** Limit concurrent response buffers, decoded bytes, scanned bytes and artifact staging separately. Stream into a bounded decoder and stop before materializing an oversized value. A partial scan cannot yield a confirmed miss.
4. **Persistence.** Include old and new frame buffers during commit, journal growth, artifact retention and recovery reads. Reserve enough space for a stop record even when normal output is full. Charge a content-addressed reference separately from the retained object.
5. **Worker.** Apply process or container memory and CPU limits independently. Treat a killed worker as loss of execution evidence. Recover the ledger and reconcile outstanding work before moving to another environment.

Distinguish a catchable local collector capacity error from a supervisor stop. The current VM fixture returns a capacity error to its test driver and preserves the prior frame. Production must record a terminal or typed failure transition so restarting the same failing push cannot create a free retry loop.

## Deterministic execution and replay

Define the reproducibility claim narrowly. With the same image, cost schedule, input bytes, snapshot, limits, ordered receipts and recorded external decisions, the guest should produce the same logical effects, fuel consumption, stop reason and output bytes. Scheduling time, worker memory usage and provider latency can vary.

- Fix integer widths and overflow behavior. Use canonical ordering for collections, field encoding and diagnostic ties. Never let hash iteration, native pointer width, locale or allocator addresses determine a branch.
- Assign group and lane identities before dispatch. Give each lane its own output cap. If two lanes fail, settle admitted work and choose the guest-visible error by source order. Preserve actual completion timestamps separately for operators.
- Make clock reads, randomness, external inputs, cancellations, timeouts and policy changes explicit recorded events or exclude them from the profile. Wall deadlines protect the live host. Replay consumes the recorded deadline decision at the recorded transition.
- On replay, validate the request digest, tool version, snapshot, ordinal and lane before supplying a receipt. Halt on missing or divergent evidence. Never fill a replay gap with a fresh external call.
- On live recovery, continue the original invocation with its remaining fuel, charged tickets, ordered lane states and writer fence. A newly compiled image starts a different invocation. It cannot inherit an earlier operation identity.

The reverse-order test exercises one run with all pairs reversed and another with all pairs in source order and compares the returned value, consumed fuel and logical call count. It does not prove that arbitrary host responses are reproducible. Full replay must also compare normalized operation records, failure selection and projected bytes.

## Failure reporting and repair

Use [structured diagnostics](guest-diagnostics.md) with the budget owner, resource, required amount, available amount, unit, limiting source span and effect state. Include the contributing loop and call as related spans. Report a policy denial with a permitted scope description. Do not disclose hidden resources or credentials.

| Case | Guest or agent action |
|---|---|
| Required four calls, hard ceiling three | Propose reducing scope and recompile only if the task still permits it. Splitting into two invocations cannot evade the parent ceiling |
| Width two fits the profile but only one slot is temporarily free | Wait fairly until both slots can be acquired or return a deadline outcome |
| Forced stop after a paid lookup | Report settled and pending identities. Reconcile before any new dispatch |
| Output bound exceeded | Return a typed limit outcome or an authorized bounded artifact reference. Never present truncated evidence as complete |
| Analyzer cannot prove a bound | Identify the unbounded operation and suggest an explicit limit. Never downgrade verification |

## Run the experiment

After [fetching the native guest dependencies](native-code-mode.md#run-the-comparison), run the focused suite from the repository root.

```sh
forge test --no-llvm-fallback --locked --offline \
  --manifest-path docs/planning/examples/native-guest/Cargo.toml \
  --target-dir target/native-guest --test bytecode unified::resources -- --nocapture
```

Seven tests cover the exact fixture bounds and both receipt orders, independent ceiling failures, branch requirements, transactional rollback and mid-group revocation, early exit, collector overflow and SQLite reopen with reduced credits. The [regression runner](examples/regressions.sh) includes them.

## Integration gates

1. Generate bounded programs with nested branches, empty loops, early exits and repeated joins. Enumerate small outcome sets and assert observed work never exceeds the verifier's bound. Reject malformed cycles, arithmetic overflow and changed cost schedules.
2. Make verified admission mandatory for the production VM. Test zero, exact and one-below ceilings, including the final cursor check. Attribute every rejection to a source origin without launching a tool.
3. Race sibling actors for the last credits. Interrupt reservation, dispatch, settlement, cancellation and migration at each durable boundary. Require no overspend, duplicate receipt charge or premature release of an uncertain slot.
4. Measure logical memory against allocator high-water marks and worker RSS. Stress large decoded inputs, simultaneous replies, checkpoint serialization and forced termination. Assert the coordinator can still persist a stop.
5. Replay recorded runs on a second architecture with randomized completion schedules. Compare canonical traces and final results. Track admission latency, false rejection rate, bound-to-observed ratio and broker contention independently of task success.
