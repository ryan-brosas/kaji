# Six local tools for the Rust harness

[Core harness](harness.md) · [Loop](agent-loop.md) · [Full code mode port](rust-code-mode.md) · [Run the example](#run-the-example)

A developer asks Kaji to add an assertion to a CLI test. Use `find` to locate the test file, `grep` to locate the function and `read` to inspect the body. Use `edit` to change the exact assertion block or `write` to create a new fixture. Run `bash` only when the test command is approved. Each operation produces evidence the [session](storage.md) can cite independently, even when one program requested all six.

## One Rust dispatcher

Start in `kaji-runtime::actions`. A descriptor fixes the version, input and output schema, effect class, required grants and limits. Generate the direct tool schema and the `pi.*` guest declarations from the same records. Serialize the examples below using camel case for guest fields. These are proposed Kaji contracts. A compatibility adapter handles upstream spellings and result formats.

| Action | Principal inputs | Structured result | Scheduling |
|---|---|---|---|
| `read` | path, one-based offset, line limit, optional revision | lines, first line, base, continuation | Independent snapshot read |
| `find` | root path, glob pattern, limit, cursor | relative paths, snapshot, continuation | Bounded tree walk |
| `grep` | path, pattern, literal, ignoreCase, glob, context, limit | path, line, match ranges, excerpt, base, continuation | Bounded content scan |
| `write` | path, content, create or replace, base for replace | new base, bytes, diff reference | Exclusive target |
| `edit` | path, base, ordered list of oldText and newText | new base, changed ranges, diff reference | Exclusive target |
| `bash` | command, cwd, timeout | job ID, exit or signal, output tail, artifact, truncation | Workspace barrier by default |

Represent inputs as a closed Rust enum with separate Serde structs and `deny_unknown_fields`. Resolve the descriptor by name **before** decoding its arguments. Reject duplicate keys in the original wire input, invalid numeric bounds and excessive nesting. The host supplies the workspace handle, operation ID, policy, cancellation signal, deadline and budget. Never read these from model fields.

1. Resolve the action against the pinned catalog. Charge the attempted call even if decoding fails.
2. Normalize inputs once. Resolve workspace identities. Validate target, effect, quotas and dependencies. Plan a preview where required.
3. Bind approval to the exact normalized action and observed base. On resume recheck authorization and preconditions. Record the start before any external effect.
4. Execute through an injected workspace or process service. Recheck cancellation between bounded chunks. Use a bounded blocking pool for filesystem and CPU work.
5. Store a receipt keyed by operation ID with input digest, workspace revision, outcome and evidence references. Return a typed result to the caller. Keep the full artifact, display preview and model excerpt separate.

### Filesystem boundary

Open the workspace once as a directory capability. Evaluate `cap-std` for relative operations and `rustix` for platform-specific resolution. On Linux use handle-relative lookup with beneath-root and no-link restrictions where supported. Reject absolute paths, parent traversal, disallowed roots, symlinks, special files and unsupported aliases. Keep the opened parent handle through mutation. Checking a canonical path and reopening it later leaves a race.

A directory handle alone cannot isolate hard-linked content or stop another process replacing files. Start with private managed worktrees, regular files and an explicit multi-link policy. Detect case aliases on case-insensitive filesystems. If a platform cannot enforce the selected policy, withhold that capability. Apply the same restrictions to discovery, explicit reads, diff previews, artifacts and error messages. Ignore rules are user preferences. Enforce access policy separately.

## Read, find and grep

**Read.** Stream bytes through `BufReader` with a bounded chunk scanner. Avoid unbounded allocation for one giant line. Track source byte offsets separately from displayed line numbers. Preserve original newline and BOM information for later edits. Start with UTF-8 text. Report binary or unsupported encodings explicitly. A page ending midway through a long line needs an opaque byte continuation at a character boundary. Return an empty page at EOF. Reject zero offsets and a cursor from another revision.

**Find.** Walk only authorized roots. Evaluate the Rust `ignore` walker and `globset` for repository ignore rules and path matching. Match globs against slash-normalized relative paths. Define hidden files, nested ignore files and directory results explicitly. Start with regular files and no link following. Sort entries within each directory for deterministic traversal. Bound depth, entries visited and wall time even for zero matches.

**Grep.** Reuse the same walk and path filters. Use literal search for `literal: true` and evaluate `regex` or ripgrep's `grep-regex` and `grep-searcher` for bounded regex search. Compile once with size limits. Return an unsupported-pattern error for unavailable syntax. Count matching lines separately from occurrences. Merge overlapping context windows, preserve one-based line numbers and declare byte offsets for spans. Cap excerpts at UTF-8 boundaries. Report skipped binary files and incomplete scans without exposing forbidden paths.

For reproducible pages bind a cursor to tool version, normalized query, authorization scope, snapshot and last emitted location. On a live checkout without a stable snapshot, detect observed drift and require a fresh search. Never promise snapshot consistency from sorting alone. Distinguish `complete`, `page_limit`, `scan_limit`, `cancelled` and `io_error`. A partial scan with zero hits cannot prove absence.

## Write and edit

The [standalone author](../releases/author.md#propose-a-new-file) can
propose a new regular file. The [recorded CLI tests](../../apps/cli/tests/fix/author.rs)
compare the private candidate with the exported patch and reject ignored
collisions, including after pairing a fix with a new regression test.
[Git tests](../../packages/kaji-runtime/src/fix/git/tests.rs)
cover staged paths, symlinks and exact text bytes. The
[restart test](../../packages/kaji-runtime/src/fix/workflow.rs) recovers
the saved reply after a process exit. The operator still applies the patch.
Guest writes and atomic publication in the source tree remain open.

**Write** defaults to create-only. Require an explicit existing base to replace. Do not infer permission to create missing directories. Compute the proposed bytes, cap the preview and show the target, creation mode and any omitted diff sections. Large content should use a validated payload reference.

**Edit** resolves all replacements against the original source. Require nonempty exact old text and precisely one match per edit, including overlapping candidates. For example, `aa` in `aaa` is ambiguous. Reject overlapping ranges between edits and reject the entire batch if one fails. Apply validated ranges from highest offset to lowest. Preserve untouched bytes, line endings, BOM and final newline. If a model copied normalized display text, map it back through explicit source spans or request a fresh exact excerpt. Avoid silent fuzzy replacement.

Both paths share a commit protocol.

1. Capture the original file identity and content digest or missing-file precondition. Prepare a diff without holding a lock during user approval.
2. Acquire the workspace mutation permit and per-target lock in a stable order. Reopen through the trusted parent, verify identity and digest, and reject stale plans.
3. Record the operation and expected postimage. Stage a private sibling with exclusive creation, write all bytes, apply approved permissions and flush. Use no-replace publication for creates and atomic replacement for an exclusively controlled existing target. Flush the parent where supported.
4. Record the new base and invalidate search caches. Report a post-publication flush failure as uncertain durability. Reconcile against the journal before retrying.

A regular rename does not compare the target digest atomically. Serialize Kaji writers and require isolation from external writers for guaranteed replacement. Offer a patch for review if that guarantee is unavailable. Keep multi-file changes as a sequence of explicit receipts with a recovery plan.

## Bash

Use a dedicated process supervisor. A shell command can read, write, spawn descendants and contact services. Do not infer its effect class from the first word. Keep Bash disabled on read-only profiles.

- Resolve an approved Bash binary. Use `tokio::process::Command` with `--noprofile --norc -c`, the exact reviewed string, an approved working directory, cleared environment, explicit variables and closed stdin. Never concatenate tool results into command text. Offer an argv-based runner for structured commands.
- Enforce filesystem, process and network restrictions outside the shell under the [sandbox policy](security.md). A cleared environment alone provides no filesystem isolation. Decline to spawn if a required restriction cannot be installed.
- Drain stdout and stderr concurrently as bytes. Keep separate sequence numbers and a bounded tail. Strip terminal controls from previews. Continue draining after the display limit. Bound artifact size, total produced bytes and runtime independently.
- On cancellation or timeout stop the owned process group, allow a short grace period, escalate within the job boundary, reap and finish draining with a deadline. Track descendants with OS-level job controls. A missing cleanup receipt blocks dependent mutations.
- Return a nonzero exit as an observed command result. Distinguish spawn failure, signal, timeout, cancellation and unknown outcome. Invalidate workspace observations after any potentially mutating run, including a failed test.

## Code mode integration

Illustrative checked guest program using the proposed structured results. A direct caller can make the same calls independently.

```ts
const files = await pi.find({ pattern: "tests/*.rs", limit: 20 })
if (!files.paths.includes("tests/cli.rs")) return { status: "inspect search coverage" }
const hits = await pi.grep({
  path: "tests/cli.rs", pattern: "fn rejects_extra_arguments", literal: true
})
if (hits.matches.length !== 1 || hits.truncated) return { status: "inspect matches" }
const hit = hits.matches[0]
const page = await pi.read({ path: hit.path, offset: hit.line, limit: 6, revision: hit.base })
return { path: hit.path, line: hit.line, base: page.base, lines: page.lines }
```

The guest sees one value per call. The host keeps three receipts and charges the total work. Return only the selected evidence to the model. A later edit must carry the observed base. A program that edits and then fails a test has still edited the file. Preserve the diff and the test outcome independently. Use [the loop's recovery rules](agent-loop.md) before another attempt.

## What to reuse

| Upstream implementation | Port into Rust |
|---|---|
| Pi [read](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/read.ts) and [truncation](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/truncate.ts) | One-based pages, injectable operations and explicit limits. Add revision-aware continuation |
| Pi [find](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/find.ts) and [grep](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/grep.ts) | Compare against fd and ripgrep behavior using the same fixture tree. Prefer Rust libraries for distribution |
| Pi [write](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/write.ts), [edit](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/edit.ts) and [mutation queue](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/file-mutation-queue.ts) | Reuse per-file sequencing and grouped replacements. Add base checks and durable receipts |
| Pi [bash](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/tools/bash.ts) | Preserve output tails, timeout and exit metadata. Replace local spill paths with authorized artifact handles |
| Fabric [Pi tools provider](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/providers/pi-tools-provider.ts) and [write preview](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/providers/write-preview.ts) | Separate tool schemas, optional read anchors, preview rendering and guest results. Track upstream notices before adapting code |

## Run the example

The [Rust fixture](examples/code-mode/src/tests/core_tools.rs) uses the [QuickJS bridge](examples/code-mode/src/lib.rs) as a compatibility experiment. Run from the repository root on Linux with `/bin/bash` available.

```sh
forge test --no-llvm-fallback --locked --manifest-path docs/planning/examples/code-mode/Cargo.toml --target-dir target/code-mode core_tools
```

One fixed program creates a two-line file, finds it, searches it, reads a page, edits the first line and invokes a fixed Bash check. Five more tests cover direct and guest page parity, revoked mutations, stale or ambiguous changes, rejected inputs and a nonzero exit. Only a single filename, fixed glob, literal matching, single replacement and one shell command are supported. The version counter assumes one writer. The approval flag and in-memory success list stand in for policy and receipts. Use trusted fixtures only.

Before production, exercise giant lines, invalid UTF-8, ignore precedence, link swaps, concurrent writers, a crash at each publication step, blocked stdout and stderr, cancelled descendants and receipt recovery. Compare direct and code-mode outcomes on identical snapshots, including denied actions. Require the same policy decisions and equivalent evidence.
