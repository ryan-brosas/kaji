# Check and run a saved Kaji program

The [opt-in inspect build](inspect.md) runs a saved `kaji-rust/1` block
offline. It needs no model, credentials, Git checkout or session directory.
A program is UTF-8 source of at most 8,192 bytes. The
[guest compiler and VM](../planning/guest-release-a.md) enforce the same
read-only language and budgets used by guest mode.

## Try it

With the inspect binary on your path, start in an empty directory on a
[supported Linux filesystem](inspect.md#install-a-private-copy).

```sh
cat > review.kaji <<'EOF'
{
    let hit = kaji.grep("fn load(").await?;
    Ok(kaji.read(hit, 1).await?)
}
EOF
kaji program check review.kaji
printf '%s\n' 'fn load() {}' > lib.rs
printf '%s\n' 'fn save() {}' > other.rs
kaji program run review.kaji --file lib.rs --file other.rs
```

`check` reads only the program and verifies the compiled image. The
`bounds` object reports maximum child calls, parallel calls, collector
pushes, page bytes and VM fuel. This example reserves two calls and
8,192 page bytes. Checking stores no permissions or executable artifact.

`run` reads and compiles the source again before opening the workspace.
The example returns the line from `lib.rs`. Run it with only
`--file other.rs` and the search returns `missing_hit`. Granting a
program file as input to the CLI does not add it to the search.

## File access and output

- Supply 1–32 distinct `--file` paths relative to the **working directory**.
  The program cannot add paths. Directory grants, symlinks, parent traversal
  and mount crossings are excluded. Use ordinary UTF-8 text files up to
  1 MiB. The [workspace restrictions](inspect.md#read-and-disclosure-limits)
  still apply. A missing file grants no access to descendants.
- Each invocation starts with new handles and a fresh budget of 32 child
  calls and 16 MiB of physical file reads. Evidence checks count toward
  that allowance. Kaji rechecks earlier receipts as it executes the program.
- A completed run prints one version 1 JSON object. `result.Ok` holds the
  return value or `result.Err` holds the guest error. `evidence` contains
  successful pages in request order, including paths, revisions, byte
  ranges and any text read, even if the program omits it from the result.
  `calls` and `bytes_read` report actual usage. Treat the entire output as
  private. A handle from this report grants no access in a later run.
- Exit 0 means the check passed or the program returned `Ok`. Exit 1
  includes guest errors, invalid source, denied grants and runtime failures.
  A guest error retains the JSON report. Admission and runtime failures
  write a diagnostic to stderr. Compiler diagnostics use half-open UTF-8
  byte ranges. Exit 2 means the command arguments were invalid.

For an embedded caller, enable the runtime's `guest` feature and call
`kaji_runtime::program::check(source)` or
`kaji_runtime::program::run(root, files, source)`. The host supplies the
root and file list. Run the synchronous function on a blocking worker in
an asynchronous host.

A host that needs to compare file versions can call
`kaji_runtime::program::revisions(root, files)`. It reads the granted files
and returns sorted path and revision pairs. Missing files and incomplete
scans fail this check. The comparison does not lock files or grant access
to a subsequent run.
