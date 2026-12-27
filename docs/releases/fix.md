# Review a local fix

Build with `cargo build --release --locked --features fix`. This is a separate
opt-in Linux workflow. It takes a patch you supply. It never uses a model
or updates your branch. Use a trusted standalone Git checkout, a trusted
host PATH, and a private local filesystem. Keep the state directory under
a parent that only you can modify.

From the repository root, with Kaji on PATH and a test in committed HEAD,
choose a new directory outside the repository.

```sh
parent=$(mktemp -d)
state="$parent/review"
kaji fix propose "$state" /path/to/change.patch -- /usr/bin/python3 -B tests/check.py
kaji fix show "$state"
```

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

## Scope and recovery

Only the committed base enters the detached checkout. Staged and unstaged
changes and nonignored untracked names are listed as exclusions. The
approval binds the source path, filesystem identity, HEAD, Git status and
unstaged tracked contents. Untracked contents and ignored files are outside
this comparison. Kaji rechecks the source and the actual private tree before
acceptance. Preserve the private directory exclusively for Kaji until done.

The private checkout uses raw committed bytes, including when the source
uses working-tree line-ending conversion. The source index may be split.
Kaji reads index data in a private copy so Git can refresh it there.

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

Each irreversible step has a durable intent. If the last step is
`applying`, use `kaji fix resume "$state" DIGEST` before expiry. Recovery
can apply an unchanged base or adopt the exact expected candidate. A test
interrupted during dispatch has an unknown outcome and will never be
repeated automatically. Inspect the session and any `test-copy-*` leftovers
before discarding. A stale decision or an expired proposal cannot authorize
new work. Create a new proposal for a fresh attempt.
