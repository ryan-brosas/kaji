# Planning progress

[Backlog](BACKLOG.md) · [Architecture decisions](DECISIONS.md) · [Delivery sequence](release-a.md)

## Delivery coverage

[Release gates](delivery.md#incremental-product-releases) describe the target.
These are the workflows available today. Replay is still the default.
**Inspect stays opt-in pending operator review.**
The [gate audit](ROADMAP.md#delivery-gate-evidence) separates tested paths
from the design experiments for each delivery milestone.
The [eight failure scenarios](delivery.md#scenarios-that-must-fail-safely)
link to the corresponding Rust tests and identify which still use a
simulated provider or transport.

| Release | Available | Still open |
| --- | --- | --- |
| A · Inspect | [Direct and guest sessions](../releases/inspect.md), explicit file grants, interruption and recovery. [Guest programs](guest-release-a.md#implemented-profile-limits) support bounded loops, named data, helpers, shared borrows, inline map/filter, [fold](guest-release-a.md#foldsv1), [continued reads](guest-release-a.md#continuationsv1), [granted directory listings](guest-release-a.md#listingv1) and [multi-hit searches](guest-release-a.md#matchesv1). | A7 captured stream replay, A9 acceptance, target storage performance and reconciliation of earlier live usage |
| B · Fix | [Model proposals](../releases/author.md), [delegated multi-file review](../releases/work.md#plan-edits-across-several-files), [private patch alternatives](../releases/fix.md), withdrawal of pending plan and draft approvals, isolated tests, [accept or discard](../releases/work.md#accept-or-discard) and [local job stop](../releases/job.md#stop-a-local-job). [Skills](../releases/review.md#select-a-review-skill), [reversible context folds](../releases/inspect.md#inspect-a-folded-model-context-from-the-cli) and [question branches](../releases/inspect.md#branch-from-an-answer) | Multi-file edits have recorded coverage only. The editor must change every disclosed target and each changed range must fit the review budget. Branches share one authorized owner. [Live evaluation](#model-authored-zro-evaluation) covers synthetic repositories. |
| C · Delegate | [Work tasks](../releases/work.md) delegate candidate review with a [neutral prompt](../releases/work.md#check-what-the-reviewer-receives). [Named reviewers](../releases/review.md) support narrowing, local assignment history, cancellation and one durable report. [MCP review](../releases/mcp.md#queue-a-review-for-the-operator) supports synchronous execution or a queued request for the operator. Both recover receipts after adapter death. A [foreground watcher](../releases/review.md#watch-one-queued-review) can run one queued review and recover a committed report after restart. [SSH review](../releases/remote.md) uses an operator-prepared assignment. | Separate VPS qualification is deferred. |
| D · Collaborate | [Team board](../releases/team.md), [member action pages](../releases/team.md#trace-one-member), [future assignments](../releases/team.md#assign-future-work), [shared request and cost limits](../releases/team.md#share-a-model-budget) and [board approval before testing](../releases/work.md#require-board-approval-before-testing), filtered SSH inboxes, competing claims and [independent review](../releases/team.md#require-independent-review) of a tested patch, plus [integration of two completed tasks](../releases/team.md#integrate-completed-tasks) | The host controls bindings and delivers the [review snapshot](../releases/team.md#export-review-evidence) privately. Raw test logs stay on the host. [Shared approval limits](../releases/team.md#limit-team-verifications) cover board-authorized test pairs. Host-wide resource limits, automatic conflict routing and reconciliation of actual model charges remain open. Cross-host deployment remains unqualified. |
| E · Run unattended | Rust hosts can read [one bound Herdr screen](../releases/herdr.md). [One scripted session](../releases/daemon.md) survives client loss. [A foreground supervisor](../releases/work.md#watch-several-proposals-on-one-board) or [a host timer](../releases/work.md#resume-approved-work-on-a-timer) can resume several recorded tasks after board approval. [Detached jobs](../releases/job.md), [SSH job recovery](../releases/remote.md#verify-a-prepared-fix-on-an-existing-host) and [lease recovery](../releases/leases.md) distinguish missing exports, unconfirmed cleanup and pending invoices | [Automatic discovery and scheduling without a host timer](daemon.md#local-evidence-for-gate-2) remain open. The operator supplies the provider and can choose [one local export](../releases/leases.md#keep-one-local-artifact) or a separate artifact store. Live expiry, teardown and billing still require provider-specific qualification. |
| F · Extend | [Built-in Inspector](../releases/inspect.md#grant-one-report-to-a-rust-session), [terminal panel](../releases/inspect.md#inspect-repeated-events-in-the-terminal), [read-only Hub](../releases/hub.md), [stdio session queries](../releases/session-protocol.md), [saved programs](../releases/program.md), [read-only team MCP](../releases/mcp.md#observe-one-team-peer), [one-message grants and receipts](../releases/mcp.md#authorize-one-local-message), [MCP profiles](../releases/mcp.md#register-a-group-of-programs-and-prompts), [bound MCP inputs](../releases/import.md#use-a-lookup-as-program-input) and [recoverable conditional lookups](../releases/import.md#recover-a-conditional-lookup), [offline Responses and Messages replay](../releases/recordings.md), alternative model profiles, [optional CLI adapters](../releases/adapters.md), [Codex turn observation](../releases/codex.md) and [Pi RPC delivery](../releases/pi.md) with a scripted peer and [offline pilots with plain Pi and Fabric](external-agents.md#offline-pi-pilot) | Replacement covers local Inspector grants and saved program catalogs on one stdio connection. Network MCP, arbitrary plugins and other client installations have separate gates. |

## Offline release checks

The [release A checklist](release-a.md) and [delivery gates](ROADMAP.md#delivery-gate-evidence)
define the full acceptance criteria. This table selects one required
regression per stage. [CI](../../.github/workflows/ci.yml) checks each name
against the linked Rust source and the all-features test output. Update
the evidence when moving a test. Planning fixtures run separately and
cannot satisfy these checks.

| Gate | Required offline test | Evidence boundary |
| --- | --- | --- |
| A1 | [`replay_preserves_identity_and_distinguishes_positions`](../../packages/kaji-runtime/tests/session_contract.rs) | Separate command identity, revisions and cursors on replay. |
| A2 | [`composition::tests::cancellation_unwinds_pending_setup_and_its_dependency`](../../packages/kaji-runtime/src/composition.rs) | Reject invalid [compiled bindings](components.md#compiled-session-bindings) before writer startup and unwind the fixed factory pair on cancellation. General plugin graphs remain a proposal. |
| A3 | [`journal::restart_tests::second_process_can_inspect_but_cannot_write`](../../packages/kaji-runtime/src/journal/restart_tests.rs) | Allow an observer while fencing a second writer. |
| A4 | [`actions::workspace_tests::linux::shuffled_git_tree_scopes_hits_and_rejects_drift`](../../packages/kaji-runtime/src/actions/workspace_tests.rs) | Check grants and source drift in a real local Git tree. |
| A5 | [`driver::streaming_tests::rejected_turns_never_dispatch_even_a_valid_sibling`](../../packages/kaji-runtime/src/driver/streaming_tests.rs) | Reject the entire scripted response before dispatch. |
| A6 | [`driver::guest_tests::owner_stop_retries_only_interrupted_reads_on_explicit_resume`](../../packages/kaji-runtime/src/driver/guest_tests.rs) | Keep completed reads and charges across two stops. Compare [local read recovery](fabric-compatibility.md#owner-stop-during-paired-reads) separately from host billing. |
| A7 | [`model::deepseek::sse::tests::tool_usage_every_split_and_strict_prefix`](../../packages/kaji-runtime/src/model/deepseek/sse/tests.rs) | Synthetic SSE only. Captured frame replay and usage reconciliation remain open. |
| A8 | [`scripted_sessions_replay_the_same_two_sources_without_resending`](../../apps/cli/tests/inspect.rs) | Recover the original admission from the opening IDs and reopen completed direct and guest sessions without resending. See [lost replies](session-admission.md#recovering-an-opening-record). Full qualification depends on A7. |
| A9 | [`paired_recordings_preserve_evidence_and_charges`](../../apps/cli/tests/inspect.rs) | Check recorded answers and charges. Keep inspect opt-in pending operator acceptance and candidate qualification. |
| B | [`one_task_investigates_edits_tests_and_delegates_before_acceptance`](../../apps/cli/tests/work.rs) | Connect investigation, proposal, isolated test and delegated review with recorded replies. |
| C | [`steering_and_replayed_delivery_produce_one_attributed_report`](../../apps/cli/tests/review.rs) | Narrow one local review and recover the report. VPS qualification is deferred. |
| D | [`fix::team::tests::durable_claim_retries_fence_stale_owners_and_preserve_the_global_budget`](../../packages/kaji-runtime/src/fix/team/tests.rs) | Fence stale local owners. Cross-host scheduling remains open. |
| E | [`fix::lease::tests::expiry_fences_late_workers_and_replacement_needs_a_new_epoch`](../../packages/kaji-runtime/src/fix/lease/tests.rs) | Simulate expiry and replacement. Live teardown and billing remain unqualified. |
| F | [`replacement_publishes_prompts_and_tools_as_one_generation`](../../apps/cli/tests/mcp.rs) | Replace the local catalog as one generation. External client and fleet qualification remain open. |

All 14 tests passed in [the hosted run for PR 67](https://github.com/ryan-brosas/kaji/actions/runs/52191128998/job/161390868964).
That run passed 484 all-features tests, the six scripted question and mode
pairs, dependency isolation and both binary size limits. One manual timing
test was ignored. The [hosted latency comparison](#a9-hosted-comparison-at-35fae22)
and [live Zro evaluation](#model-authored-zro-evaluation) cover their own
revisions only. Neither result transfers to a later candidate.

## Harness verification

[Local work sessions](../releases/work.md) connect a model investigation,
one or more approved targets, a fixed test command and a delegated review.
The [recorded CLI suite](../../apps/cli/tests/work.rs) checks both inspection modes,
missing evidence for a second file, reordered disclosures, an unchanged checkout,
a reviewer veto, stale evidence, repeatable export and discard after either
verdict. The [creation workflow](../releases/work.md#plan-one-new-file)
checks the exact exported patch, rejects a substituted path or an ignored
file at the destination and waits for board approval when requested.
The [restart tests](../../packages/kaji-runtime/src/fix/work/tests.rs)
interrupt acceptance and the preceding workflow at eight points for
single edits, batches, multi-file proposals and gated creation. They also
interrupt discard after intent, child discard and cleanup. The broader [Fabric comparison](fabric-compatibility.md)
tracks the differences that remain.

Run the combined workflow on a [supported Linux host](../releases/job.md)
with `KAJI_REQUIRE_SANDBOX=1 forge test --no-llvm-fallback --locked -p kaji --all-features`.
The [team scenario](../../apps/cli/tests/fix/team.rs) starts with a recorded model
edit. Two peers race for one task, revise a rejected plan and obtain lead
approval. A detached job reproduces the failure and verifies the patch.
A named reviewer checks the candidate. The operator accepts the result and
the operator exports the exact patch and test outcomes for a separate
peer to review. A stale request or missing fix blocks export. The peer
approves the digest. Only then can the owner complete the
task. A restarted lead observes one completion and the original checkout
keeps its staged, unstaged and untracked changes.

- [CLI context inspection](../../apps/cli/tests/inspect.rs) rebuilds both scripted
  modes after restart. The direct case forces a fold and expands the saved
  report in a different process. A changed file or narrower grant blocks
  expansion. The session snapshot stays unchanged.
- [Queue inspection and withdrawal](../releases/inspect.md#inspect-and-withdraw-queued-input)
  keep the held turn intact. [Process tests](../../apps/cli/tests/inspect.rs)
  replay both withdrawals and reserve caller-selected command IDs that
  would otherwise conflict with the next resume and stop.
- [Answer navigation](../releases/inspect.md#revisit-a-completed-answer)
  rebuilds an earlier turn even after the same commit promotes a follow-up.
  [Projection tests](../../packages/kaji-runtime/tests/context.rs) exclude
  the next question and reject a fold from a different turn. [Journal
  tests](../../packages/kaji-runtime/src/journal/writer.rs) cross checkpoint
  128 with an uncertain head.
- [Question branches](../../packages/kaji-runtime/src/journal/branch.rs)
  retain user input and applied steering. [Restart tests](../../packages/kaji-runtime/tests/context.rs)
  compare the final request digest with a projection that excludes the
  sibling question and its source evidence. Both [CLI modes](../../apps/cli/tests/inspect.rs)
  obtain fresh citations and refuse a stale session head.
- [Author tests](../../apps/cli/tests/fix/author.rs) disclose two files to a
  recorded editor, test both edits in one isolated candidate and export
  one accepted patch. Invalid groups and changed inputs block the whole
  proposal. [Recovery](../../packages/kaji-runtime/src/fix/author.rs)
  reuses the recorded reply after checking every target again.
- [Pending plans](../../apps/cli/tests/work.rs) and [drafts](../../apps/cli/tests/fix/author.rs)
  reject late approvals after withdrawal. Batch proposals require an explicit
  plan or draft mode. The [restart check](../../packages/kaji-runtime/src/fix/author.rs)
  reopens legacy single edits and rejects mode changes in either direction.
  Both work modes run the eight process exits. The batch CLI check withholds
  a patch when the reviewer reads only the second change.
- [Peer inbox tests](../../apps/cli/tests/peer.rs) separate message storage, processing
  and a reply. Each request goes through a fresh helper process. The original
  sender receives both receipts. Other peers cannot claim or answer the message.
  The [local inbox reviewer](../releases/review.md#review-one-inbox-message)
  reserves one delivery before dispatch. The [four process cuts](../../packages/kaji-runtime/src/fix/team/tests.rs)
  preserve one admission and one report. No external actor or automatic
  message delivery was exercised.
- [Team-funded work](../../apps/cli/tests/work.rs) now carries the same recorded
  multi-file proposal through lead approval, one verification slot, model
  review, operator acceptance, peer endorsement and task completion. The
  dependent stays blocked until completion. A second proposal and a later
  claim epoch cannot resume the first work plan. [Process exits](../../packages/kaji-runtime/src/fix/work/tests.rs)
  exercise the approval record and both sides of child acceptance. Recovery
  preserves the original reservation and one test pair.
- [Verification limits](../../apps/cli/tests/fix/team.rs) use two owners and one
  slot. The test fills all 128 message slots, reopens the board and
  processes and replies to an earlier message. Replaying an approval is
  free. Releasing the first claim still blocks the second approval until
  a terminal receipt settles the slot. [Board tests](../../packages/kaji-runtime/src/fix/team/tests.rs)
  exercise the last plan decision after 63 rejections.
- [Reviewer history](../../apps/cli/tests/review.rs) reopens a steered review
  after catalog removal. Earlier grants remain visible to the local
  operator. The current report and the SSH response keep their prior scope.
- [Patch integration](../../apps/cli/tests/fix/integration.rs) exercises clean and
  conflicting pairs on a dirty checkout. An additional clean merge fails
  its own test despite two passing parents. For a separate
  [regression test](../releases/fix.md#check-an-independent-regression-test),
  the test alone must reproduce the expected failure before the combined
  changes can pass. Both paths use one base and command. The operator
  resolves conflicts. Publication and remote workspace qualification
  remain open.
- [Local job tests](../../apps/cli/tests/job.rs) stop a reserved job before launch,
  then exercise both test phases. A detached process holds a lock on the
  staged file. The lock must be free when the worker reports `stopped`.
  A separate Linux test loses the start reply to `/dev/full`, retries the
  same approval and counts detached children with a subreaper. Exactly one
  worker exits successfully before acceptance and repeated export. Remote
  process counts and live VPS qualification remain open.
- [Authoring recovery](../../packages/kaji-runtime/src/fix/workflow.rs)
  interrupts the process after reserving a send, recording a reply and
  starting a preview. [Remote job tests](../../apps/cli/tests/remote_job.rs)
  recover both supplied and generated proposals after lost replies.
- A local OpenSSH exercise used temporary identities and synthetic data
  on isolated loopback. A client recovered the original job and peer claim
  after losing output. The host withheld the patch until acceptance.
  Wrong host pins and a mismatched peer were rejected. CI exercises the
  helper processes and a simulated client transport.
- [Lease tests](../../packages/kaji-runtime/src/fix/lease/tests.rs) use
  SQLite and a simulated provider. A reappearing worker blocks later
  claims, artifact admission and replacement across restarts. Another test
  disconnects one inventory lookup while a second worker reaches its export
  deadline. Cleanup continues and a missing export remains visible after billing.
  A late invoice over the shared limit blocks a new dispatch after restart.
  A previously claimed worker can still export. The [supervisor report](../releases/leases.md#establish-a-budget)
  retains the first inventory conflict alongside the original allocation.
- The [saved program comparison](guest-release-a.md#saved-program-evidence)
  ties two planning examples to scoped production reads in both CLI builds.
  An edited program with identical operations and budgets fails a pinned
  image check before workspace access. The same check rejects a
  [changed named string](../releases/program.md#bind-named-inputs-to-a-saved-program)
  even when the program never reads that key.
- An independent Python MCP client exercised prompt and tool removal and
  republication over stdio. [Import tests](../../apps/cli/tests/import.rs) replay
  the Kaji wire format and reject a changed descriptor or conflicting
  structured result. An operator-approved synthetic CI lookup feeds one
  string into a granted guest search and read. Empty or multiple blocks,
  an error, a stale descriptor and a timeout all withhold program output.
  The [MCP pipe tests](../../apps/cli/tests/mcp.rs) distinguish
  oversized guest output from revocation in both single-program and
  catalog mode and count the failed attempt across a catalog update.
- Locally assembled Node 24 bundles of the [pinned sources](upstream.md#first-imports-to-evaluate)
  ran on synthetic fixtures. Fovea mapped two R files. Contour identified
  the staged TypeScript change. Repeated reports matched byte for byte.
  Fovea's TypeScript path required an unavailable `ast-grep` binary.
  A [second pilot](../releases/adapters.md#installed-tool-checks) used
  published package versions. Contour 0.5.4 reported no changed paths
  for a staged R edit. Kaji now checks the synthetic base and every
  staged path before returning a report. The repository does not
  distribute the bundles.

## Release A implementation

**A1–A6 and A8 scripted checks passed after review. The Zro live fixture passed in both modes. A9 remains opt-in pending operator review.** The root default remains replay. Use `forge build --no-llvm-fallback --locked --release --features inspect` for the candidate. The library exposes `Session::open` with a trusted `ModelProfile`, `Target` and explicit grants. `Session::inspect` needs the private state directory and ID only. Both modes default to two files. Repeated `--file RELATIVE` arguments replace that grant list. An approved live configuration must be provided by the host. Never treat a recorded answer as live evidence.

### Full journal replay in A3

The [read-only verifier](../releases/inspect.md#verify-a-session-journal)
compares 300 commits, 100 commands and two checkpoints in the
[storage regression](../../packages/kaji-runtime/src/journal/writer.rs).
The [CLI and owner cases](../../apps/cli/tests/inspect.rs) check deterministic
reports on both branch modes and unchanged held and uncertain heads.
Recovery from another authority remains open.

The [delivery report](../releases/inspect.md#check-repeated-event-deliveries)
checks a reader's list of event cursors against one verified snapshot.
The [subscription test](../../packages/kaji-runtime/tests/deliveries.rs)
distinguishes two events at one revision after reconnect. The
[CLI tests](../../apps/cli/tests/inspect/deliveries.rs) cover scripted direct and
guest histories. The [Inspector package](../../packages/kaji-runtime/src/inspector.rs)
lets a Rust host grant the model one report. The
[session tests](../../packages/kaji-runtime/tests/inspector.rs) cover
direct and guest calls, whole-batch denial, and recovery after settlement.
The [Zro test](../../packages/kaji-runtime/src/model/deepseek/tests.rs)
checks the follow-up request against a local server. Live provider
qualification for this tool remains open.

A Rust host can [expand repeated observations](../releases/inspect.md#expand-a-repeated-event-in-a-rust-host)
without submitting another task. The [JSON tests](../../packages/kaji-runtime/tests/inspector_view.rs)
check that the host returns only the report reference, observation
numbers, and event kind. The opt-in Linux `terminal` build can reopen a
report in [plain text or JSON](../../apps/cli/tests/inspect/terminal.rs) and
[expand an event with the keyboard](../../apps/cli/tests/inspect/terminal.py).
The opt-in Linux [Hub](../releases/hub.md) serves a [paged timeline](../releases/hub.md#read-an-earlier-page)
and an optional report. The [socket tests](../../apps/cli/tests/inspect/hub.rs)
compare direct and guest pages with CLI exports across appends, reject
expired references after restart, and deny unauthorized requests.
Revoking the report leaves the timeline available. The gateway
must authenticate each request. See [Hub gate 1](hub.md#release-gates)
for the browser checks. The [multi-client gate](plugins.md#delivery-gates)
still needs live replacement and revocation across independent clients.

### Content skills in F

The [operator catalog](../releases/skills.md) reads explicitly enabled
roots and pins each selection by qualified name and digest. The
[MCP server](../../apps/cli/src/mcp/skills.rs) checks access on discovery and
retrieval. [Plugin gate 1](plugins.md#delivery-gates) covers the Linux
content format. Gate 2 covers the built-in Inspector. External code,
Hub integration, and distribution remain open.

### Client snapshots in F

The [offline parser](../../packages/kaji-runtime/src/profile.rs) inventories
supplied MCP declarations. The [four-format tests](../../apps/cli/tests/profile.rs)
run both with the isolated `profiles` feature and in the combined suite.
The [Linux sandbox](../releases/profiles.md#stage-an-isolated-project)
uses BLAKE3 to check generated settings, an [optional skill](../releases/profiles.md#include-one-skill)
and their history. The
[sandbox tests](../../apps/cli/tests/profile/sandbox.rs) cover recovery and rollback.
The Linux [skill preview](../releases/profiles.md#preview-a-skill-shared-by-codex-and-pi)
compares the staged copies requested by Codex and Pi. It leaves client
directories and ownership records untouched.
The [profile gates](profile-sync.md#release-gates) still require activation
checks with installed clients. Run `forge tree --locked -p kaji --features profiles
-e normal,build --prefix none --format '{p}' | awk '{print $1,$2}' | sort -u`
to list the 31 Linux packages for this build. Replay still uses 13.

### Citations after a context fold

The [driver](../../packages/kaji-runtime/src/driver/effects.rs) records the
number of omitted exchanges when preparing a request. [Journal replay](../../packages/kaji-runtime/src/journal/turn.rs)
uses that boundary for citations. The [context checks](context.md#evidence-and-release-gates)
cover branch isolation and a correction after a guest lookup. After a
restart, three rebuilds preserve all five folded pairs of joined reads
and the final request digest. Historical records retain
their original behavior. New folded requests need the current reader.

### Offline stream qualification

The [manual replay](deepseek-provider.md#replay-a-reviewed-sse-response-offline)
accepted synthetic Zro direct and guest responses and a synthetic native
response on stdin. A mismatched expectation failed with `text_mismatch`
without echoing the injected marker. The [automated test](../../packages/kaji-runtime/src/model/deepseek/tests/replay.rs)
also checks tool availability and rejects unexpected termination, wrong
call identity, mode, usage and oversized input. Synthetic Zro failures in
both modes preserve disputed cache counters. The same usage record yields
`interrupted` before the completion marker and `cost_limit` after it
when the reported cost exceeds the bound.

No reviewed provider body was available. The historical
live traces retain digests and cannot reconstruct one. A7 remains open.

### Failure accounting in A5 and A7

[Session usage](../releases/inspect.md#check-session-usage) totals validated
tokens across all branches and reports missing usage independently of
reconciliation. The [prompt cache tests](prompt-cache.md#measure-without-double-counting)
separate classified input from absent or disputed splits, including on
a failed or interrupted stream. [Process tests](../../apps/cli/tests/inspect.rs) compare both modes
after removing the checkout and reopen interruptions with and without
reported counts. The [checkpoint test](../../packages/kaji-runtime/src/journal/writer.rs)
counts 50 reservations across 150 commits. This is local evidence only.

For a [delegated task](../releases/work.md#check-work-usage), the
[CLI cases](../../apps/cli/tests/work.rs) cover both inspection modes, absent
reports, interruption, rejected edits and replaced journals. The
[recovery matrix](../../packages/kaji-runtime/src/fix/work/tests.rs) counts
reservations at eight cuts for each of three edit scopes. Reported tokens
and reserved bounds still need provider reconciliation.

When a provider reports token counts before a response fails validation,
the owner records the verified counts and the failure or reconciliation
decision in one revision. A length stop or content filter can still have
a Zro usage trailer. An absent completion marker leaves the reservation
unresolved, including when the reported cost exceeds its bound.

[Loopback tests](../../packages/kaji-runtime/src/model/deepseek/tests.rs)
exercise both wire formats with malformed siblings, empty answers, length
stops and refusals. In both Zro modes,
`zro_followups_correct_denied_batches_but_stop_on_malformed_arguments`
checks three request digests, response IDs and usage receipts across a successful
lookup, a rejected pair and a malformed pair. Only the lookup settles.
The [CLI regression](../../apps/cli/tests/inspect.rs) reopens
a recorded session and checks the saved counts and status in a separate
process. These checks use synthetic data. Earlier sessions keep their
recorded history, including missing usage. Four unknown charges from the
earlier Zro trial still require provider reconciliation.

Inspect saves a [response ID digest](../releases/inspect.md#match-a-provider-response-to-an-attempt)
when a provider identifies the stream. The [driver crash test](../../packages/kaji-runtime/src/driver/restart_tests.rs)
exits immediately before and after the SQLite commit. Only the second
journal has a digest. Both recover as uncertain without resending.
[Decoder tests](../../packages/kaji-runtime/src/model/deepseek/sse/tests.rs)
check ID changes across frames and [CLI tests](../../apps/cli/src/render/tests.rs)
check disclosure only in explicitly requested history. This evidence is
offline. Existing sessions gain no new IDs.

[Late usage](../releases/inspect.md#record-late-usage) now accepts
operator-reviewed counts after a lost reply. The [replacement tests](../../packages/kaji-runtime/src/model/deepseek/tests/replacement.rs)
cover native DeepSeek and Zro in both modes on loopback. The
[CLI test](../../apps/cli/tests/inspect.rs) checks duplicate and conflicting
reports across processes. These checks leave the four charges open.

### Zro opt-in profile

The [Zro profile](../releases/inspect.md#zro-setup) pins DeepSeek V4.1 Flash 1214 and has separate host credentials and session bindings. Offline tests exercise direct and guest tool continuation, the exact request digest, streamed usage, interrupted sends and rejection of cross-provider resume. The native DeepSeek route retains its dated revision and terminal-choice usage rules. The operator-approved Zro trial used synthetic data only. It grants no approval for other accounts or runs.

### Model-authored Zro evaluation

The [redacted trace](../releases/measurements/de50059-zro.jsonl) covers
18 fresh cases on one Linux release build of `de50059` with `inspect,author`.
DeepSeek V4.1 Flash 1214 ran through Zro on synthetic Git repositories.
All 18 met their expected outcomes. The guest supplied its own Rust.
For every accepted program, the source and payloads matched the checked
image. Identity and argument hashes in the trace are truncated SHA-256.
Request digests are the journal's BLAKE3 values.

| Cases in each mode | What passed |
| --- | --- |
| Opening, dependent, ambiguous and mixed | Answers contained the required facts. The cited byte ranges matched source and covered the required lines. The model chose the calls and excerpt sizes. |
| Stop after a tool | A fresh process resumed the same session and delivered one answer. |
| SIGINT during a response and simulated loss with SIGKILL | All four interrupted requests stayed uncertain without automatic resubmission. |
| Standalone edit | The tool-free editor proposed a change. The approved test failed on the original and passed on the candidate. |
| [Integrated work](../releases/work.md) | Both leads chose the same file from two editable paths. Separate reviewers returned the changed lines. The accepted patches matched byte for byte and the checkouts stayed clean. |

The integrated task fixed a parcel surcharge at exactly 500 grams in a
Python package. The guest lead joined two reads and then collected a third
in one program. Both leads read the contract, billing code and rate table.
The direct task used eight requests including the editor and the guest
task used five. A direct reviewer first supplied a path as a handle.
The entire batch was rejected, then the reviewer obtained valid handles.
[Offline CI](../../apps/cli/tests/work.rs) exercises the three-file pattern on a
different package. The [eight process exits](../../packages/kaji-runtime/src/fix/work/tests.rs)
use recorded responses.

The final run reserved at most $2.12 across 53 requests. The 49 usage
reports covered 53,029 input and 5,201 output tokens. The cold estimate
at $0.30 and $1.10 per million respectively was $0.02163. Four charges
remain unknown. Reopening completed or uncertain sessions without
credentials produced no connection attempts or journal changes.

Earlier trials exposed rejected Rust bodies, byte offsets mistaken for
lines and continuation cursors used with a line override. In the last
failed trial both direct opening and restart exhausted their attempts.
Those results remain outside the passing run. Across all trials for this
port, 320 reservations bounded spend at $12.80, including 16 unknowns.
The account invoice still needs reconciliation. Inspect remains opt-in.
This run did not qualify remote hosts or distribution performance.

### Zro live trial at 5bf8366

The [redacted record](../releases/measurements/5bf8366-zro.jsonl) covers 14 fresh sessions on one Linux x86-64 release binary. The first line identifies the source, synthetic tree and binary. Subsequent lines record attempts, rendered bytes, token usage, hashed call IDs and arguments, tool counts, observed ranges, timing and peak memory. IDs and argument digests are truncated SHA-256. Prepared body digests use the journal’s BLAKE3 values. A reservation records preparation and does not independently prove HTTP delivery.

- Direct and guest both passed opening, dependent, ambiguous and mixed questions with exact spans. Interrupting after a settled operation returned 130. Resume gave one answer per session without repeating the settled operation.
- SIGINT during the second attempt and SIGKILL during the first left four unknown charges. Each recovered session returned 3. Replaying all finished and uncertain sessions without credentials under a blocked network produced identical history, unchanged journals and zero connection attempts.
- The 36 reservations bounded the final run at $1.44. The 32 known responses used 20,024 input and 2,554 output tokens. The estimate in the trace assumes cold rates of $0.30 and $1.10 per million respectively. It excludes unknown usage and is not an invoice.
- Earlier trials encountered invalid guest programs, empty terminal responses, incomplete coverage and excessive context. The final run used named block selection, preserved the provider’s arguments and sent exact excerpts for synthesis. These are fixture results. Other questions and model outputs can still fail.
- The isolated offline matrix, planning regressions, 190 all-features checks, separate 1,000-event recovery benchmark, installed PTY, competing writer, blocked stdout and offline replay checks passed. A repeat of the recovery benchmark measured 34.259 ms p95 for show and 216.609 ms for recovery. The manual hosted comparison below is historical. No default change or new paired timing qualification is implied.

### A9 hosted comparison at 35fae22

All six [hosted comparisons](https://github.com/ryan-brosas/kaji/actions/runs/52179302748/job/161352669778)
and the [offline correctness job](https://github.com/ryan-brosas/kaji/actions/runs/52179302748)
passed. The [360 scripted runs](../releases/measurements/35fae22-hosted.jsonl)
compare A8 `da30424` (build 0) with `35fae22` (build 1) on CPU 1 with
networking disabled. Both used rustc 1.101.0, the same lockfile and
`--features inspect --release --target x86_64-unknown-linux-gnu`.
After five warmups, each case used 30 alternating pairs. The 29th sorted
time to first validated source is the p95. The limit is 110% of A8 for
each row.

| Case | Mode | A8 p95 ms | Candidate p95 ms | Change |
|---|---|---:|---:|---:|
| Independent | Direct | 4.242 | 4.410 | +4.0% |
| Independent | Guest | 9.960 | 8.477 | −14.9% |
| Dependent | Direct | 3.577 | 3.162 | −11.6% |
| Dependent | Guest | 4.502 | 4.843 | +7.6% |
| Ambiguous | Direct | 3.743 | 3.521 | −5.9% |
| Ambiguous | Guest | 9.094 | 6.334 | −30.3% |

The separate [1,000-event check](../../packages/kaji-runtime/src/journal/writer.rs)
ran on Cloud overlayfs, CPU 3, with a native release build of the same
revision. The CLI SHA-256 was
`5f54c3ad1d0804d77ad066cfeb32f789486cc33aba850cac4cbbcb31f9ac737f`.
After five warmups the [30 samples per operation](../releases/measurements/35fae22-recovery.jsonl)
gave p95 of 4.559 ms for `session show --json` and 4.808 ms for journal
reopen. Each passed the 500 ms limit.

These measurements cover this revision on the two specified hosts.
Earlier failures remain recorded below. Target storage, captured stream
replay, account reconciliation and operator acceptance remain open.
Inspect stays opt-in.

### A9 hosted comparison at 3e4dc1c

**Six of six passed on the [fresh Linux runner](https://github.com/ryan-brosas/kaji/actions/runs/52081937483/job/161040541472).** [Raw hosted samples](../releases/measurements/3e4dc1c-hosted.jsonl) compare `da30424` (A8) and `3e4dc1c` with explicit x86-64 Linux release targets, separate builds on the same runner, networking disabled, fixture tree `4b89ac3fb4c4cee71a577c82ebbeae8b2d0c2297`, five warmups and 30 alternating pairs for each case. All 360 measured invocations passed the answer, citation, unchanged-checkout and accounting checks. Recomputed the 29th sorted sample for each p95. Negative changes mean faster first useful output.

| Case | Mode | A8 p95 ms | Candidate p95 ms | Change |
|---|---|---:|---:|---:|
| Independent | Direct | 5.580 | 5.423 | −2.8% |
| Independent | Guest | 7.919 | 5.128 | −35.2% |
| Dependent | Direct | 2.618 | 2.524 | −3.6% |
| Dependent | Guest | 4.033 | 3.265 | −19.0% |
| Ambiguous | Direct | 3.383 | 3.213 | −5.0% |
| Ambiguous | Guest | 8.039 | 5.241 | −34.8% |

The original independent direct, dependent guest and ambiguous guest failures also met the limit in a [300-pair local diagnostic](../releases/measurements/3e4dc1c-300-pairs.jsonl) against A8. Dependent direct measured 21.309 ms versus 17.157 ms (+24.2%) there. All 3,600 measured processes passed the correctness checks. The 30-pair local comparison below had different misses. Keep the failed runs and the threshold. These results support a hosted pass for this revision only. They do not establish a stable tail on shared overlay storage or qualify live inference.

Private Linux archive `target/qualification/kaji-0.1.0-inspect-3e4dc1c-x86_64-unknown-linux-gnu.tar.gz`, SHA-256 `9179f5dde51d3192ad9375d8bce8563aa5470c8c0762f0008c8fb83ef89b2c85`. Verified checksums and E2E after extraction. Replay startup measured 6.705 ms p95 against a 7.483 ms limit. The public default remains replay pending operator review. The separate live provider gates still need an authorized profile, budget and credentials.

### A9 guest continuation timing

The [hosted rerun](https://github.com/ryan-brosas/kaji/actions/runs/52080197156/job/161034871848) on `b9c597b` retained [all 360 measured invocations](../releases/measurements/revalidation-hosted.jsonl). Only dependent guest failed, at p95 5.606 ms vs 4.706 ms. The median improved from 4.328 to 3.662 ms. Both hosted correctness jobs passed.

Guest workers now share an immutable in-memory frame with the same canonical bytes as before. Each continuation checks image, scope, charges, pending intents and workspace evidence. Every decoded frame still replays the saved receipts and checks the complete machine state. Keeping a live VM alongside the bytes uses memory during suspension. Cloning the frame shares the snapshot. The 2 MiB serialized limit remains unchanged. A new regression verifies the wire representation, stale image, scope mismatch and corruption. In two real terminal runs, interrupted guest sessions resumed across old and new builds in both directions with the same sources and reservation count.

[Guest-only diagnostic](../releases/measurements/frame-guest-300.jsonl) paired the installed `c2a041f` binary with the new build on CPU 3. With 300 pairs after five warmups, p95 in ms fell from 32.482 to 30.055 independent, 24.190 to 19.420 dependent and 32.619 to 32.243 ambiguous. The small ambiguous difference is within observed variation. The [standard local check](../releases/measurements/frame-a8.jsonl) against A8 missed independent guest, dependent direct and ambiguous guest. All samples passed the scripted checks. Keep the timing gate open pending stable evidence. No provider requests or change to the default.

The complete local matrix and planning regressions passed. The combined suite included 142 runtime tests, seven inspection CLI tests and all 64 crash points. The separate 1,000-event release check measured 98.009 ms p95 for CLI display and 23.870 ms for recovery. Installed scripted direct and guest runs passed including stale-writer exclusion, interruption, resume, uncertain loss and stalled stdout. Candidate executable SHA-256 `5eacb238faba34550603eeb00b67a97dfa47ee26892f0345d68964276a20bbdb`.

### A9 check of c2a041f

[Hosted correctness CI](https://github.com/ryan-brosas/kaji/actions/runs/52078906142) and the local candidate matrix passed. The all-feature run included 141 runtime unit tests, seven CLI inspections, 50 guest crash exits and 14 direct exits. Clean release builds of both variants passed installed smoke checks. With five warmups and 30 trials each, showing 1,000 events took 22.307 ms p95 and recovery took 17.204 ms p95. The terminal drills passed in both modes, including Ctrl-C, competing writer exclusion, unchanged tree, resume, completed replay and unresolved simulated loss. Stalled output timed out. Scripted checks with connect denied made no INET calls. Inspection stays opt-in. A live profile and key were unavailable.

The private archive `target/qualification/kaji-0.1.0-inspect-c2a041f-x86_64-unknown-linux-gnu.tar.gz` has SHA-256 `abd671fe47c51d8f4fa750e6385aa0a036499be32b29072d7a8124c3171699c2`. Its executable matches the local paired candidate `04178c26f6b5e03a2d28062b06f07cfd631465696a162bea6f8e9a31d9af79c8`.

The [first fresh Linux job](https://github.com/ryan-brosas/kaji/actions/runs/52078907084/job/161030722388) passed the original three cases and two others. Ambiguous direct p95 exceeded the limit at 8.990 ms versus 4.223 ms. The GitHub artifact quota prevented upload of the samples. Subsequent manual runs retain the raw JSON in the job log. A [worker payload experiment](../releases/measurements/revalidation-preparation.jsonl) copied only pending calls for tool execution. Five of six comparisons missed the limit. Discarded.

[Supplemental local diagnostic](../releases/measurements/revalidation-300.jsonl) used the same fixture, CPU, binaries, validator, five warmups and alternating order as below, with 300 measured pairs per case. Nearest-rank p95 is sample 285. All 3,600 measured processes passed the correctness checks. This diagnostic does not supersede any failed 30-pair comparison.

| Case | Mode | A8 p95 ms | Candidate p95 ms | Change |
|---|---|---:|---:|---:|
| Independent | Direct | 22.193 | 17.607 | −20.7% |
| Independent | Guest | 35.975 | 28.991 | −19.4% |
| Dependent | Direct | 14.811 | 15.253 | +3.0% |
| Dependent | Guest | 23.713 | 19.977 | −15.8% |
| Ambiguous | Direct | 19.938 | 16.872 | −15.4% |
| Ambiguous | Guest | 39.765 | 28.350 | −28.7% |

### A9 latency investigation after a3f5bc2

Control `da30424` and candidates use locked release builds, explicit x86-64 Linux target, CPU 3, overlayfs, fixture tree `4b89ac3fb4c4cee71a577c82ebbeae8b2d0c2297`. Five warmups and 30 alternating pairs for each case and mode. See [procedure](qualification.md#repeat-the-paired-timing-check). No live calls. Keep inspection opt-in.

- [Reproduction](../releases/measurements/revalidation-pre.jsonl) with the installed `de91a11` binary missed independent direct, independent guest and ambiguous direct. Only independent direct also failed the prior clean trial.
- [Shared coverage](../releases/measurements/revalidation-scan.jsonl) reduced the median in all six cases. Two p95 failures remained. In separate independent-case syscall traces, direct openat2 calls fell from 64 to 48 and guest from 118 to 86. Full scans are reusable only within a single revalidation pass. Each page must still have its own issued proof and matching coverage. No caching across suspension.
- [2 KiB SQLite page experiment](../releases/measurements/revalidation-pages.jsonl) reduced bytes written but increased write calls and missed three p95 checks. Discarded. The candidate preserves existing SQLite pages, FULL sync, WAL transactions and crash boundaries.
- [Combined candidate](../releases/measurements/revalidation-vm.jsonl) also avoids hashing the same borrowed image for every pure step during replay. The original three cases were inside the 10% limit. Independent guest (50.080 vs 41.614 ms) and dependent direct (19.922 vs 17.286 ms) exceeded it. No overall timing pass. All four trials passed the original citation and accounting checks. The stronger post-run checks separately passed both binaries in each of the six cases.

### A9 unit evidence for the opt-in candidate

Production code remains at `de91a11`. [Clean hosted builds and checks](https://github.com/ryan-brosas/kaji/actions/runs/52070896327) passed for that revision and [the trial evidence](https://github.com/ryan-brosas/kaji/actions/runs/52071181837). This follow-up changes tests and documentation only. The earlier 17 guest exits tested selected post-commit states. The [expanded guest matrix](../../packages/kaji-runtime/src/driver/guest_tests.rs) kills a child before and after each of 10 dependent and 13 mixed commits, then repeats the two join commits with reversed lane order. That gives 50 exits in addition to [14 direct exits](../../packages/kaji-runtime/src/driver/restart_tests.rs).

Each guest case reopens in another process. The test compares send traces outside the transaction, duplicate admission, attempt counts, committed charges, lane order and partial reservations. Interrupted requests remain uncertain with no replacement send. Completed runs compare citations and source pages with the direct route. The focused guest test passed with the isolated guest feature. The [candidate matrix](release-a.md#candidate-checks) also passed locally including replay dependency comparison, the [failed migration and fresh-directory restore](../../packages/kaji-runtime/src/journal/sqlite/tests.rs) and planning regressions. A restored copy has no authority to send. This closes the unit checklist only. The live, performance and operator gates below remain open.

### Clean private trial at de91a11

Keep inspect opt-in pending review. No live requests. Built offline on Linux x86-64 from an archived tree with an empty target directory and the locked dependency cache. Checked source, manifests, tests and release instructions against `de91a11eaf903494faebf753b5ddbc4ce2c7b0cf`. The local candidate matrix and planning regressions passed. [Hosted check](https://github.com/ryan-brosas/kaji/actions/runs/52070896327).

Private archive outside Git at `target/qualification/kaji-0.1.0-inspect-de91a11-x86_64-unknown-linux-gnu.tar.gz`, SHA-256 `1574e99fa1a728b0f24c10fd917efc0c00dedef7252fd0779a6f25f80df0ed3c`. Extracted executable SHA-256 `a13828aea72f37bc0029ca720aba31a27fb36b459cc3009525a09411780dad85`. Verified internal checksums, replay commands and both scripted modes. The terminal drills covered lock exclusion, Ctrl-C, view, resume and unchanged inputs. Stalled stdout timed out. Simulated lost responses stayed uncertain with one reservation. Scripted commands under connect denial made no INET calls.

[Installed paired measurements](../releases/measurements/clean-output.jsonl) against A8 `da30424` passed citation and operation checks. Three p95 comparisons failed. Independent direct rose from 18.503 to 22.998 ms, dependent guest from 27.799 to 37.704 ms and ambiguous guest from 55.004 to 98.088 ms. Median latency fell in five cases. The failing cases changed across builds. Prior same-binary controls also varied. Repeat on an isolated host with stable storage before attributing tail latency or changing durability. Keep the original 10% threshold. Live authorization, account, budget, credential and operator acceptance remain outstanding.

### A8 output ordering and A9 timing

Starting at `5416682`, the CLI flushes command acceptance immediately and shares a single bounded sink write across at most four ready committed records. A scripted direct trace emitted 23 JSON lines with 15 output writes versus 23 before grouping. No journal transactions were combined. Both terminal interrupt drills and stalled-output timeout passed. The [first paired trial](../releases/measurements/ready-output.jsonl) passed five comparisons. Dependent direct p95 was 15.858 ms against 12.270 ms, above the 10% limit.

Review also found that a follow-up promoted alongside an answer could move the final status cursor past unseen events. The CLI now drains up to the pinned snapshot cursor before rendering status. Regression tests cover equal revisions with distinct positions, the next unseen event beyond the snapshot, a pending feed, the batch limit and terminal flush. The isolated Cargo profiles, strict Clippy, replay tree comparison, migration rollback and restore and both crash suites passed. Keep inspect opt-in pending operator review and live qualification.

### A9 journal statement reuse

Hosted CI passed on both the [review build](https://github.com/ryan-brosas/kaji/actions/runs/52069185750) and [test-only follow-up](https://github.com/ryan-brosas/kaji/actions/runs/52069411811). On parent `c9802f5` plus this change, the writer reuses rusqlite's connection-local cache for the two fixed statements repeated at every commit. Transaction scope, sync policy, incarnation, epoch and head comparisons are unchanged. Isolated local tests passed (95 runtime unit tests including rollback, stale head, competing writer and crash recovery), as did strict workspace Clippy. The [paired trial](../releases/measurements/statement-cache.jsonl) passed four of six timing comparisons against the explicit-target A8 control. Independent direct and guest failed with p95 53.052 and 29.753 ms versus 26.587 and 22.243 ms. All citation and operation checks passed. The previous private review package is unchanged. Inspect remains opt-in pending review.

### Private review build and handoff

Production source `d2c8cd912c79b28e61ef93c36da784bd060f4a92`. Operator decision **keep opt-in pending review**. No live inference was attempted. No API key was available. A7 still needs authorized captured frames, a provider-supported non-thinking revision and account, approved synthetic data, price and total spend ceiling, credential injection, streamed tool continuation and cancellation. A9 still needs live direct and guest runs, lost-response reconciliation, performance qualification and acceptance. Do not promote, publish or infer approval. [Install and recovery instructions](../releases/inspect.md).

Verified the [candidate matrix](release-a.md#candidate-checks) and planning regressions locally. Runtime unit counts in isolation were 95 local, 124 guest, 110 deepseek and 139 combined. Seven CLI inspection tests passed. The host-sensitive benchmark is separate. Hosted CI passed [947a473](https://github.com/ryan-brosas/kaji/actions/runs/52068155601). Check the [review build run](https://github.com/ryan-brosas/kaji/actions/runs/52069185750) for later status. A final test-only change reran the 15 DeepSeek tests with the memory writer and protocol fake in place of filesystem access. Strict all-feature Clippy passed.

The private trial archive in this workspace is `target/qualification/kaji-0.1.0-inspect-d2c8cd9-x86_64-unknown-linux-gnu.tar.gz`. It is outside Git. Archive SHA-256 `6d3add147d047c0f695ae87ab8b7f146241e2f9708b91950212318b7092c8289`, executable `41c21affed30a1d9fc8ebeb552c7188d10ddeba15e4b7ad57d368a7768974078`. Verified checksums after extraction, clean-home commands, both terminal interruptions, two-process lock exclusion, unchanged tree, view-only inspection, resume without a second answer or reservation, simulated lost response and stalled output. Scripted checks traced with connect denied made no INET calls. The explicit-target build used the clean dependency cache from the previous rehearsal and sources checked against the production commit. Preserve this version for existing journals. Repeat the full clean build before any promotion.

### A4 and A9 exact file grants

On parent `cd10fbe` plus this correction, an exact file list now resolves only those confined names at each discovery. Directory grants still use the bounded walk. The comparison test agrees with that walk for absent files, replacements, duplicate names, symlinks, hard links and cancellation. Rechecks still read all relevant sources. The direct opening trace used 64 openat2 calls vs 94 in `f1970ba`, with all 20 syncs intact. All-feature workspace tests (139 runtime units, 7 inspection CLI tests), strict Clippy, formatting and controlling-terminal stop, inspection and resume in both modes passed.

[Paired data](../releases/measurements/exact-files.jsonl) compares the explicit-target A8 control with the optimized release, rebuilt in the same clean source directory as the second rehearsal. All questions had correct spans, charges and answers. Three p95 failures remain. Independent guest measured 55.379 vs 47.883 ms, dependent direct 24.994 vs 20.883 ms and ambiguous direct 37.102 vs 21.778 ms. The baseline independent direct p95 also moved from 15.350 to 462.180 ms between runs. The host variation makes attribution uncertain. This is a failed gate. Repeat the published protocol on an isolated qualification machine before promotion. Keep the exact-file change for the measured reduction in directory work. The operator explicitly requires opt-in pending review.

### A9 second rehearsal and operator decision

The operator requested **keep inspect opt-in pending review**. Do not change the default. On `f1970ba` the [matrix](release-a.md#candidate-checks), including planning regressions, passed. Isolated runtime unit counts were 94 local, 123 guest, 109 deepseek and 138 combined. Replay-only resolution matched the initial tree. The first hosted CI run on [7a7a047](https://github.com/ryan-brosas/kaji/actions/runs/52067767145) succeeded. This does not certify later commits.

Built from clean staged sources matching `f1970ba` using new target directories on the same host. Verified both binaries, extracted the private archive, checked notices and checksums, ran the stop and restart checks, exercised a blocked output pipe, and repeated both modes and lost-response cases with no connect allowed. No INET call. The installed binary SHA-256 was `e1989b2e1e552499d9e41e2e6fe1414527a8a9e5a85e207f985887b3ec71df65`. No paid invocation.

[Measurement procedure](qualification.md#repeat-the-paired-timing-check), [comparison](../releases/measurements/f1970ba.jsonl) and [same-binary control](../releases/measurements/f1970ba-control.jsonl). The earlier rehearsal retained the last invocation's metadata for both sides. Its latency samples were independent. The new harness checks and retains accounting separately per invocation. Compared to the explicit-target `da30424` binary, five cases passed. Independent direct failed p95 (25.876 ms vs 15.350 ms) despite a faster median. The identical-binary control gave 15.595 and 9.049 ms for that case. A syscall comparison found 94 openat2 calls vs 54 after adding complete scan rechecks, with 20 syncs for both. Retain the timing failure.

### A2 and A7 host verification

Parent `947a473`. The activated session exposes `composition()` with only storage, workspace, model and tool kinds. The owner now freezes the exact DeepSeek wire body before recording its size and digest. An unfunded request cannot consume an attempt number. A memory writer, disposable workspace, synthetic credential and loopback server exercised a full owner turn. The received body matched the prepared digest, one tool ran, reported usage reached the feed, no credential marker escaped and a second request over budget produced zero reservations or connections. The all-feature suite passed after the preparation change and the final isolated deepseek suite passed 109 unit tests including this loopback case. Strict workspace Clippy and formatting passed. No provider connection. Keep real qualification and activation blocked until separate operator approval.

### A5–A6 admission and image correction

Parent `3b0c08d`. All-feature workspace tests passed (137 runtime unit tests, including both crash matrices, and seven inspection CLI cases). Isolated local passed 94 unit tests. Strict workspace Clippy and formatting passed. Direct batch validation now resolves every handle and continuation and compiles globs before admitting any sibling. A bad glob, foreign cursor or unissued handle alongside a valid grep caused zero dispatches. A rejected guest type mismatch committed T002, source offsets, expectation, repair hint and observed usage in the held turn. The guest catalog includes compiler-checked examples. The accepted call now persists the complete image with code, origins, ownership requirements, costs and compiler/catalog digest. First dispatch and resume use the saved image, checking the outstanding lane set before side effects. Legacy pending calls missing an image remain held. Keep this reader with any new journal.

### A4 coverage correction

On `7a7a047` plus this isolated increment, `cargo test --locked --offline -p kaji-runtime --features guest` passed 119 unit tests and external tests. Search revalidation now reruns the identical scoped scan against the original coverage, including nonmatching sources and discovery membership. Physical reads debit the turn. Logical operation counts stay fixed. A new match after an empty result or a second hit after a unique result prevents disclosure. Old search digests without coverage cannot authorize continuation. Identical empty pages require checking all matching proofs within the same byte cap. Preserve an older reader for diagnosis and start a new session for legacy searches.

### A9 offline rehearsal, blocked

On `da30424` the locked [candidate checks](release-a.md#candidate-checks) and planning regressions passed with rustc 1.101.0 x86_64-unknown-linux-gnu and lock SHA-256 `7ba6f1a09f07a9429cb0a5c7a72aea415db54d5c78a9be988f38140fbbdf86e5`. Isolated runtime unit counts were 90 local, 115 guest, 104 deepseek and 129 combined. Replay tree matched the initial 13 identities. The added signal and paired CLI tests passed alongside all five prior CLI cases. The rollback test verified the original prefix in a fresh diagnosis directory and rejected writer activation there. The scorer correctly blocked the sample. The new CI job still needs hosted verification.

Used git archive and empty target directories for both release builds. Installed the inspect binary (SHA-256 `6d90c39abb3b2c0ef438d83a56ad6d41e77bb9204fcf0aa85d5fdfcb10eb36b7`) with 120 dependency notice sets, fixture, instructions, build report and checksums in a private trial archive. Verified extraction, loader, libc, libm, libgcc_s, replay parity, both PTY stops, busy owner and timeout. Ran scripted ask, view, resume and lost response from an empty home with connect denied under strace. No INET socket or connection attempt. No public distribution or hosted CI claim.

[Raw paired rehearsal](../releases/da30424-rehearsal.jsonl) uses build 0 for A8 release and 1 for its clean explicit-target rebuild, both the same source, CPU 3, alternating order. Five warmups then 30 runs. Triples give microseconds from accepted to first source, accepted to exit and process peak KiB. All six cases matched spans and counts. Four p95 comparisons exceeded 10%, including independent guest 74.637 vs 461.859 ms despite similar medians. Treat this as a failed timing gate. Investigate host load and repeat with corrected code before deciding. No live latency, usage or price inferred.

Review found missing coverage of nonmatching-file changes, sibling glob syntax and handles, persisted guest images and structured compiler errors. Earlier scripted successes apply only to their tested inputs. Recheck these before acceptance. Keep the feature opt-in and retain matching readers.

### A8 opt-in clients

Parent `a350607`, rustc 1.101.0 Linux x86-64. Locked all-feature workspace tests passed (129 runtime unit tests, external API, 4 renderer, 8 replay and 5 inspect CLI cases), formatting and strict Clippy passed. A review found grant widening, stalled output and false scripted answers. Bound grants to opened root and kind, bounded output waits, and verified exact projected excerpts before the final scripted response. Both modes rejected edited fixture code. Missing credential produced a held failure. Uncertain resume returned 3 and made no replacement reservation.

Used a controlling PTY in the A1 fixture Git tree `4b89ac3fb4c4cee71a577c82ebbeae8b2d0c2297`. For each mode ran `ask --state-dir ../state --profile scripted --pause-after-tool` with the opening question, rejected a competing resume, typed Ctrl-C after grep (130), inspected held, resumed JSON, then replayed finished. Exactly one answer cited src/main.rs 84–87 and tests/cli.rs 28–30. Three direct versus two guest reservations. No checkout changes. A full pipe timed out. Network syscall tracing of show found only a local socket pair. New journal records are v2. Old v1 file bindings retain their positions. An intermediate uncommitted build emitted Source records marked v1 and its disposable state was rejected. Start fresh for old untyped directory grants. For rollback keep a matching reader and disable new inspection admissions.

Replay `run examples/members.json Cargo.toml` on CPU 3, five warmups then 30 launches, parent no-default versus inspect. Median and p95 in milliseconds below (limit 5.970 ms). `KAJI_BENCH_CLI=$PWD/target/release/kaji cargo test --release --offline --locked -p kaji-runtime --features local recover_thousand_events -- --ignored --nocapture` measured show median 8.276 ms and p95 25.415 ms against 500 ms. Writer recovery p95 8.095 ms versus A3 11.196 ms. Default tree unchanged.

```
parent 1.7745425 3.308699 [1.83715, 1.909908, 1.918981, 1.620439, 1.97232, 1.866724, 11.567548, 2.655927, 1.491378, 1.589443, 1.307406, 1.41876, 1.386624, 1.292354, 1.416327, 2.454184, 1.741398, 1.657684, 1.335498, 1.865592, 1.767838, 1.781247, 1.679777, 1.497617, 3.256852, 2.194249, 2.587872, 3.308699, 2.972221, 1.527742]
candidate 2.0329655 3.589986 [1.974123, 2.138957, 2.303531, 2.026, 1.879062, 2.698576, 2.25585, 3.116735, 2.229581, 2.098407, 1.731563, 2.072719, 2.003126, 1.994774, 3.589986, 10.164856, 2.374035, 2.110625, 2.253286, 1.860314, 1.923118, 2.039931, 2.170774, 1.914225, 1.91109, 1.905912, 1.9448, 1.864881, 1.812985, 1.905231]
show microseconds [7329, 10178, 9190, 7274, 7026, 7096, 6576, 9059, 9779, 8016, 8335, 6664, 6988, 7589, 7574, 8302, 7681, 9494, 8399, 7921, 10263, 25415, 9341, 9407, 10138, 8250, 45833, 8361, 7532, 7962]
```

### A7 offline transport

From parent `2ac2a67`, the isolated staged tree passed formatting, strict runtime Clippy, 101 runtime unit tests under `deepseek` alone and external client checks. With guest enabled the integrated suite passed 126 unit tests. The default replay dependency tree was unchanged. Synthetic SSE p95 from the last byte of the first text record to preview was 4.547 µs versus 190 ns for direct frames. Local HTTP tests checked one POST, auth rejection, disconnect, cancellation, redirect refusal and no replacement. No provider was contacted. Disable the optional transport to roll back. Preserve unresolved reservations.

The host must attest to a dated model identifier, non-thinking continuation, account, cold-cache request bound and total budget. The 6,912-byte cap does not establish a token bound. No supported provider revision or price has been verified. Captured frames, real IDs, token accounting, live cancellation, latency and cost remain open. Do not enable by default.

### A6 checked guest

On parent `c4c9afa` plus this increment, the all-feature workspace suites passed in debug and release with 112 runtime tests each. Isolated local tests, formatting and strict Clippy passed. The replay tree is unchanged. Now the `guest` feature lowers the [declared subset](guest-release-a.md#implemented-profile-limits) to a register VM. Owner tests compare direct pages and guest output on real sources. The dependent block used two sends and two logical operations. The mixed loop used two sends, four operations and at most two concurrent reads. The 17 child-process cuts include each waiting set, both first-lane choices, settlement and outer completion. Committed lanes retained their credits and source drift prevented the dependent read. The uncommitted lane can repeat physical I/O. Every read remains subject to the current grant. Disable guest admissions to isolate failures and keep pending images for a compatible reader.

### A5 streaming and A3–A4 integration

From `e16b782` the release and debug workspace suites passed with all features, including 87 runtime tests each. The host benchmark is run separately. Default tests, formatting and strict Clippy passed. The owner completed the 14-cut matrix in fresh child processes with exact send and tool counts. A lost terminal without conclusive external evidence remains uncertain. No settled operation repeated. The direct test used three attempts and two logical operations. Actual request sizes including schemas were 1,173, 1,641 and 2,252 bytes against 6,912 available scripted bytes. No sentinel escaped. A second trace found both citations on shuffled paths. Steering invalidated an unsent preparation and a saturated preview channel did not prevent stop. Invalid sibling calls, interrupted streams and oversized mandatory input executed zero tools.

The library entry point is `Session::recorded`. It takes trusted response fixtures, a root, explicit allowed files or directories and optional state outside the root. A single directory currently holds a single session. No live provider, terminal integration or release qualification is implied. Rollback by disabling this path and preserving the state directory. No earlier experimental binary should write a new journal.

### A4 workspace increment

From `19f3a77`, all eight main harness `inspect::` tests passed. The new synchronous `actions::Inspector` matched the known test trace with two logical operations, 6,312 physical bytes including revalidation and zero sentinel bytes in the page. A single inspector found both citations in a temporary Git tree with shuffled source names. The injected workspace contained different data and had no controller root. All 16 focused tests passed, including actual mount crossing denial, changed hit, stale continuation, grant replacement, cancellation and nonregular files. Locked default, all-feature debug and release tests, formatting and strict Clippy passed. This requires supported Linux filesystems, openat2 and procfs. Disable local reads elsewhere. A5 added owner routing and source revalidation.

### A3 storage increment

From `7d4d9b6`, the gated `Session::scripted_at` owner and `inspect_scripted` reader support local Linux private storage. A bounded writer thread commits admissions, attempt reservations, outcomes and checkpoints. Restoring an unsettled reservation blocks further sends. A copied project directory cannot start an owner. Six process exits exercised the session itself and 14 exercised the SQLite store with the two-search fixture. A5 repeated the two-search cuts through the production driver. No power-loss or provider delivery claim. Preserve the directory and use a compatible inspector for rollback.

Release workspace tests with all features, locked default tests, strict Clippy and formatting passed. The replay dependency tree is unchanged. Ran `cargo test -p kaji-runtime --release --locked --features local recover_thousand_events -- --ignored --nocapture` with five warmups on the Cloud overlay filesystem. Median 7.564 ms, nearest-rank p95 11.196 ms against 500 ms. Raw microseconds follow.

```
recovery microseconds [8232, 7286, 7867, 8794, 6883, 7279, 6819, 9666, 6754, 9590, 7795, 7024, 8121, 6794, 12060, 7535, 7594, 7607, 6870, 7834, 7776, 6507, 7184, 6074, 9939, 6188, 11196, 6685, 6278, 9263]
```

### A2 evidence

From parent `a266c93`, `cargo test --workspace --locked`, `cargo test --release --workspace --locked --all-features`, strict all-target all-feature Clippy and formatting passed. Replay dependency tree unchanged. The standalone composition control released its final workspace reference. Across 100 actual Tokio cycles with duplicate admission, 64 previews, two subscribers and a stop during a pending model, each feed saw the same four records. After shutdown there were zero retained workspace/model references, no live model tasks, zero pending admissions and a maximum of 32 retained previews. Separate tests fill 32 admission slots, exercise reserved stop capacity and shut down with a waiting child. The external scripted client commits one answer. Profile changes require restart. Disable `local` to isolate this path.

A2 used the memory writer. Use the existing recovery harness as the A3 control. Both `recovery::` tests passed including 14 process exits. No live provider was used.

### A1 evidence

Baseline `d91d513` and this A1 tree, Linux x86_64, Rust 1.101.0. Ran `cargo build --release --locked` and compared status and both streams for `target/release/kaji` with `--help`, `--version`, `--help extra` (2), `run Cargo.toml Cargo.toml` (1, empty stdout) and `run examples/members.json Cargo.toml` (0, exact members line). All matched. No change in `cargo tree -e normal,build`. Locked workspace tests passed both with and without `--all-features`, including the gated Rustdoc negative check when enabled. Strict all-target all-feature Clippy passed. Fixture copies match the parent. The simulated model input check is offline.

Timed the members command using Python subprocess.check_output and monotonic_ns, five warmups then 30 launches. Input SHA-256 values for examples/members.json and Cargo.toml were `c8db7aaf7aee46bff634cbe123b5b4975a56d2b52872ff92ae9bcef0bd67b771` and `9226a477478f27da7fb77a70be504ad055dd2e50cc735751af891d758368dc26`. Median / nearest-rank p95 in ms went from 1.931 / 4.166 to 1.704 / 3.969 against a 6.999 limit.

A second unpinned comparison failed (6.939 ms p95 versus 4.700 ms allowed). Both executables have identical SHA-256 `aebc624f2a982ae56a0f0b8eeeeeb2433e63644fe9f3ef13ad326b6cd6837c08`. To reduce scheduling noise, repeated with `taskset -c 2` in both orders. Both comparisons passed the unchanged threshold. Raw repeat measurements follow in execution order, with executable, median, p95 and launch times in ms.

```
/tmp/main-kaji 1.6069 2.250396 [1.832482, 1.19378, 1.345605, 1.150976, 1.118818, 2.201113, 2.081956, 1.690215, 1.588846, 1.794531, 7.27174, 2.250396, 1.411002, 2.068927, 1.889371, 1.624954, 1.479453, 1.520334, 1.249522, 1.567659, 1.157095, 1.825541, 1.478291, 1.678438, 1.850653, 1.26178, 1.910312, 1.716555, 1.565742, 1.453315]
target/release/kaji 1.9031965 6.938612 [1.71687, 1.692178, 2.039713, 1.495507, 2.12846, 2.413237, 4.427614, 6.938612, 14.500456, 3.337717, 2.406327, 1.911123, 2.348672, 1.988868, 2.273981, 2.559264, 1.512712, 1.5511, 1.048174, 1.400627, 1.224536, 1.095835, 1.851665, 1.909711, 1.896682, 2.039974, 1.437771, 1.136975, 1.579983, 1.683085]
/tmp/main-kaji 1.1590635 1.594764 [1.24805, 1.635154, 1.250764, 1.135053, 1.394357, 1.40996, 1.198587, 1.498812, 1.29514, 1.116746, 1.334459, 0.855929, 0.845083, 1.342009, 0.907966, 1.521756, 1.185647, 1.594764, 0.84318, 0.946954, 0.938771, 1.080342, 0.814978, 0.862369, 1.135183, 1.165739, 1.253849, 1.101984, 0.881767, 1.152388]
target/release/kaji 0.999101 1.350272 [1.043106, 0.994694, 0.771343, 0.909608, 1.237955, 1.307258, 1.197095, 0.839825, 1.081453, 0.917941, 1.09978, 0.776932, 0.767979, 1.063297, 1.003508, 0.950679, 0.896048, 0.959703, 0.893675, 0.791674, 1.070076, 1.264104, 0.940024, 0.807487, 0.988175, 1.390452, 1.208011, 1.256803, 1.015335, 1.350272]
target/release/kaji 0.933098 1.279166 [0.846855, 0.783262, 0.747549, 0.990428, 1.007294, 1.26157, 0.869058, 1.162834, 0.793226, 1.043417, 1.377792, 1.071128, 1.002466, 0.814167, 0.786406, 0.761459, 0.759526, 0.823261, 1.088073, 0.898382, 0.960043, 1.279166, 0.794988, 0.978751, 1.109054, 0.906153, 0.787788, 1.196133, 1.185718, 0.827617]
/tmp/main-kaji 1.0613335 1.543748 [1.759839, 1.24779, 1.262612, 0.965731, 0.897911, 1.090077, 1.108794, 0.887496, 0.927906, 1.493855, 1.064698, 1.114312, 0.848899, 1.068815, 1.015355, 1.112489, 1.301249, 0.89752, 1.543748, 1.043256, 1.057969, 1.154381, 0.798343, 1.159959, 1.055825, 0.834086, 1.21445, 0.906003, 0.800226, 1.019792]
```

## Implementation readiness

The following handoff records the original dependencies and risks.
Use [delivery coverage](#delivery-coverage) for current status and
[release A implementation](#release-a-implementation) for subsequent checks.

1. **Critical path.** Use A2's in-memory owner for A3 disk recovery, A4 confined workspace reads and A5 streaming. A7 can start after A5 independently of A6. A6 requires A3–A5. Integrate via A8, then run A9. Rebase shared manifests and the lockfile between landings. The [roadmap](ROADMAP.md#release-dependencies) contains the independent gates for B–F.
2. **Reversible decisions.** Module layout, compiled factory selections, queue sizes, performance limits and default tool presentation can change before release with isolated checks. Keep the speculative backends and build accelerators optional. Profile changes apply to new sessions unless a migration is explicitly tested.
3. **High-cost decisions.** Command identity, event ordering, cursor scope, project fencing, evidence authority, charge accounting and image compatibility outlive a binary. Before committing a durable format, require versioned decode failures, stale-owner rejection, backup and restore, and a non-destructive reader. Preserve closed failures when a compatible continuation is unavailable.

| Risk still open | Owner and proof required |
|---|---|
| Lost external responses and live spend | A3/A7. The synthetic attempt stays blocked. Qualify a real non-thinking model revision, supported tool schemas, cancellation, actual send counts, costs and recovery under an approved budget |
| Hostile filesystems and disclosure | A4/A5. Reproduce denial on each target. Exercise changing aliases, mounts, special files, disclosure policy and revoked excerpts. Disable the affected capability on unsupported hosts |
| One compiler and durable join | A6. Pass [the mixed program](guest-release-a.md#one-a6-acceptance-case) through one production frontend. Restore after each lane settlement, verify counters and refuse stale image versions |
| Delivery across interfaces | A8. Compare JSON, terminal and Rust callers on identical history. Interrupt the integrated process, restore with a second process and prove no repeated effects |
| Build, performance and distribution | A9. Run [candidate qualification](qualification.md) on a clean target, measure the proposed budgets, audit the locked native closure and decide redistribution terms before external publication |

Keep each row open until its named proof exists. No live request, remote deployment, registry publication or production change was made in this planning phase.

## Coverage baseline

At `9ba3e15`, the [coverage audit](ROADMAP.md#coverage-audit) groups 56 planning guides and two skill fixtures by the product boundary they exercise. All 985 relative Markdown references resolved. The existing workspace passed formatting, Clippy with warnings denied and 10 tests. The isolated [regression suite](examples/regressions.sh) passed 203 Rust and 34 Python checks. The production workspace still exposes synchronous replay only.

## Admission and reconnect

After `afdd676`, the [session contract](session-admission.md) distinguishes an admission receipt, a revision guarding mutation and a cursor recording display progress. Seven [SQLite checks](examples/session_receipts_test.py) pass for lost acknowledgments, identity scope, races, fencing, reconnect and unresolved sends. Rustdoc verifies the handle signatures. These checks leave process-level lock enforcement and real billing transitions to A3 and A7.

## Filesystem and streaming

After `31f11e4`, the [read path](read-path.md) joins A4, A5 and A7. On Linux the three workspace tests distinguish OS resolution from the host link-count rule and demonstrate stale file identity. Five synthetic SSE tests exercise a plain answer, every split of a tool response and termination. The first decoder lost the 17-token usage value on a final choice. After accounting for both wire shapes, the same fixture retains 17 across all split points. Both experiment crates passed isolated formatting and Clippy checks. Neither test exercises a live account.

## Release A language

After `2c1648a`, the [A6 contract](guest-release-a.md) includes bounded loops and independent read pairs. The unified bytecode filter passed 43 cases, including frame recovery, ownership, diagnostics and resource checks. The new mixed acceptance program still needs a production compiler. The language guide now separates the mandatory subset from later compatibility work.

## Provenance and decision review

After `026d133`, the [reuse ledger](upstream.md#release-a-reuse-ledger) distinguishes planned imports from behavioral references. DSH's vendored Cordis versions disagree. Reconcile the source before copying. The existing GDP Wired fixture checked three laws and rejected its deliberate mutation. Bend independently returned `ALL PROOFS CHECK`. The two checks cover different inputs. The loop guide now rejects all siblings of an invalid A batch. SQLite remains the A reference.

## Qualification checkpoint

After `9bd27e4`, the [qualification procedure](qualification.md) records an opt-in build, binary-level acceptance suite and safe downgrade path. Two clean builds of the production replay sources at `026d133`, with the existing default and with default features disabled, reported the same 13 package identities and the same binary SHA-256 on this host, `8d23eeaafa2b9803b9ede481c093d8bed08741a8981615b05f6474ff44bef507`. The revised procedure pins the target triple and build directory. Two clean runs at `9bd27e4`, one with an inherited `CARGO_TARGET_DIR` override, produced `c2a4fe41594fb5db3a2a7eda568ed5a8251fd19a1238b8b80dc5835cdd305e69` and the same CLI outcomes. Compare hashes only under identical build settings. Neither pair establishes cross-host reproducibility.

The planning corpus contains 66 Markdown files including the two skill fixtures. All 1,199 local references resolved. Final local verification passed formatting, Clippy with warnings denied, 10 workspace tests and 252 planning checks (211 Rust and 41 Python) on Linux. The [synthetic scorer](examples/evals/score.py) correctly blocked a candidate with an excess write despite equal aggregate passes. None of these counts is live release evidence. The first product action remains A1 after implementation authorization.

## How to reproduce the offline baseline

From the repository root, use the [pinned Forge setup](../../README.md#run-locally) and a populated dependency cache. Each planning workspace has its own lockfile. [CI](../../.github/workflows/ci.yml) exercises each product profile.

```sh
forge doctor
export FORGE_NO_LLVM_FALLBACK=1
forge fmt --all --check
forge clippy --workspace --all-targets --all-features --locked --offline -- -D warnings
forge test --no-llvm-fallback --workspace --locked --offline
bash docs/planning/examples/regressions.sh
```

These checks do not exercise real credentials, live inference, deployed workers or final release latency.

The [regression suite](examples/regressions.sh) checks relative inline links
and simple Markdown heading anchors in the planning guides before running
the examples. It skips external URLs. For historical totals, use the tree
at `9ba3e15`.
