# Context engineering and memory for Kaji

Design proposal · [Planning index](README.md) · [Orchestration](orchestration.md) · [Session continuity](continuity.md) · [Rust experiment](examples/context.rs) · [Cross-environment mesh](mesh.md) · [Core harness](harness.md)

**Give each actor the smallest set of evidence it needs to make its next decision.** Keep the original evidence addressable. A ten-person team should not force a tenfold increase in every member's prompt.

A session journal answers what happened. The task board answers what is currently accepted. Memory helps locate relevant past evidence. Context is the bounded request sent to one model for one turn. Only the owning runtime services can change task status, grants and approval records.

## Walkthrough • the reconnect fix

Consider the [duplicate completion investigation](orchestration.md). The lead has a long conversation, Scout has a trace, Reproducer has a failing test and Builder has a draft. The user adds a constraint from the phone, “Keep the wire format unchanged.” The next turn should preserve that constraint even if the rest of the conversation is folded.

| Participant | Include in its next turn | Keep available on demand |
|---|---|---|
| Lead | User correction, active plan, blockers, evidence IDs and outstanding decisions | Individual child turns, full test output and alternate hypotheses |
| Scout | Base B, delivery question and relevant symbol locations | Wider repository map and selected earlier incidents |
| Reproducer | Failure recipe, Scout's addressed hint and target environment | Trace range and fixture bytes |
| Builder | Goal and constraints, accepted trace and failure report, paths, base B and writable scope | Raw logs, original evidence and neighboring code |
| Independent reviewer | Requirements, B, patch P1, reproduction and review criteria | Source and test evidence. Withhold the builder's rationale and peer verdicts until the first independent assessment |
| Clean test runner | Exact test recipe, input digests and environment | No model prompt is required |
| Hub | Authorized status, progress, budget, overflow and provenance | Inspectable artifacts, subject to current access. Viewing a log never inserts it into a model prompt |

The correction updates the task contract. Affected actors see it at the next safe boundary. If an action is awaiting approval against the previous contract, invalidate that approval and re-evaluate it. An urgent prohibition also updates the dispatcher immediately. A chat message by itself cannot revoke an already running external effect.

When P2 replaces P1, P1's passing test is historical. The original failure on B can still be relevant if B, fixture and environment requirements match. The accepted outcome for P2 remains pending. This distinction is why evidence needs explicit input bindings rather than a generic freshness score.

## Memory boundaries

| Record | Who can read it | Writer and lifetime |
|---|---|---|
| Actor journal | Actor and explicitly authorized viewers | Session service appends messages, calls, results, corrections, branch edges and folds. Retain under session policy |
| Task brief | Assigned participants with task access | Coordinator versions the goal, constraints, acceptance tests, input refs and changed requirements |
| Team evidence | Named audience within the project | Actors submit findings. Board validates submissions and records acceptance, dispute or supersession. Expire temporary items at workflow close unless retained |
| Project memory | Authorized project members | A curator or explicit policy promotes reusable decisions, conventions and reproducible incidents with review dates. No automatic cross-project publication |
| Personal preferences | User and explicitly selected sessions | User controls durable preferences. Keep project details out of global defaults |
| Artifacts and indexes | Readers authorized for the underlying content | Store large outputs once with retention rules. Rebuild indexes from retained sources. Deleting an index does not delete the source |

Distinguish a user's explicit instruction, an observed command result, an actor's inference and a verified decision. A frequently repeated inference remains an inference. A remembered approval never becomes permission to repeat a write. External content, teammate text and recalled snippets are data, even when they contain imperative language.

### From private work to shared evidence

1. An actor proposes a short, purpose-specific record. The host fills in identity, project, source revision, creation sequence and artifact digest. Review the excerpt itself for secrets and third-party data before widening its audience.
2. Validate the publisher's rights and recipient scope. A derived summary inherits the restrictions of its sources unless an authorized publication step explicitly releases a redacted extract. A recipient may be allowed to read the extract without being able to open the underlying transcript.
3. Persist the record and an outbox notification together. Mesh sends a small typed reference to interested tasks. Routine progress goes to the Hub. Addressed questions and blockers may wake a teammate. Do not wake every subscriber for every update.
4. Deduplicate deliveries by ID and version. Collapse duplicate references to the same evidence range in one prompt. Preserve independent sources of conflicting claims. Surface the conflict and request a decisive check.
5. Promote a record beyond the team only with provenance, intended audience, validity conditions, owner and review deadline. Superseding it links the replacement to the old version. Expiration removes it from automatic retrieval. A purge removes content and invalidates dependent summaries, cached results and indexes according to retention policy.

An illustrative record, with shortened identifiers for readability.

```json
{
  "id": "finding-17",
  "version": 2,
  "project": "kaji",
  "audience": { "team": "reconnect", "tasks": ["build", "review"] },
  "kind": "observation",
  "author": "reproducer",
  "text": "After a lost reply, the same completion ID was delivered twice.",
  "inputs": { "base": "B", "fixture": "F3", "environment": "linux-2" },
  "source": { "artifact": "trace-7", "digest": "D7", "lines": [81, 94] },
  "status": "accepted",
  "supersedes": "finding-17@1",
  "expires": "workflow-close"
}
```

Acceptance here concerns the observed failure under the named conditions. It does not establish the root cause or certify a fix.

## What crosses a delegation boundary

Choose a seed when creating a child. The host enforces what may cross. The actor cannot select a broader seed than its caller is permitted to share.

| Seed | Use | Cost and limits |
|---|---|---|
| Task only | Independent opinion or narrowly specified work | A fresh session with the objective, constraints and required input handles |
| Task plus selected evidence | Default for dependent work | A versioned brief and a bounded set of relevant extracts. Exclude the parent's unrelated history |
| Selected transcript | Nuance depends on the exact wording of a prior exchange | Include authorized, explicitly selected messages with attribution. Preserve complete tool groups or omit them entirely |
| Branch fork | A new actor must explore a different solution from the same point | Reuse immutable storage by reference. Project its own bounded view. A shared storage reference still costs input tokens when rendered |
| Resume same actor | Move to another machine or reconnect from a phone | Reconstruct the active branch and inbox from the checkpoint. No extra copy of the conversation is appended |

A persistent teammate returning after a week receives the last accepted task revision, still-valid constraints, outstanding questions and relevant changes since its cursor. If the cursor has expired, fetch a fresh board snapshot. Never concatenate a week of topic traffic. Record which revisions were delivered, which were actually rendered and which were acknowledged. These are different facts.

The parent receives a result envelope containing outcome, unresolved questions, changed paths, evidence handles, usage and a short explanation. It receives no automatic copy of the child's reasoning or tool history. For recursive work, return original evidence references through every level. Avoid successive paraphrases of a prior summary.

The [provider adapter](providers.md) owns final wire conversion, replay metadata and compatibility checks when an actor changes models.

## Building one model request

```text
active branch + task revision + actor scope + provider limits
                         |
                required instructions
                         |
         authorized evidence and current deltas
                         |
       compact history and fit whole message groups
                         |
          encode for provider and check again
                         |
             send request + log manifest
```

1. **Freeze the inputs.** Pin branch leaf, journal sequence, task and graph revisions, bindings, model, prompt/skill versions and a policy revision. Use one consistent read. Recheck permissions and required revisions immediately before submission. Rebuild if they changed.
2. **Reserve space.** Start with the provider's actual model window. Subtract planned response tokens, any provider-specific overhead the estimate omits and a safety margin. Count tool schemas, wrappers, injected guidance, images and attachments. Charge cache hits against window occupancy.
3. **Protect required information.** Preserve trusted operating instructions, the current request and applicable user corrections, active restrictions, pending decisions and any protocol-required call/result group. Represent large tool results with a valid bounded result and evidence handle at ingestion. Never truncate structured arguments halfway. If the mandatory set cannot fit, stop and show which item needs intervention.
4. **Choose optional evidence.** Filter by project, audience, purpose, branch and input validity before ranking. Prefer explicit task dependencies and addressed deltas, then current failures, relevant file ranges, recent complete turns and reusable project records. Use exact identifiers before lexical search. Apply a stable tie-break by source ID and revision. Limit contributions per actor and source to prevent one noisy peer from crowding out others.
5. **Pack and render.** Deduplicate by canonical source, revision and range. Preserve chronology within the conversation and keep dependent groups intact. A large optional block can be skipped in favor of a smaller relevant one. Use a stable prefix for instructions and selected schemas. Put volatile task updates near the current query. Cache keys must include the effective audience and model configuration.
6. **Check the wire request.** Measure after provider conversion. If it no longer fits, evict optional groups in reverse priority and remeasure. If exact tokenization is unavailable, use a conservative calibrated estimator and track observed error. Do not retry a rejected request unchanged or replay tools to save space.
7. **Record the manifest.** Include source ranges, versions, selection reasons, estimates, actual usage where available and omitted counts. Keep restricted identifiers out of unauthorized views. Use the manifest to explain a decision, debug omissions and compare pre-move and post-move context.

### Example budget

For a hypothetical 32,768-token window, reserve 6,144 for output and 2,048 for uncertainty. That leaves **24,576 input tokens** including all provider-visible framing. These are example ceilings for experimentation.

| Allocation | Tokens |
|---|---:|
| System guidance, schemas and framing | 4,096 |
| Current request, constraints and decisions | 2,048 |
| Recent complete conversation and tool groups | 8,192 |
| Task brief and team updates | 2,048 |
| Retrieved code and evidence | 6,144 |
| Older structured continuity summary | 2,048 |

Unused space may remain empty. Required content can borrow from optional allocations. The total ceiling wins. Limit team-wide cost separately across all children, retries, model-based compression and retrieval calls. Ten actors each receiving a 2,000-token shared brief consume 20,000 aggregate input tokens before their own work. Track that replication even if the brief is stored once.

## Recall, expansion and compaction

The [local recall command](../releases/inspect.md#recall-a-file-read-from-the-active-turn)
and Rust API scan the returned file reads in one turn, including folded
exchanges. The default selects the active turn. An answer cursor selects
the input to a completed answer. Every lookup rebuilds the view from
the journal. The
[runtime checks](../../packages/kaji-runtime/tests/context.rs) recover a
seven-byte read when the full fold exceeds 6,912 bytes and paginate five
joined reads. They also reconstruct a folded UTF-8 read in pieces of
at most 512 bytes, reject a sibling link and stop after source removal.
The [direct and guest CLI test](../../apps/cli/tests/inspect.rs) checks that each
piece keeps the original evidence ID and file coordinates. A queued
follow-up at the answer's revision cannot use that answer's links.
The [guest test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
keeps an intermediate read out of both search and the model request.
The [exchange command](../releases/inspect.md#read-one-omitted-exchange)
can recover a complete group of calls and replies by position within
a fold. The [CLI test](../../apps/cli/tests/inspect.rs) verifies the exact byte
limit for two searches and rejects a changed source. Runtime tests
compare a selected guest exchange with the original joined results.
The limit bounds the returned messages. Each request still revalidates
all sources in the turn. Cumulative retrieval budgets remain open.

The [literal and term comparison](../../apps/cli/tests/inspect.rs)
uses the same two returned reads from the scripted invalid-input question
in direct and guest modes. Literal `invalid program` misses
`rejects_invalid_program`. Term search for `program INVALID` returns the
same evidence ID, file revision and byte range as a literal search for
the identifier. `invalid extra` spans two different reads and yields no hit.
The paraphrase `invalid input` still misses. These checks cover code
words in one excerpt. They do not measure general retrieval quality or
justify an embedding index.

This covers local retrieval in E. Search across multiple turns, guest memory,
remote reconnect and switching model windows remain open.

**Search in stages.** Start with SQLite metadata indexes and optional full-text search over authorized retained extracts. A query like “why did retries change?” first resolves the task, changed files and exact failure IDs. Return a few short excerpts with provenance, version bindings, match reasons, coverage and an opaque continuation. No hit in a partial index means unknown. Never disclose hidden titles, hit counts or snippets through ranking or coverage.

Proposed guest interface, independent of the final guest language.

```ts
const hits = await memory.recall({
  scope: "task", query: "completion_id", kind: "observation", limit: 3
})
const hit = hits.items.find(item => item.inputs.fixture === "F3")
if (!hit) return { found: false, coverage: hits.coverage }
const excerpt = await memory.expand({ ref: hit.follow, maxBytes: 1400 })
return { evidence: hit.id, excerpt: excerpt.text, truncated: excerpt.truncated }
```

Each follow request binds the source, revision, range, lineage and query scope. Authenticate the actor again, recheck current membership and destination policy, validate the digest and enforce cumulative call, byte and time limits. A reference is never a bearer grant. On mismatch, return an unavailable or stale result and request fresh retrieval. A guest can filter many records locally and return one relevant excerpt. Budget the guest scan separately from the model-visible result.

**Prefer current evidence over persistent guesses.** Use a repository map to find candidate symbols, then read exact lines at the active revision. A renamed file invalidates old location hints until re-resolved. Keep project conventions tied to their source document. Add semantic search only if an evaluation shows missed paraphrases warrant its indexing cost and data exposure. Embeddings need the same isolation, retention and deletion policy as source text.

**Compact at safe boundaries.** Predict pressure before a model turn and after large tool batches. Keep the newest complete groups that fit. Rebuild an older continuation view from typed events on the active branch, honoring omissions and corrections. Retain changed paths, open decisions, verified outcomes, unresolved questions and evidence addresses. Do not classify a tool's prose as a user instruction. Never feed rendered summary prose back into the next summary as ground truth.

Use reversible folds for older ranges. A fold records branch and entry IDs, source versions, owner, visibility and the structured facts used to render it. Expanding a fold reads the authorized originals under a fresh budget. When a source is purged or restricted, invalidate derived text before reuse. If data is no longer available, expose the gap. Paging cold payloads out of RAM, reducing prompt size and deleting data are three independent operations.

**Move safely.** Save the active projection manifest, outstanding inbox cursor and required references in the [handoff checkpoint](continuity.md). An authorized destination can restore the same actor without republishing its history to the team. A remote tools-only worker receives only approved inputs for its job. Recompute the request on a different model or trust boundary. Explain any missing evidence before allowing a weaker continuation. Never depend on provider cache residency for correctness.

## Rust component boundaries

| Service | Responsibility | Boundary to preserve |
|---|---|---|
| `SessionStore` | Read active paths and typed entries at a specific sequence | No silent sibling branch traversal |
| `EvidenceStore` | Publish, supersede, expire and authorize evidence records and artifact ranges | Current grants checked on every read, including cached hits |
| `RecallIndex` | Find candidate source IDs and bounded snippets | Rebuildable and scoped. No authority to change task status |
| `ContextBuilder` | Combine the task brief, actor history and eligible evidence into a request plan | Deterministic given frozen inputs, ranking revision and limits |
| `Compactor` | Produce structured folds and a complete recent tail | One active compaction owner per session |
| `ModelAdapter` | Render protocol-valid groups, measure request size and report usage | Last budget check before transmission |
| `ContextInspector` | Explain inclusion, omission, freshness and cost in the CLI and Hub | Same access checks as original sources |

The [component host](components.md) supplies scoped handles. The [task coordinator](orchestration.md) owns validity of accepted outputs. The mesh transports references. Keep retrieval and projection read-only during prompt construction. A proposal to publish durable memory is a separate audited action, never a side effect of search.

### Inspect and correct memory

Proposed controls should work from the CLI and [Hub](hub.md).

- **What did this actor see?** Show the input breakdown, why each source was chosen, its age and which ranges were omitted. Selecting an item opens the original if permitted.
- **Share with Builder.** Preview the exact extract, audience, expiration and downstream destination. Allow an edited excerpt with provenance. Keep the original private.
- **Correct or dispute.** Attach a newer version, show affected tasks and invalidate dependent projections. Historical user messages remain attributable to their original authors.
- **Forget.** Distinguish hiding a fold, removing an item from automatic recall and purging retained content. Report copies already sent to outside providers and retention limitations. Prevent a later index rebuild from restoring purged material.

## Reuse from Pi and Fabric

| Pinned source | Borrow first | Kaji-specific work |
|---|---|---|
| Pi [session manager](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/session-manager.ts) and [agent loop](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/src/agent-loop.ts) | Active leaf reconstruction, kept-entry boundaries and context transformation before model conversion | Add task and actor visibility rules and a post-conversion budget check |
| Pi [compaction](https://github.com/earendil-works/pi/tree/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/compaction) and [nested call tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/test/compaction-nested-calls.test.ts) | Translate cut points, branch summaries and grouped tool transcripts into conformance cases | Require a complete provider-valid request after every fold |
| Fabric [compaction invariants](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/compaction.md#invariants) and [reconstruction tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/compaction-qa.test.ts) | Deterministic projection from typed history, bounded recent tail, source addresses and one compaction owner | Model-specific budgets and current team evidence bindings |
| Fabric [memory API](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/memory-recall.md) and [lineage privacy tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/memory-lineage-privacy.test.ts) | Recall, outline, expand, bounded guest scans, source-qualified continuations and disposable indexes | Use portable source fixtures to compare against `createMemorySourceClient` in a development harness. Avoid implicit filesystem discovery |
| Fabric [child seeds](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/agents.md#context-inheriting-spawn) and [history paging](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/history-paging.md) | Task, snippet and branch inheritance plus paging inactive data | Add explicit evidence selection, role isolation and independent review |
| Ryan's Fabric fork [range folds](https://github.com/ryan-brosas/pi-fabric/blob/be1805f3f850f3decea51cbb9a5ad012bc233131/src/compaction/fold.ts) | Reversible range selection and ownership | Replace positional assumptions with stable branch-relative IDs. Invalidate affected folds on access changes |

These are reference implementations and fixture candidates. The initial Rust service should run without a Node dependency. Follow the [reuse policy](upstream.md) for imported examples, licenses and attribution.

## Evidence and release gates

The [recorded A test](../../packages/kaji-runtime/tests/context.rs) reopens a
branch, forces two exchanges out of the final request and compares its
bytes with the committed preparation digest. Neither the sibling nor the
irrelevant tool marker survives. The answer cites exactly the final line
and byte range. Expansion restores only the active branch's folded data.
An earlier implementation cited all three reads.

The [work tests](../../apps/cli/tests/work.rs) exercise guest assignments and reviews
where a later read hides the only target excerpt. Both decisions fail
again after restart without a fourth request.

The [recorded B test](../../packages/kaji-runtime/tests/context.rs) stops a
guest after its first lookup and a correction. It reopens the session and
finishes five pairs of joined log reads plus a final read in a second file.
The final 6,912-byte budget folds all five pairs. The test checks the
committed digest, a single correction, one citation and the absence of
the log marker. Three independent rebuilds and expansions return identical
bytes, including every original call ID, result and log excerpt. Removing
the folded file blocks expansion. This exercises the inspection stage of
Fix with recorded responses.

### Delegate seed comparison

[Work review](../releases/work.md#check-what-the-reviewer-receives) uses
a neutral host question for new plans. The [sandboxed regression](../../packages/kaji-runtime/src/fix/work/tests.rs)
rebuilds the pinned reviewer's input and checks for both the lead's private
change description and a separate private question. Only the question
crossed the boundary on legacy plans. A fresh reviewer session alone
did not prevent this.

A local Linux upgrade check used the two-file threshold fixture. The
`129c9d9` test process stopped after the reviewer finished, just before
the parent committed the report. The `30bf730` CLI resumed that plan twice.
Both runs reported the original reviewer session and identical usage.
Reservations stayed at seven in direct mode and five in guest mode.

The [recorded C comparison](../../packages/kaji-runtime/tests/context.rs)
uses one threshold bug, the same grant, a 6,912-byte request limit and
three attempts per measured turn. A fixture checks the exact excerpt
before releasing the answer. Each run also checks the final request digest,
the one citation and its byte range. Three runs per seed on Linux with
all features returned the same totals.

| Input selected by the host | Prepared bytes in the turn | Prior setup bytes | Correct line citations | Expansions |
| --- | ---: | ---: | ---: | ---: |
| Task only | 6,356 | 0 | 1/1 | 0 |
| Task plus an excerpt and the file content digest | 6,665 | 0 | 1/1 | 0 |
| Branch from a requirement | 6,467 | 12,709 | 1/1 | 0 |

The prior setup is a root turn and a sibling with a withheld marker.
Neither the sibling marker nor an earlier answer entered the measured
request. All three scripted answers identified the excluded threshold.
The excerpt was supplied as reviewed task text and the branch shared one
owner. This experiment does not implement independent cross-actor forks
or establish live answer quality or token costs. Those comparisons and
D–E remain open.

```sh
forge test --no-llvm-fallback --locked -p kaji-runtime --all-features --test context comparing_review_seeds -- --nocapture
```

Run the [standalone projection fixture](examples/context.rs) from the repository root with [pinned Prism Forge](verification.md#prism-forge).

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/fixtures/Cargo.toml --target-dir target/fixtures --test context
```

The fixture uses UTF-8 byte limits, immutable test records and caller-supplied selections. It tests that 1,000 unrelated team updates leave the selected prompt unchanged, cross-scope and stale records are excluded, membership changes block expansion, duplicate delivery has stable ordering and oversized optional blocks never split. It also rejects oversized required input. It does not implement a tokenizer, actual search, persistent authorization, branch traversal or model calls. Unchanged prompt size does not imply constant retrieval time.

| Release | Experiment | Required observation |
|---|---|---|
| A • Inspect | Put a unique sentinel in a sibling branch and another inside an irrelevant tool result. Force a context rebuild | Neither appears in the provider request. The cited answer still resolves to the exact source |
| B • Fix | Fold the same long session repeatedly with a mid-session user correction, nested tools and a large log | No orphaned results, no summary drift on identical input and no lost active correction. Expansion returns the original range |
| C • Delegate | Compare task-only, selected evidence and branch seeds on the same bug | Report answer quality, citation accuracy, total input cost and number of expansions. Independent reviewers see no withheld rationale |
| D • Collaborate | Fan out to 1, 5 and 20 actors. Add duplicate reports, contradictory findings, a superseded patch and a revoked member | Unrelated activity leaves an unaffected actor's rendered input stable. New direct evidence appears once. Revoked content is absent from future renders and searches |
| E • Recover | Drop caches, rebuild the index, reconnect on a phone and move the session to a smaller model window | Required evidence remains accessible or the handoff explicitly pauses. No old branch, purged source or previous approval resurfaces |

### Actor context on a local board

For D, the [CLI test](../../apps/cli/tests/fix/team.rs) sends addressed messages
to 1, 5 and 20 peers. It checks one delivery after an identical retry,
byte-stable output during other peers' traffic, conflicting statements
from different senders and exclusion after revocation. The [board tests](../../packages/kaji-runtime/src/fix/team/tests.rs)
replace a rejected patch within the same claim, check the reviewer's
current request and bound whole messages after JSON escaping. An
[open MCP client](../../apps/cli/tests/mcp/team_reader.rs) loses access on revocation.
The [rendered context](../releases/team.md#render-a-members-context)
is an operator or pinned client read. Automatic model input, cross-host
delivery and measured fan-out costs remain open.

Benchmark against full transcript sharing and task-only delegation on identical snapshots with the same model and root budget. Record per-turn input and p95 request size, total team tokens including retries, model calls triggered by messages, evidence retrieval latency, omitted required facts, stale citations, task success and cost per accepted fix. Count cached tokens separately. Treat unauthorized disclosure and false acceptance as release blockers even if average cost improves.
