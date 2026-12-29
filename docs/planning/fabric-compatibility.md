# Pi Fabric behavior in Kaji

The upstream reference is [Pi Fabric `da33bf1`][pin]. Kaji coverage starts
from [the initial audit at `91b6e0d`][base] and follows the linked tests.
Comparisons use source and test assertions unless a run is explicitly listed.
**Match** covers only the named behavior. **Different** identifies a changed
contract. **Unsupported** means a guest cannot request the operation.
**Unverified** means the implementation still needs the indicated evidence.

Kaji defaults to [offline text replay](../../packages/kaji-runtime/src/fabric.rs).
With `inspect` enabled, a model can investigate a checkout using direct
tools or a checked Rust program. The [team scenario](../../apps/cli/tests/fix/team.rs)
joins a recorded proposal, peer claims, verification and review through
separate CLI commands. The [work session](../releases/work.md) lets
a model choose a target, direct the editor and request an independent
review. The host fixes the test command and the allowed files.

The [offline Pi pilot](external-agents.md#pi-with-fabric) ran the published
Fabric extension inside Pi. Kaji tracked delivery over RPC. Fabric executed
the TypeScript programs, including one that threw an error.

## Inside a model turn

| Fabric behavior | Kaji evidence | Next comparison |
| --- | --- | --- |
| [Program inputs][args] and [repeat guard][repeat] | **Match** for string payloads and consecutive repeats within one turn. [Six map encodings](../../packages/kaji-runtime/src/guest/tests.rs) and [eleven repeat decisions](../../packages/kaji-runtime/src/journal/turn/repeat.rs) matched Node 24 runs at the pin. Warnings begin at three. Kaji rejects the entire batch containing the sixth call. | The [saved-program CLI](../releases/program.md#bind-named-inputs-to-a-saved-program) accepts a plain map and pins unused keys too. See [repeat counter lifetime](#repeat-counter-lifetime) for the scope difference. Kaji rejects duplicate keys or both field names and applies its own [input limits](../releases/program.md#named-strings-in-a-guest-request). |
| [TypeScript][ts] and [Python][py] programs | **Unsupported.** [Saved programs](../../apps/cli/tests/program.rs) use the bounded [Rust language](guest-release-a.md). Both compatibility kernels are deferred. | The [typed path example][typed-path] uses a named input for one Pi read. The [Rust translation of the file lookup](../../packages/kaji-runtime/src/guest/execute.rs) checks the returned text and records two operations, an exact find and a read. [A missing key](../../packages/kaji-runtime/src/driver/guest_tests.rs) blocks even an earlier valid lookup. The driver records zero nested file actions and no evidence. The upstream expectations come from source. |
| [Type checking][type] before effects | **Match** for rejecting invalid source before dispatch. [Driver tests](../../packages/kaji-runtime/src/driver/guest_tests.rs) reject recursion and invalid loop bounds before the first read. | A wrong read count in the second `join2` lane highlights that argument. The driver checks zero nested file actions and no evidence, including the earlier searches in the block. Compare the upstream diagnostic separately. |
| [Model-authored tool calls][tools] | **Match** for independent composition. The [Zro runs](PROGRESS.md#model-authored-zro-evaluation) checked submitted source against the compiled image and compared the changed line across both modes. [Corrections](../../packages/kaji-runtime/src/driver/streaming_tests.rs) require a new model response. | Compare return values on larger repositories with multiple independent defects. |
| [File tools][pi] | **Different.** [Three actions](../../packages/kaji-runtime/src/actions/mod.rs) cover find, literal grep and read under grants. [Direct and guest evidence tests](../../packages/kaji-runtime/src/driver/guest_tests.rs) compare pages. Guest [`ls`](guest-release-a.md#listingv1) derives names from complete Find receipts under exact file grants. Directory traversal outside those grants, image reads and hashline anchors remain unsupported. | See the [directory comparison](#directory-comparison), [line comparison](#line-comparison) and [duplicate comment test](../../apps/cli/tests/program.rs). [Bounded match lists](guest-release-a.md#matchesv1) agree with direct Kaji dispatch for three hits and refuse incomplete pages. [Continued reads](guest-release-a.md#continuationsv1) match direct Kaji offsets on a split UTF-8 line. Compare pagination against the pinned upstream separately. |
| [Parallel calls][pair] and [fan-out][fan] | **Match** for results in input order. Each Kaji `join2` accepts two read-only requests. The [recovery comparison](#recovery-comparison) covers both receipt orders. | **Different** for [paired failures](#paired-failures) under `Promise.all`. Compare host billing separately. |
| [Durable execution][journal] | **Different.** Fabric replays QuickJS calls. [Kaji](../../packages/kaji-runtime/src/guest/execute.rs) restores checked frames and revalidates evidence. [Uncertain model requests](../../apps/cli/tests/inspect.rs) cannot resend. | [Ten recovery decisions](#recovery-comparison) matched. Compare long-running handles separately. |
| [Output limits][budget] and [compaction][fold] | **Different.** [Projection](../../packages/kaji-runtime/src/context/project.rs) omits whole earlier exchanges. [Expansion](../../packages/kaji-runtime/tests/context.rs) rechecks grants. No guest memory or compaction provider. | [Projection tests](../../packages/kaji-runtime/src/context/project.rs) require a warning when a fold hides a rejected batch or guest error. Error text stays out of the warning. The expansion test withholds revoked excerpts. Tracking whether a later action resolves each error is still open. |

### Repeat counter lifetime

Kaji counts identical calls in the [current turn](../../packages/kaji-runtime/src/journal/turn/repeat.rs).
The [driver tests](../../packages/kaji-runtime/src/driver/guest_tests.rs)
exercise six attempts in one turn and three calls in each of two turns.
The first sequence stops before the sixth dispatch. The second completes
all six calls, even when both questions use the same session and program.

Fabric creates its [guard with the tool][guard-owner] and [checks it before
execution][guard-check]. Reusing that tool instance across a turn boundary
would keep the count. The pinned source alone does not establish when a
host rebuilds the tool. Compare host lifetimes and failed executions separately.

## Effects, delegation and extensions

| Fabric behavior | Kaji evidence | Next comparison |
| --- | --- | --- |
| [Permissions and approvals][approval] | **Different.** The operator grants exact files. A [denied Inspector call](../../packages/kaji-runtime/src/actions/workspace_tests.rs) consumes one call and reads zero bytes. [Guest file lookup](../../apps/cli/tests/program.rs) outside the grant spends one find, reads zero bytes and returns `missing_file`. A batch rejected before dispatch spends no nested file actions. [Fix approvals](../../apps/cli/tests/fix.rs) bind a specific proposal and command. | [Work](../../apps/cli/tests/work.rs) and [draft](../../apps/cli/tests/fix/author.rs) tests withdraw a pending approval, reopen the session and refuse a late authorization. Compare upstream cancellation after dispatch separately. |
| [Component activation][components] | **Different.** [Compiled factories](../../packages/kaji-runtime/src/composition.rs) bind the workspace and model at startup and unwind on cancellation. Changing the profile requires a new owner. | The [activation tests](../../packages/kaji-runtime/src/composition.rs) cancel a pending factory and check that it releases the earlier dependency. Compare upstream visibility and cleanup order separately. |
| [Edit and write][edit] | **Unsupported** in guest code. The [work session](../releases/work.md#plan-several-edits-in-one-file) uses a separate editor. Both live modes exported the same single-edit patch. [Recorded work tests](../../apps/cli/tests/work.rs) and standalone [edit batches](../releases/author.md#review-multiple-edits-in-one-file) cover several replacements in one file. [Standalone](../releases/author.md#review-edits-to-several-files) and [delegated](../releases/work.md#plan-edits-across-several-files) file groups cover two to four targets in one request. Only recorded models have exercised these groups. [Standalone](../releases/author.md#propose-a-new-file) and [delegated creation](../releases/work.md#plan-one-new-file) export a patch for one operator-named file after verification. Recorded tests check exact bytes, ignored-file collisions, board approval and [restart](../../packages/kaji-runtime/src/fix/work/tests.rs). [Tests](../../apps/cli/tests/fix/author.rs) cover interruption, overlapping ranges and denied scope changes. | Compare approved creation and ambiguous edits with the pinned upstream. Live creation and multi-file runs remain open. |
| [Bash and PowerShell][shell] | **Unsupported** in guest code. [Verification](../../packages/kaji-runtime/src/fix/runner/tests.rs) runs operator-approved commands on isolated copies. | Compare nonzero exit, clipped output, timeout and descendant cleanup. |
| [Agent spawn, wait and handoff][agents] | **Different.** A [local task](../../apps/cli/tests/work.rs) delegates a model review under a pinned identity, reopens it and consumes the report. Guest programs cannot launch arbitrary children. | Compare nested delegation, cancellation and role handoff. |
| [Mesh topics][mesh] and [actors][actors] | **Different.** [Team boards](../../packages/kaji-runtime/src/fix/team.rs) record tasks, claims and messages. [Peer tests](../../apps/cli/tests/peer.rs) cover recipient-specific cursors. An [operator-authorized watcher](../releases/review.md#watch-for-one-future-message) runs one local guest review for the next message from a named sender. | [Peer tests](../../apps/cli/tests/peer.rs) restart between storage, processing and one reply. Duplicate requests replay the same receipt. The [local handoff](mesh.md#delivery-gates) survives four process cuts. Compare automatic model turn delivery and external handoff separately. |
| [Runner ownership][runner] | **Different.** [Local jobs](../../apps/cli/tests/job.rs) launch one worker across a lost reply and retry. The [remote helper](../../apps/cli/tests/remote_job.rs) also launches one worker when the same request is retried after a lost reply over local pipes. An unconfirmed reservation stays uncertain. [Lease tests](../../packages/kaji-runtime/src/fix/lease/tests.rs) simulate a provider. | Repeat across an SSH disconnect on a prepared host. Live VPS qualification remains deferred. |
| [Provider discovery][discovery] and [dynamic types][dynamic] | **Different.** The host lists [guest expressions](../releases/import.md#use-a-declared-string-field) for permitted tools. A saved program can request one approved search term as text or a declared string field. [CLI tests](../../apps/cli/tests/import.rs) exercise both forms and reject a changed schema before dispatch. | A separate [discovery program](../releases/import.md#search-an-approved-catalog) can search authorized aliases and inspect string fields. It cannot dispatch a tool. Compare removal during an active model session and declarations for richer schemas. |
| [Nested programs and extensions][extensions] | **Different.** The host selects [saved programs](../releases/program.md) and [review skills](../releases/review.md). General extension loading and nested guest runs are unsupported. | [Replacement during a call](../../apps/cli/src/mcp/profile.rs) withholds the result. [Discovery tests](../../apps/cli/tests/mcp.rs) check that restoring a missing file cannot revive the same connection. Compare nested execution separately. |
| [Optional Fovea and Contour adapters](upstream.md#first-imports-to-evaluate) | **Different.** [Installed checks](../releases/adapters.md#installed-tool-checks) covered an R map and staged JavaScript review. [Tests](../../apps/cli/tests/adapter.rs) reject a changed tool or source, a wrong baseline and missing or repeated paths. | Fovea needs an external parser for JavaScript. Contour needs a standalone build and can omit unsupported languages. Qualify each installed bundle and verify findings separately. |

## Directory comparison

A local experiment compared [Pi ls at 8af3093][pi-ls] with the Kaji
inspect guest at `811739d`. Node 24.22.3 ran Pi's tool definition with
its filesystem, path and truncation helpers. The harness omitted schema
construction, the renderer and the agent wrapper. It used the default
filesystem operations, the en-US locale and eight synthetic trees. Kaji
ran each `ls` as a saved program with explicit file grants. Compare the
names in Pi's text lines with the strings returned by the Rust block.

| Case | Pi | Kaji |
| --- | --- | --- |
| Root with one file and two directories | `alpha`, `src/`, `src2/` | Same |
| Nested directory with two files in one subdirectory | `main`, `nested/` | Same |
| 32 granted files | `file-00` through `file-31` | Same |
| Mixed case | `a`, `dir/`, `Z` | `Z`, `a`, `dir/` in byte order |
| One ungranted sibling | `private`, `public` | `public` |
| Missing directory | Path error | Empty list |
| Empty directory | Text notice | Empty list |
| Requested dotfile | Includes `.txt` | Workspace denies the grant before execution |

The [Rust tests](../../apps/cli/tests/program.rs) enforce grant filtering and the
32-file bound. An empty projected list says nothing about ungranted files.
This comparison covers the local tools only. The full Pi client, larger
listings and alternate locales remain untested.

## Line comparison

The pinned [Pi read implementation][pi-read] ran under Node 24 using both
its buffer and stream selectors and the original truncation helper. On
ten in-range cases, Kaji's saved Rust programs selected the same content
from the shipping example, UTF-8 text and a 101-line file. Six Kaji pages
also included the terminating newline that Pi removes between selections.
Kaji retained the exact source bytes and offsets in all ten cases.

Both rejected an offset beyond the file. After a final newline, Pi counts
a trailing empty line and Kaji denies an offset at the exact end of the
file. The check covered text selection only. Pi's display notices, images
and larger output limits were outside the comparison.

## Paired failures

**Kaji waits for both read results.** To preserve that behavior in Fabric,
use `Promise.allSettled` and visit results in input order. With `Promise.all`,
the first rejection can stop the other read. A different error can reach
the caller when the second read fails first.

The [Fabric exception test][abort] fails in guest code. A separate offline
comparison failed the host reads themselves. Both programs searched for
`fn replay(` and `fn runs_example(`, then requested three lines per hit.
The synthetic host waited for both reads to start before releasing either.
The left fault was `Denied` and the right fault was `Stale`.

| Faults | First read released | Fabric with `Promise.all` | Fabric with `allSettled` and the Kaji example |
|---|---|---|---|
| Left | Left | Denied, right stopped | Denied, right page available |
| Left | Right | Denied after right succeeded | Denied, right page available |
| Right | Left | Stale after left succeeded | Stale, left page available |
| Right | Right | Stale, left stopped | Stale, left page available |
| Both | Left | Denied, right stopped | Denied, no read page |
| Both | Right | Stale, left stopped | Denied, no read page |

The [pinned QuickJS runtime][host] ran under Node 24.22.3 with TypeScript
6.0.3 and QuickJS Emscripten 0.32.0. The second read could finish on the
next event loop turn unless its abort signal arrived first. Ten repetitions
of all twelve cases agreed. Each case entered both host reads once.
`allSettled` logged any successful result before throwing the first error
in input order. Fabric returned a runtime error and no result value in all
cases. This run used no execution journal or billing layer. It establishes
neither durable retention nor a Fabric charge count.

An offline run of [Kaji's guest executor](../../packages/kaji-runtime/src/guest/execute.rs)
at `703faf4` used the [MIXED block](../../packages/kaji-runtime/src/guest/vm/tests.rs)
and a test filesystem. Each case charged two searches and two reads,
entered each read once and cleared the reservation. The block returns
the first error in input order. Any successful read remains in evidence.
The VM test restores the frame after each read receipt. The separate
[dispatcher test](../../packages/kaji-runtime/src/actions/dispatch/tests.rs)
uses one setup search and checks each worker entry and both charges.
A denied read spends no bytes. The stale read spends its bytes before
the revision mismatch surfaces.

## Recovery comparison

A Node 24 run of the pinned [Fabric execution journal][journal] and Kaji's
[guest restart test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
compared two independent reads followed by a nonrepeatable action.
Both read completion orders were tested at five cuts. With zero, one or
two read receipts, both journals retained the same results and allowed
only the outstanding work. Both stopped on an unconfirmed action and
preserved a completed action. The Rust test also counted actual model
dispatches. The comparison uses Fabric's journal API without QuickJS and
Kaji's recorded provider. Storage formats differ.

The [Kaji owner test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
kills the process after both reads finish and only one receipt commits.
It tries each receipt first. On restart, the owner rechecks evidence and
receives a stop request. The saved state retains the first page, the other
read's reservation and all four call charges.

The test counts entries into the read action. Each read runs once before
the crash. Neither runs during the interrupted resume. Only the read without
a receipt runs again on the next resume. The test checks bytes charged for
revalidation and both results in input order.

A separate offline test replayed the live guest responses on a 53-file
shipping repository with 48 invoices. After a forced process exit at
`verified`, the release CLI resumed delegated review and exported the same
patch after acceptance. The lead, editor and test journals stayed unchanged
during resume. A process trace showed no network connection or test launch.

### Owner stop during paired reads

The [Kaji owner test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
and the pinned [QuickJS runtime][host] with its [execution journal][journal]
agreed on which reads to repeat. Both workers entered before the stop.
Each case ran twice, with the unfinished workers waiting before or after
file access.

| Finished before stop | Bytes if interrupted before file access | Bytes if interrupted after file access | Reads on explicit resume |
| --- | ---: | ---: | --- |
| Neither | 0 | 6,755 | Both |
| `src/main.rs` | 2,550 | 6,755 | Only `tests/cli.rs` |
| `tests/cli.rs` | 4,205 | 6,755 | Only `src/main.rs` |

These counts cover the first pair of attempts on the two fixture files.
Kaji also charges searches and evidence checks. The Node 24 fixture
counted bytes in two local host callbacks under `Promise.all`.
An abort signal stopped the run. Reopening the journal served each
finished read and called the host for the rest. Twenty repetitions of
each case returned both excerpts in input order after resume. Fabric
billing and remote cancellation remain open.

Run `forge test --no-llvm-fallback -p kaji-runtime --features guest owner_stop_retries`
on Linux. Kaji also stops the retries, resumes again in the same owner,
and checks every byte charge. The original two searches and two reads
still cost four logical calls. A terminal tool error keeps its receipt.
An interrupted attempt leaves the request pending until explicit resume.

## Evidence for an integrated pass

Run both implementations on the same synthetic tree with equivalent grants.
Record source, ordered requests, approvals, receipts, file changes, final value
and stop reason. Normalize generated IDs and timing only. Keep failures and
unknown charges visible. Check a fresh model task separately. One session
should own the investigation, delegated report, proposed change, approved
test and final patch across a restart. Count provider sends and actual process
launches to detect duplicates.

[pin]: https://github.com/fabric-runtime/pi-fabric/tree/da33bf1852f9adc29e4a7c9436a2f0303f08d223
[base]: https://github.com/ryan-brosas/kaji/tree/91b6e0de29373e8eb705aace96c5c8e12f5dff70
[args]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/fabric-exec-arguments.ts#L50-L73
[repeat]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/repeat-guard.ts#L3-L38
[guard-owner]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/fabric-exec-tool.ts#L161-L172
[guard-check]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/fabric-exec-tool.ts#L888-L903
[ts]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/architecture.md#L3-L14
[py]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/monty-bridge.ts#L14-L37
[typed-path]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/quickjs-runtime.test.ts#L808-L831
[type]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/type-checker.test.ts#L174-L181
[tools]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/architecture.md#L84-L92
[pi]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/providers/pi-tools-provider.ts#L93-L111
[pair]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/quickjs-runtime.test.ts#L135-L160
[fan]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/quickjs-runtime.test.ts#L213-L234
[abort]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/quickjs-runtime.test.ts#L619-L661
[host]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/quickjs-runtime.ts#L1608-L1640
[journal]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/exec-journal.ts#L25-L35
[budget]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/output-budget.ts#L6-L24
[fold]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/compaction-qa.test.ts#L152-L197
[approval]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/approval-controller.test.ts#L37-L55
[components]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/component-laws.test.ts#L53-L135
[edit]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/pi-tools-provider.test.ts#L408-L470
[shell]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/pi-tools-provider.test.ts#L280-L339
[agents]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/agents.md#L23-L56
[mesh]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/skillsets/typescript/fabric-exec/references/mesh.md#L15-L24
[actors]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/architecture.md#L157-L166
[runner]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/runner-adapters.test.ts#L216-L277
[discovery]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/architecture.md#L50-L67
[dynamic]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/dynamic-guest-types.ts#L209-L252
[extensions]: https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/architecture.md#L13-L29

[pi-ls]: https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/ls.ts#L52-L175
[pi-read]: https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/read.ts#L132-L230
