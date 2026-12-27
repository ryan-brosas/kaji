# Fabric compaction and addressable memory

Design proposal · [Context and evidence](context.md) · [Prompt caching](prompt-cache.md) · [DeepSeek continuation](deepseek-provider.md)

**Use Fabric's deterministic, model-free compaction as Kaji's default.** The session journal preserves the original record. The model sees a bounded reconstruction of older work, followed by a recent slice of the actual dialogue. An actor can retrieve exact authorized detail when a short entry is insufficient. No summarization request, additional model credential or warm provider cache is required.

## What to port

| Fabric reference | Kaji adaptation |
|---|---|
| [Compaction invariants](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/compaction.md#invariants) | Rebuild from typed entries on the selected branch. Keep earlier summary strings out of the input |
| [Live cut and closure](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/compaction.md#live-cut-and-closure) | Choose a recent suffix from the current live window. Keep call and result groups indivisible |
| [Advisory and committed steps](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/programmatic-compaction.md#advisory-and-committed-steps) | Record requests immediately. Let the active driver commit only at a safe boundary |
| [Memory and recall](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/memory-recall.md) | Resolve stable source addresses through Kaji's session and evidence stores. Treat indexes as disposable |
| [Reconstruction QA](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/compaction-qa.test.ts) and [lineage privacy tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/memory-lineage-privacy.test.ts) | Translate scenarios into deterministic Rust fixtures with branch, permission and deletion checks |

DSH's [summarizer](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/compaction/compaction-basic/README.md) optimizes an extra inference by replaying a familiar prefix. Kaji can benefit from stable prefixes on normal requests while using Fabric's local reconstruction for every compaction. If an actor explicitly asks for a narrative handoff, store that as a sourced artifact with its own cost and audience. It never becomes authoritative compaction input.

## Keep two views of history

- **Live window.** Start from the previous fold and its kept suffix. Choose the next cut only among eligible boundaries in the live conversation. This prevents a later fold from reviving old rendered material.
- **Cumulative source.** Walk the active parent chain from the original entries to the proposed cut. Apply branch-specific omissions, replacements, superseding decisions and current visibility rules. Project facts from the complete eligible source prefix. Previous rendered summaries contribute zero facts.

A branch inherits only its selected ancestry and explicitly granted evidence. A team lead can retain a child's published test result without acquiring its private transcript. On access loss, rebuild dependent views before the next request. Retention and deletion policy still applies to raw sources.

## Pressure and budgets

Check before inference and after a settled tool batch. A user, actor or workflow may request a fold, but a single session owner schedules it. Record a pending request during inference, an unresolved tool batch or a suspended guest join. Use an already bounded tool result and retain the exact artifact separately. Waiting for compaction must never interrupt settlement or consume another tool ticket.

For the initial Kaji experiment, take Fabric's 65% occupancy ceiling, 20,000-token recent-tail limit and 32 KiB UTF-8 projection limit as **upper bounds**. Calibrate against the actual adapter. These values are tunable and independent. A byte ceiling alone cannot enforce a token budget.

```text
input_limit = window - output_reserve - uncertainty
after_fold  = min(input_limit, floor(window * 0.65), floor(before * 0.95))
tail_limit  = min(20000, after_fold - fixed_input - projected_history)
```

Use checked arithmetic. `before` includes the candidate request's entire input. `fixed_input` includes instructions, schemas, framing, current user constraints and mandatory evidence counted once. Compute the remaining budget from the actual rendered projection for each candidate cut. If fixed content exceeds the fold target, reduce optional content first. A manual fold may decline to run when it cannot shrink a request that fits. If mandatory content exceeds the actual input limit, stop before inference and explain what cannot fit.

For a 32,768-token model, 6,144 output reserve and 2,048 uncertainty leave 24,576 input tokens. A 26,000-token candidate needs relief. The target after compaction is at most 21,299. With 8,192 fixed tokens and a 2,048-token reconstruction, at most 11,059 tokens remain for complete recent groups. A 10,700-token legal suffix fits. Leave the spare 359 tokens unused.

Trigger on insufficient headroom, a configured per-model threshold or an explicit request. Keep warning bands separate from automatic triggers. An observed overflow overrides an optimistic catalog estimate. For a confirmed rejection, shrink once using the observed size, remeasure and follow the [retry policy](providers.md#retry-and-fallback-policy). A cache hit still occupies the full input window.

## Fold one branch

1. **Freeze.** Pin session, actor, branch leaf, journal cursor, writer epoch, policy revision, audience, model binding, estimator and projection version. Deduplicate concurrent intents. Recheck that there are no unresolved effects at the cut.
2. **Find legal boundaries.** Build spans from typed assistant tool calls to all matching results, including nested operations and reverse completion order. Merge overlapping spans. Also respect the adapter's conversation and continuation requirements. Reject malformed histories for reconciliation.
3. **Project.** For a proposed boundary, normalize older typed entries. Preserve attributed user instructions and corrections, outstanding decisions, explicit carry-forward focus, operation status, verified file changes, unresolved failures and stable evidence addresses. Respect current versions and supersession. Do not infer success or instructions by pattern matching tool prose.
4. **Bound.** Rank by required status, declared focus and recency with stable source-ID tie breaks. Render bounded sections in canonical order. Preserve omission counts and address ranges within the authorized view. Keep original words for required user constraints. Drop optional details as whole records.
5. **Fit.** Select the largest eligible recent suffix within the ceilings. If no nonempty suffix works, try a fully folded settled history with mandatory material intact. If the provider requires a new request history, use the [continuation rules](deepseek-provider.md#compaction-and-switching). Never cut an open group just to fit.
6. **Commit.** The session writer checks the frozen head, epoch, binding, audience and policy again. Commit one marker, source ranges, first kept entry, projection digest, omission map, measured sizes and reason atomically. Discard stale work. A lost acknowledgment requires lookup of the original intent. No source event is rewritten.
7. **Render again.** Encode for the selected provider and remeasure. Preserve the unchanged instruction and tool prefix. Record a new history projection revision. Any private adapter state that cannot legally survive the cut must stay out of the new request.

### A concrete cut

```text
E10  user asks to fix reconnects
E11  assistant requests lookup A and lookup B
E12  result B
E13  result A
E14  user corrects the target branch
E15  assistant requests edit C
E16  receipt C, file delta D7
E17  user asks to run tests
```

A cut before E13 would separate A from its result. A cut before E14 can represent E10–E13 structurally and keep the correction, edit pair and latest request together. The next fold reconstructs E10 onward from authorized records. If E14 is now outside the tail, its correction remains mandatory. Receipt C and D7 are evidence of an edit, never an instruction to repeat it.

## Carry forward an explicit focus

Adapt Fabric's [carry-forward focus](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/programmatic-compaction.md#carry-forward-focus). A short, attributed focus such as `reproduce on fixture F3 before changing retries` can survive several folds. Store it as a versioned record with an owner, scope, source entry and expiry or clearing event. Only the authorized owner can replace or clear it. Reject stale updates by revision. Treat agent-supplied focus as an advisory hint below user instructions and policy. Clear it on task closure and avoid copying it into unrelated child sessions.

Expose pressure, pending intent, last committed cut, retained-tail size, omitted ranges and focus revision to authorized inspectors. Report why a fold was deferred or rejected. An inspection must never schedule compaction or expose hidden sources.

## Memory after compaction

| Operation | Purpose | Enforcement |
|---|---|---|
| `memory.outline` | Navigate a selected session by bounded sections and ranges | Scope to the authorized branch and audience |
| `memory.recall` | Return ranked snippets, match reasons, coverage and follow references | Filter before ranking. A miss on an incomplete index is inconclusive |
| `memory.expand` | Read exact text or an operation by stable address | Reauthorize the source, verify revision, digest and lineage, then page under byte limits |
| `memory.walk` | Let a metered guest scan and reduce approved records locally | Bound scanned records, fuel, time and returned bytes independently |

Use the [existing memory boundaries](context.md#memory-boundaries). A compaction marker never promotes a session observation to project memory. A follow reference carries no authorization. The model can expand receipt C to inspect the exact patch without inserting the rest of the old conversation. If C expires, return an explicit gap and invalidate dependent text. If indexing fails, compaction and authorized direct expansion must still work from retained sources.

## Acceptance checks

- Fold an identical branch twice from the same pinned inputs. Require byte-identical rendered output and zero provider calls. Repeat after deleting the derived index.
- Compare a sequence of folds with direct reconstruction at the final cut. Inject an old summary with a false claim. Neither path may include that claim.
- Generate interleaved parallel calls and results. No accepted cut may separate either half. Unsettled and uncertain effects must block unsafe folding.
- Revoke a shared source, fork a sibling and change a file revision. Verify that hidden text, identifiers and counts cannot reappear through caches, indexes, summaries or continuations.
- Crash before and after marker commit, then move workers. Verify one effective fold, unchanged tool receipts and a provider-valid request. Track exact-evidence recovery, omitted required facts, size reduction and latency independently of provider cache hits.
