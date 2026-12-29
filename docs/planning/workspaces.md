# Git and parallel agent workspaces

[Planning index](README.md) · [Orchestration](orchestration.md) · [Session moves](continuity.md) · [Remote execution](environments.md) · [Git exercise](examples/worktrees_test.py)

**Give each writer its own checkout and make the combined change the unit of review.** Two agents can start at the same commit, edit overlapping files and return independent proposals. The operator can inspect both from a phone before any change reaches the original checkout.

This is a proposed contract for Kaji. The [real Git exercise](#run-the-git-exercise) uses temporary repositories. No live project branch, provider or terminal service is needed.

## Walk through a parallel fix

Lead sees duplicate completions after reconnect. The laptop is on `main` at B with unrelated staged and unstaged changes. The operator chooses **committed base only**. Show exactly what the workers will miss before starting.

```text
laptop / main @ B    staged + unstaged + private notes    unchanged
                ├─ Builder / VPS      B → P1   fix event handling
                └─ Tester / laptop    B → P2   regression test
                                        ↓
integration workspace            B + P1 + P2 → candidate C1
                                        ├─ clean box tests C1
                                        └─ Reviewer inspects C1
                                        ↓
phone approves publish C1 → new review branch → optional PR
```

1. Record the repository identity and exact base object. Give each writer an attempt ID and a private writable root. Give read-only agents handles to an immutable snapshot.
2. Builder returns P1 through the artifact store. Tester returns P2. Require the regression to fail on B plus P2 for the expected reason, then pass on the combined candidate. This catches tests that never exercised the bug.
3. Build C1 in a third workspace. If Git reports conflicts, preserve both proposals and send a resolution task to a separate actor. If the merge is clean, run the combined checks anyway. Clean merges can still be behaviorally incompatible.
4. Present changed paths, per-agent contributions, exact inputs, evidence and target to the operator. Publishing a new branch, updating an existing branch, applying into a checkout and opening a PR are distinct effects.
5. If the target advances, show what changed. Rebuild against the new base and produce C2. Keep C1 evidence available as history. Do not carry an old approval into C2.

## Choose a workspace strategy

| Work | Preferred strategy | Important limit |
|---|---|---|
| Read-only exploration | Pinned tree or verified file snapshot | A mutable developer checkout can drift during a read |
| Short local edit | Detached linked worktree at B in a Kaji-managed repository | Pin any result commit before removal |
| Long-running feature | One unique topic branch and worktree per independent writer | A branch can only have one active Kaji writer across all machines |
| Untrusted build or remote edit | Independent clone or verified snapshot inside an isolated runner | No shared Git administration directory, credentials or writable caches |
| Agent building on a teammate's change | New workspace from that exact candidate plus dependency edges | Upstream revisions invalidate dependent candidates |
| Hosted task | Explicitly authorized branch and expected commit | A provider unable to attest the input cannot satisfy an exact-revision check |

For local parallel work, prefer a project-owned Git repository outside the user's checkout. Fetch only approved history into it. Linked worktrees share the object store, refs and much configuration, while each has a separate HEAD, index and working files. A linked worktree gives edit isolation within one trust domain. Processes with access to the common Git directory can still affect other branches. Run untrusted commands in isolated copies with restricted access.

Keep conversation branches independent of Git branches. Forking a session at an entry can offer its recorded code snapshot. Switching conversations must not switch a checkout. An actor moving from laptop to VPS retains its identity, gets a new workspace placement and loses the previous write lease.

## Records and Rust interfaces

| Record | Persisted facts |
|---|---|
| Repository | Project-scoped ID, approved origins, object format, local common-directory identity, trust policy and allowed ref namespaces |
| Snapshot | Exact base commit and tree, index tree, working manifest, approved untracked objects, exclusions and capture cursor |
| Workspace lease | Workspace ID, canonical managed root, environment instance, attempt, epoch, write scope, branch or detached HEAD and validity |
| Proposal | Snapshot ID, author and attempt, changed paths and modes, patch digest, result tree, optional commit IDs, dependencies and superseded version |
| Candidate | Ordered immutable proposal IDs, integration strategy and version, target tip, resulting tree, conflict resolutions, test and review receipts |
| Publication | Approved candidate, operation, destination account and ref, expected old object or absence, proposed new object and observed result |

Start with a `GitBackend` implemented through Git subprocesses using explicit argument arrays, bounded output, deadlines and an explicit working directory. Keep repository discovery, lease allocation, snapshot capture, integration, publication and cleanup as separate operations. Use the [component host](components.md) to select the local or remote process and filesystem pair. Never resolve remote Git paths through the controller's filesystem.

Use `git worktree list --porcelain -z` for inventory, `git status --porcelain=v2 -z` for dirty state and `git diff --raw -z` for path and mode changes. Parse NUL-delimited byte paths. Preserve original bytes where supported, escape labels for display and refuse lossy transfers. Validate generated refs with Git and derive storage paths from opaque IDs. Branch labels can collide after path normalization. Inspect repository state before launching operations, including unfinished merges and rebases.

Run the controlled Git adapter with an explicit configuration and credential policy. Disable unreviewed hooks, external diff, text conversion, automatic submodule recursion and repository-provided executable filters. Use isolated trusted repository metadata for imported projects. Route network activity through a separately approved fetch or push operation.

### Reserve and materialize

1. Resolve the selected base once. Record the full object ID including hash format. A branch name expresses intent and can change between planning and execution.
2. Reserve the managed path and branch key transactionally in the [project store](storage.md). Use names such as `kaji/T17/A2` with validated generated IDs. A second attempt takes a new path. Never force a branch checkout or repoint a branch already owned by another task.
3. Serialize administrative operations per common Git directory. Use `git worktree add --detach <path> <base>` or `git worktree add -b <new-ref> <path> <base>`. Record operation intent before invoking Git. Inspect the registered worktree, actual HEAD and canonical directory before issuing a write lease.
4. Bind tools, child processes, terminal sessions and file watchers to the same workspace generation. Use one writer per root and one active lease per independently mutable target ref. Path claims are scheduling hints. Two changes to different paths may still affect the same behavior.
5. Recover interrupted creation by comparing intent, Git registration and actual directory. Adopt only an exact match. Preserve ambiguous paths and pre-existing refs for inspection. If rollback fails, return both failures and the recovery coordinates.

An epoch can fence a late report but cannot stop a running process editing a directory. Never recycle a writable root until old writers and attached terminals have stopped or lost access. A reassignment uses a fresh root and imports only the last verified snapshot.

## Dirty inputs and cross-machine patches

Offer three explicit input choices. **Committed** starts at B. **Include selected edits** captures the index, working copy and selected untracked files using the [two-layer handoff](continuity.md#restore-the-actual-worktree). **Continue candidate** uses an existing immutable proposal as the starting point. Leave unsaved editor buffers out and say so. Avoid stash, reset, clean or automatic commits in the user's checkout.

For a dirty input S, materialize a synthetic starting tree in private storage. Preserve the original staged and unstaged layers separately. Compute the agent delta from S to its output, not from B. Otherwise publishing an agent change can accidentally include a user's pre-existing work. Applying that delta onto B requires a fresh integration and may be impossible without the original edits. Show the missing dependency and ask for a narrower change or explicit inclusion.

| Transfer form | Choose when | Verify |
|---|---|---|
| Binary-capable Git diff | A small proposal has an available base | Exact starting tree, patch digest, allowed paths and modes, resulting tree |
| Git bundle with explicit prerequisites | Local-only commits or a stack require ancestry | Allowed reachable history, prerequisites, object format, expected tips and import into a private namespace |
| Content manifest and immutable blobs | The receiver lacks Git or needs a subset | Byte lengths, safe paths, executable flags, deletions and reconstructed manifest. Mark absent history explicitly |

For a clean B, assemble the result in a private index containing only approved changes, including new files. Produce `git diff --cached --binary --full-index --no-ext-diff --no-textconv B --` and record `git write-tree`. Describe additions and deletions from the actual trees. Rename detection is a UI aid. A digest covers transport bytes while the result tree identifies Git content. Include both in the trusted artifact manifest.

On the receiving machine verify identity and size, materialize B in a fresh disposable directory and reject unexpected local files. Validate paths and limits, run `git apply --index --check` followed by `git apply --index` in the isolated checkout, then compare the actual tree and working manifest. Quarantine mismatches. Never send the linked worktree's `.git` pointer, authentication settings or unrestricted repository history. Treat LFS payloads, gitlinks, symlinks, case collisions, sparse layouts and platform-specific modes as explicit capabilities. Block unsupported cases.

## Integration and publication

Pin proposal order in the workflow graph. For independent Git commits rooted at B, use `git merge-tree --write-tree` on supported Git versions in the managed repository. Inspect exit status and conflict records. A conflict can still produce a tree ID. Never accept that tree as clean. For patch-only inputs reconstruct each verified tree and create internal commits with the intended parent before merging. For a stack, apply its recorded dependency order instead of guessing a common base.

- **Overlapping edits.** Preserve base, ours and theirs by object ID. Route text conflicts with path and relevant ranges to a resolver. Require explicit decisions for binary replacements, delete/modify, rename collisions and mode changes. Save the resolution as a new candidate and rerun checks.
- **Superseded work.** If P1 advances while P2 is being reviewed, invalidate only descendants whose inputs changed. Retain unrelated evidence tied to immutable inputs. The combined candidate always needs its own checks.
- **Competing integrations.** Queue publication per target. Once a winner advances the tip, rebuild the next proposal against that tip. A previously green candidate can become stale while waiting.
- **Dirty user checkout.** Prefer a separate review branch. Applying directly requires a fresh verified preimage, path-level conflict review and a recoverable snapshot. Where exclusive mutation cannot be guaranteed, offer a patch or new checkout. Preserve staging by default.

For an unoccupied managed ref, use an expected-old-object update such as `git update-ref <ref> <new> <expected-old>`. Require expected absence for creation. Check fast-forward ancestry independently. Never advance the ref underlying someone's checked-out branch behind their index. For a remote, enforce the expected tip on the server with a conditional ref update or explicit expected-OID lease plus an independent fast-forward policy. Reject blind force pushes. Respect branch protections and use a review branch when required.

Record publication intent before dispatch. After a lost push reply, query the exact remote ref. If it equals the proposed object, record the observed state and reconcile any missing attribution. If it moved again, inspect ancestry and provider receipts before any retry. Track PR creation separately and locate an existing matching PR before reissuing. A merged PR, a local branch change and a successful patch export are different outcomes.

## Where Herdr fits

See the [Herdr Core integration plan](herdr.md) for agent session recovery, worker attachment, TUI and mobile control.

**Evaluate herdr-core as an optional terminal backend for trusted workspaces.** The main Herdr application contains the worktree implementation. Core supplies the persistent processes, terminal attachment and status surface. Kaji still owns workspace leases, Git decisions, actor identity and workflow completion.

| Pinned reference | What to reuse |
|---|---|
| [herdr-core client protocol](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/schema/README.md) | Inspect the generated OpenRPC schema. Use `hc connect` for ordinary requests and the negotiated framed mode for terminal attachment. Follow the subscription snapshot, sequence and `missed` recovery rules |
| [Core security contract](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/docs/security.md) and [machine model](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/docs/machines.md) | Holder processes can keep terminals alive across Core restarts. Treat Core API access as account-level command and file access. Use a dedicated isolated worker account and test environment inheritance |
| Herdr [Rust worktree operations](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/src/worktree.rs) and [terminal shutdown policy](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/src/app/worktrees.rs) | Evaluate the command builders, inventory parser, dirty-check tests, branch preservation and platform-specific terminal shutdown ordering. Adapt byte-path handling and ownership checks before reuse |

### Adapter experiment

1. Probe protocol generation and required methods before advertising support. Bind one Core instance to a dedicated trust domain. The trusted Kaji worker holds the connection. Never forward a raw Core socket, shell or unrestricted RPC proxy to the phone, model or plugin.
2. On a valid workspace lease, launch a test process with the exact remote working directory. Persist the machine identity, Core session, terminal ID, workspace generation and attempt before exposing controls. A lost launch reply requires reconciliation. If the adapter cannot rediscover an existing process reliably, disable unattended retries.
3. Support bounded read and event subscriptions first. Require an explicit exclusive input grant for interactive takeover, suspend automated input and audit the handoff. Keep passive observation distinct from keystroke injection. Enforce the restriction in Kaji even when the underlying account has broader access.
4. Detach the TUI, reconnect through the same worker and rebuild the terminal projection after a missed event. Program-reported status is advisory. Require a verified process result and artifact receipt to satisfy a workflow gate. A new VPS gets a fresh process from a checkpoint. Live PTY state remains on the original machine.
5. Drain and confirm process termination before considering worktree removal. Compare reconnect behavior, foreground takeover, idle memory, output pressure and cleanup against Pi's helper. Choose one process owner per attempt. Keep direct supervised execution available for ordinary noninteractive jobs.

Both inspected Herdr roots carry Apache-2.0 licenses. Prefer protocol integration with a pinned Core build first. Review dependency licenses, applicable notices and modification requirements before copying Rust source or distributing binaries. The API is preview at the inspected revision. No Herdr code is embedded in the exercise.

## Review and cleanup

The [terminal](tui.md) and [Hub](hub.md) should show a workspace list grouped by repository and task. Each row includes machine, branch or detached state, base age, changed paths, writer, active terminal count, evidence status and retention deadline. Provide compare-to-base, compare-to-candidate, inspect conflict, preserve, export, publish and release actions with exact target previews.

Keep failed or conflicted workspaces while the operator needs them, subject to the [environment deadline](environments.md). Export a verified recovery package early for disposable machines. If expiry wins, mark missing work explicitly. Never claim local recovery of bytes that were never exported.

For cleanup verify the managed root, common repository identity, lease generation, active writers, registered worktrees, mount references and unexported content including ignored files. Pin required commits under managed refs before detaching. Refuse automatic removal when dirty, mounted, locked, externally referenced or uncertain. Use targeted `git worktree remove` without force for an eligible checkout. Verify removal separately from any branch retirement. Delete only Kaji-owned refs whose tip still matches the recorded value and whose evidence is retained. Avoid global pruning on shared repositories. Keep a retryable cleanup record if any step fails.

## Reuse from Pi and Fabric

| Pinned source | Carry into Kaji | Change for parallel and remote use |
|---|---|---|
| Pi [Git checkpoint extension](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/examples/extensions/git-checkpoint.ts) | Associate a code checkpoint with a conversation entry and offer restore on fork | Persist a snapshot handle and restore into a new workspace. Avoid touching the user's stash |
| Pi [merge and resolve example](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/examples/extensions/git-merge-and-resolve.ts) and [Roam Git parser tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/apps/roam/plugins/git/test/git-parse.test.ts) | Conflict follow-ups, two-path renames and binary diff summaries | Resolve in a private integration workspace. Fetch and merge only at explicit workflow boundaries |
| Fabric [worktree manager](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/agents/worktree-manager.ts) and [creation and rollback tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/clone-first-worktree.test.ts) | Managed leases, preserved subdirectory, base ref recording and recoverable creation failures | Add durable ownership across machines. Use ordinary Git checkout first. Benchmark copy-on-write only for approved inputs with explicit exclusions |
| Fabric [mount guard](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/agents/worktree-mount-guard.ts) and [cleanup tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/worktree-gc-mount-guard.test.ts) | Refuse cleanup while an active mount depends on a workspace | Check on the machine owning the path. Include terminal holders and process leases. Missing visibility requires review |

## Run the Git exercise

```sh
python3 docs/planning/examples/worktrees_test.py -v
```

Requires Python 3.10+ and Git 2.38+ for `merge-tree --write-tree`. The [fixture](examples/worktrees_test.py) creates temporary repositories with a dirty user checkout, a named worktree, a detached worktree and an independent local clone. It checks a clean combination, same-line conflict, binary transfer, corrupted patch and destination drift, competing conditional ref updates and refusal to remove a dirty worktree. Each case compares the original branch, HEAD, index tree, unstaged diff, status and private notes before and after.

The test uses real Git with synthetic files and deterministic interleavings. Both linked worktrees share a temporary repository to exercise Git semantics. Production should use a separate managed repository for agent work. The fixture does not exercise actual network transport, untrusted patches, simultaneous OS writers, remote ref protection or Herdr attachment.

## Delivery gates

Local handoff now includes an [independent review checkout](../releases/fix.md#stage-an-accepted-fix-for-review).
The [CLI regression](../../apps/cli/tests/fix.rs) races two publishers for
one new directory, rechecks the receipt and preserves the dirty source,
its index and refs. The accepted tree is staged on a local branch at the
base. This covers a new standalone checkout. Linked worktree recovery,
publication to a protected remote and cross-host transfer remain open.

1. Run the fixture plus the [dirty handoff tests](examples/handoff_test.py). Add non-UTF-8 paths where supported, symlinks, executable bits, renames, deletions, ignored files, nested repositories and unsupported states.
2. Race two real tasks, crash after worktree registration and recover without deleting pre-existing branches. Verify stale reports and active terminals block cleanup.
3. Round-trip a candidate through an enrolled VPS and disposable worker, verify tree and artifact digests, then advance the destination while approval is open. Require a new decision.
4. Qualify the optional Herdr adapter with reconnect, terminal shutdown and account-isolation tests. Verify the ordinary noninteractive backend works without it.
5. Use a controlled Git remote to exercise branch protection, a lost publication reply, concurrent target changes and duplicate PR prevention. Require the [evaluation suite](evals.md) to catch stale evidence and unintended user edits.
