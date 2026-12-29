# Review a local fix

Build with `forge build --no-llvm-fallback --release --locked --features fix`. This is a separate
opt-in Linux workflow. Supply a patch or preview one exact text replacement.
The separate [author profile](author.md) can propose a replacement
or [one new file](author.md#propose-a-new-file).
Neither workflow updates your branch. Use a trusted standalone
Git checkout, a trusted host PATH, and a private local filesystem.
Keep the state directory under a parent that only you can modify.

From the repository root, with Kaji on PATH and a test in committed HEAD,
choose a new directory outside the repository.

```sh
parent=$(mktemp -d)
state="$parent/review"
kaji fix propose "$state" /path/to/change.patch -- /usr/bin/python3 -B tests/check.py
kaji fix show "$state"
```

## Preview one exact replacement

As an alternative to `propose`, use `replace` with a fresh state directory.
For example, if the committed `answer` file contains the word `wrong` once,
prepare the two snippets outside the repository. Use `printf` to control
whether a final newline is part of the match.

```sh
parent=$(mktemp -d)
state="$parent/review"
printf '%s' wrong > "$parent/before"
printf '%s' right > "$parent/after"
kaji fix replace "$state" answer "$parent/before" "$parent/after" -- /usr/bin/grep -qx right answer
kaji fix show "$state"
```

The target must be a regular file committed at HEAD, at most 1 MiB,
with no staged or unstaged edits. Give its literal repository-relative
path. Use UTF-8 text without NUL bytes for the target and both snippet
files. Snippets are limited to 256 KiB each. Links are rejected.
The old snippet must be nonempty and occur exactly once, including
overlapping matches. An empty replacement removes the matched text.
All bytes outside the match are preserved.

Kaji generates a unified diff using temporary files. The preview records
that diff and the test arguments. It leaves the original checkout
unchanged and creates a clean private checkout of HEAD. Tests run only
after approval. Changing the snippet files later cannot change the
recorded patch.

## Review and verify

Review the full patch, test arguments, source commit, excluded changes
and 15-minute deadline (Unix seconds). The command can execute code from
the checkout and the proposed patch. Do not grant it secrets. Test output
and source copies remain in private storage. Treat all output as untrusted.

1. To authorize both runs, use `kaji fix verify "$state" DIGEST` with the
   current digest. The same command must fail on HEAD with exit 1–124
   and pass on the changed tree. Check both reports, including stderr.
   A nonzero exit alone cannot establish why the test failed.
2. Review the new digest. Use `kaji fix accept "$state" DIGEST` to authorize
   export. Save the reviewed change with
   `kaji fix patch "$state" > "$parent/accepted.patch"`. The accepted
   checkout and evidence remain available. Review integration separately.
3. To reject before acceptance, use `kaji fix discard "$state" DIGEST`.
   Kaji removes a verified private tree and keeps the decision journal.
   Changed trees and unconfirmed test copies require manual inspection.
   After an error, use `show` for the current revision and digest.

## Stage an accepted fix for review

To review the files and staged diff in your editor, copy the digest from
the **accepted** decision. Choose an unused absolute path under a private
directory you own, outside repositories and the fix state. Use canonical
paths without symlinks.

```sh
view="$parent/accepted"
kaji fix checkout "$state" "$accepted_digest" "$view"
git -C "$view" diff --cached
kaji fix verify-checkout "$state" "$accepted_digest" "$view"
```

The JSON receipt names the digest, branch, base commit and staged tree.
Kaji rechecks the source and approved candidate, builds an independent
shallow repository and publishes the directory without replacing an
existing entry. Its local `kaji-review-<digest>` branch points at the
committed base. The accepted files are staged. No original refs or files
change. Kaji creates no commit, remote or pull request.

If the reply is lost, use `verify-checkout` before retrying. It reads
the decision and checks the branch, objects, index and raw files, including
unexpected files. Keep the checkout idle during this check. Any failure
requires inspection. Preserve operator edits and incomplete directories.
The receipt describes the checked state only. It cannot prove who created
the directory or authorize publication.

## Scope and recovery

Only the committed base enters the detached checkout. Staged and unstaged
changes and nonignored untracked names are listed as exclusions. The
approval binds the source path, filesystem identity, HEAD, Git status and
unstaged tracked contents. Untracked contents and ignored files are outside
this comparison. Kaji rechecks the source and the actual private tree before
acceptance. Preserve the private directory exclusively for Kaji until done.

The private checkout uses raw committed bytes, including when the source
uses working-tree line-ending conversion. The source index may be split.
Kaji copies the index privately and makes Git recheck file contents
when a same-size edit could share the index entry's timestamp. This
leaves the source index untouched.

Use conventional UTF-8 text patches with a/ and b/ paths and context
hunks, up to 256 KiB. Input trees support 20,000 regular files, 16 MiB per
file and 128 MiB total. Linked or sparse worktrees, submodules, symlinks,
special files, binary patches and rename directives are unsupported.

Tests require Linux user and PID namespaces, Bubblewrap with
`--disable-userns` and `--json-status-fd`, a merged /usr, prlimit and GNU
timeout. A verified read-only copy is mounted at /work without .git. The
process has system binaries and libraries, no host network or inherited
environment, and a fresh 16 MiB /tmp. Each run has 30 seconds and 64 KiB
per output stream. Per-process limits include 15 seconds CPU, 256 MiB
address space, 8 MiB file size and 128 descriptors. These limits provide
no aggregate cgroup or syscall filtering. Use reviewed tests on a trusted
host. Setup failure blocks verification.

After an interruption, use `kaji fix show "$state"` to check the latest step
and digest. Before expiry, `kaji fix resume "$state" DIGEST` can continue
from either of these steps.

- `baseline` with a recorded failure (exit 1–124, no timeout). Kaji rechecks
  the source and private base, then applies the patch and runs the candidate
  test. It never repeats the baseline.
- `applying`. Kaji can apply the patch to an unchanged base or adopt the
  exact expected candidate.

A test interrupted at `testing_base` or `testing_candidate` has an unknown
outcome. Kaji refuses to rerun it. Inspect the session and any `test-copy-*`
leftovers before discarding. A stale decision or an expired proposal cannot
authorize new work. Create a new proposal for a fresh attempt.

## Compare two approaches

Run `kaji fix fork DIR DIGEST NEW_DIR PATCH` to preview an alternative
against the same committed base and excluded local edits. Supply a complete
replacement patch, relative to that base. Use a new directory outside the
parent session and checkout. This leaves the first proposal available and
records its session ID, revision and digest in the new proposal.

Each branch has its own checkout, approval window, journal and test results.
Only the proposed command is inherited. Review and authorize each separately.
Use `kaji fix compare DIR NEW_DIR` for a compact JSON summary of compatible
branches, including patch identifiers, test exit codes and decisions.
Use `kaji fix show` on either directory for the full patch and evidence.
Inspecting a branch never follows paths from a different journal.

## Integrate two accepted patches

Use two distinct accepted changes from the same checkout, base, exclusions
and test command. Read both patches and copy the accepted digest of each
from `fix show`. Choose a new state directory outside both sessions and
the source. Automatic integration requires Git 2.38 or newer.

```sh
kaji fix integrate "$first" "$digest1" "$second" "$digest2" "$combined"
kaji fix show "$combined"
```

Kaji reconstructs both accepted trees from their patches in temporary Git
storage and runs `git merge-tree --write-tree`. A clean result must round-trip
as a supported text patch. If Git reports a conflict, both inputs remain
available. The diagnostic includes a bounded sample of the conflicting
paths and object IDs. Inspect both inputs with `fix patch`. Prepare a
complete resolution relative to the original committed base and use a
fresh destination.

```sh
kaji fix integrate "$first" "$digest1" "$second" "$digest2" "$combined" --resolve resolved.patch
```

The resolution replaces automatic merging. Review the entire supplied
patch, including which changes it retains. The new proposal records both
ordered receipts and whether the operator supplied the result.
[Verify and accept](#review-and-verify) it separately. Both commands use
the new session's current digest. Even a clean merge can break the test.
Neither parent grants permission to test or export the combination.

## Check an independent regression test

A test-only proposal can reveal the bug before a fix exists. Prepare two
**pending** proposals with `fix propose`, one for the implementation and
one for the regression test. Use the same source snapshot and exact test
command in both. The patches must touch disjoint paths. Inspect both and
choose a complete diagnostic line expected on the unfixed code.

```sh
kaji fix regression "$fix" "$fix_digest" "$test" "$test_digest" "$pair" "AssertionError: expected right"
kaji fix show "$pair"
kaji fix verify "$pair" PAIR_DIGEST
```

Review the combined patch, the independent test patch and the expected
failure before verification. The baseline runs the command on the original
base plus the test patch in an isolated copy. It must exit with code 1–124
and include the exact line in stdout or stderr. A passing baseline,
unrelated failure, timeout or truncated output cannot advance the run.
Only then does the same command run against the combined changes.

Inspect both reports to confirm why the assertion failed. A matching
message alone cannot establish causality. Use the latest pair digest
for acceptance or discard. Both pending inputs remain separate and
unchanged. Pair a revised fix with the original test proposal again.
Forking or combining the pair would drop its regression baseline, so Kaji
rejects those operations. The paired workflow leaves the checkout untouched.
