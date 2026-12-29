# Check and run a saved Kaji program

The [inspect](inspect.md) and [remote](remote.md) builds run a saved `kaji-rust/1` block
offline. It needs no model, credentials, Git checkout or session directory.
A program is UTF-8 source of at most 8,192 bytes. The outer braces are
optional. A bare block body still needs a final result expression. The
compiler checks the original tokens and keeps their byte ranges. The
[guest compiler and VM](../planning/guest-release-a.md) enforce the same
read-only language and budgets used by guest mode.

## Try it

With either binary on your path, start in an empty directory on a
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

## Require a reviewed program

`check` also reports the required image reader in `profile`, the sorted
set of guest request names in `operations` and a 64-character `image` ID.
For the example above the profile is `ReleaseA` and the operations are
`grep` and `read`. The compiler includes calls from conditional paths.
A loop can invoke the same operation several times. Use `bounds.calls`
for its maximum work.

Keep the ID from the reviewed check output. To run those exact instructions,
pass it before the first grant.

```sh
kaji program run review.kaji --expect-image "$reviewed_id" --file lib.rs
```

Kaji compiles and verifies the program again. A different source, catalog
or compiled image fails with `image_mismatch` before the workspace opens.
The ID grants no permissions and does not pin file contents. The granted
files are read in their current state. In Rust use
`program::requirements(source)` and
`program::run_checked(root, files, source, &reviewed.image)`.

## Run the VM in a Linux worker

For a saved program that reads local files, add `--isolated` after
`--payloads-stdin` if present and before the image ID or file grants.

```sh
kaji program run review.kaji --isolated --expect-image "$reviewed_id" --file lib.rs
```

Kaji runs the verified image in a fresh Bubblewrap process. The worker
gets no workspace mount, host network or inherited environment. It can
request reads over a private socket. The host checks the requests against
the image and file grants, charges the reads and rechecks their evidence
after the worker exits. Treat guest output as data. Only the host supplies
the evidence list.

Use an unprivileged account. The worker has 256 MiB of address space,
an 8 MiB stack limit and eight CPU seconds. Kaji sets `RLIMIT_NPROC` to
one. Linux exempts the real host root user from that limit.
The ten-second deadline starts at worker
launch, after reading inputs and compiling. It includes file access and
the final checks. Cleanup can take longer. A blocked host read may retain
a cancelled thread until the kernel returns. It cannot publish a late result.

This path requires Linux user namespaces, `/usr/bin/bwrap` and
`/usr/bin/prlimit`. Setup failure (`guest_sandbox_unavailable`), a missed
deadline (`guest_deadline`), a bad worker reply (`guest_worker_protocol`)
or stale evidence (`guest_evidence_revoked`) withholds the report. Kaji
never retries the program in process. If shutdown is unconfirmed
(`guest_shutdown_unconfirmed`), check the worker before another run.

An embedded Linux host can call `Invocation::run_isolated` only when its
own executable implements the Kaji worker entry point. Ordinary runs,
model sessions and catalog imports keep their existing execution paths.

## Count matches

Save this as `count.kaji` and run `kaji program run count.kaji --file lib.rs`
with the file from the first example. Both lookups run. Only `load` matches,
so the result contains `[false, 1]`. A failed search propagates its error.

```rust
{
    let mut hits = kaji.collector(2)?;
    for query in ["load", "save"] {
        if let Some(hit) = kaji.lookup(query).await? { hits.push(hit)?; }
    }
    Ok((hits.is_empty(), hits.len()))
}
```

The [length methods](../planning/guest-release-a.md#lengthsv1) leave the
collector available for more pushes or for returning the hits.

## Discover built-in reads

Use a literal fragment of a method name to find matching reads in a saved
program or a model-authored guest block.

```rust
{ Ok(kaji.sdk_search("read")) }
```

The result is `Some` with descriptions for `read`, `read_at` and
`read_next`, in name order. The arrow describes the successful value
after `.await?`. A `List` describes the result shape. Let the checker
infer its type. The search itself takes no `await`, consumes no read
budget and provides no evidence to cite.

Match bare names case-sensitively. Use up to 129 ASCII letters, digits,
dots, underscores or hyphens. An empty string lists all twelve methods.
An unmatched fragment such as `"kaji.read"` returns `None`. The checker
embeds the descriptions in the compiled image. It sees no granted paths,
Inspector handles or [imported tools](import.md#search-an-approved-catalog).

For `file` and `ls`, pass an exact relative path as a literal or
`kaji.payload("key")` with the key supplied. Use `"."` for the root
directory. [Directory entries](#list-granted-names) are names. Use
[`find`](#find-granted-files) for file handles. For checked text,
start with a literal or supplied payload. The checker must be able to
validate its use. Globs and queries take 1 to 128 bytes. Globs must
be relative without `..`. Queries must fit on one line.

`grep` requires one hit. `lookup` also accepts zero hits and returns
`None` in that case. Both reject multiple hits. `grep_all` accepts
zero to eight hits. The same limits apply to the single-file `_in`
forms. [Line numbers](#read-a-known-location) start at one. Use
[`read_next`](#continue-a-partial-read) only on a partial page.

## Read several matches

When a name appears in both a comment and a definition, use
`kaji.grep_all("load")` to keep every hit under the current grants.
To search a single file, use `kaji.grep_all_in(file, "load")` as below.
Save this block as `matches.kaji` and run
`kaji program run matches.kaji --file lib.rs`.

```rust
{
    let file = kaji.file("lib.rs").await?;
    let hits = kaji.grep_all_in(file, "load").await?;
    let mut out = kaji.collector(8)?;
    for hit in hits {
        out.push(kaji.read(hit, 1).await?)?;
    }
    Ok(out)
}
```

A complete miss returns an empty list. Up to eight literal matches are
returned in dispatcher order, including repeated occurrences on one line.
If more than eight match, narrow the query or file scope. A complete
oversized result returns `match_limit`. A paged or partial search returns
`incomplete_search`. Neither returns a shortened list. Use `grep` or
`lookup` when more than one hit should fail.

## Read one match by position

Use a zero-based position when order matters. This block reads the second
match. If the complete search finds zero or one match, it returns
`Ok(None)` and spends only the search call.

```rust
{
    let hits = kaji.grep_all("target").await?;
    if let Some(hit) = hits.into_iter().nth(1) {
        Ok(Some(kaji.read(hit, 1).await?))
    } else {
        Ok(None)
    }
}
```

The iterator consumes the list. Use `.rev().nth(0)` after `.into_iter()`
for the last item. Search errors still propagate through `?`. A partial
listing only establishes positions in the returned page.

For a local collection of numbers or booleans, `values.get(i).copied()`
returns an optional scalar and leaves the collection available. Use an
integer expression such as `offsets.len()` or a literal from 0 through
65,535. Bracket indexing and storing borrowed elements are unsupported.
Both operations require an [IndexedV1 reader](../planning/guest-release-a.md#indexedv1).

## Inspect a match before reading it

Match `hits.get(i)` directly to check a line number while keeping the hits
available. This program returns the first matching line number and its page,
or two empty options when there are no matches.

```rust
{
    let hits = kaji.grep_all("target").await?;
    let line = match hits.get(0) {
        Some(hit) => Some(hit.line),
        None => None,
    };
    if let Some(hit) = hits.into_iter().nth(0) {
        Ok((line, Some(kaji.read(hit, 1).await?)))
    } else { Ok((line, None)) }
}
```

Use `match` with `Some(name)` and `None`, or `if let Some(name)`, directly
on a local collection's `.get(i)`. Read `hit.line`, use `text.len()` for
UTF-8 bytes or `text.is_empty()`, or copy a number or boolean with `*name`.
You can pass the binding to a synchronous helper taking a shared input.
Finish both branches before moving the collection, pushing to it or
awaiting a tool. Store the resulting number or boolean if you need it later.
These lookups require a [BorrowedV1 reader](../planning/guest-release-a.md#borrowedv1).

## Filter hits by line number

Use `<`, `<=`, `>` or `>=` to compare integers, including line numbers
and lengths. This program reads hits on lines 2 through 4 in search order.

```rust
{
    let hits = kaji.grep_all("target").await?;
    let mut out = kaji.collector(8)?;
    for hit in hits.into_iter().filter(|h| h.line > 1).filter(|h| h.line <= 4) {
        out.push(kaji.read(hit, 1).await?)?;
    }
    Ok(out)
}
```

The checker still reserves up to eight reads. Only matching hits incur
read charges. You can compare a length against zero on either side of
the operator. A read count must stay positive. These comparisons require
an [OrderedV1 reader](../planning/guest-release-a.md#orderedv1).

## Read a known location

When a function name also appears in comments, select its file and line
directly. This example reads the second line of `lib.rs`.

```sh
printf '%s\n' '// fn load() changed' 'fn load() {}' > lib.rs
printf '%s\n' '// See fn load()' > other.rs
cat > line.kaji <<'EOF'
{
    let file = kaji.file("lib.rs").await?;
    Ok(kaji.read_at(file, 2, 1).await?)
}
EOF
kaji program run line.kaji --file lib.rs --file other.rs
```

`file` accepts an exact relative path of up to 128 UTF-8 bytes.
Use a string literal in a saved program. A model request can also
supply a [named input](#named-strings-in-a-guest-request).
Glob syntax, backslashes, control characters, empty or single-dot path
components and `..` are rejected. One `find` call must return a complete
result with exactly that path. An absent or ungranted path returns
`missing_file` without dispatching a read.

`read_at(file, line, count)` consumes a `File` from `file` or `find` and
returns a `Page` starting at the one-based line. Use a count from 1 to 64.
The usual guest integer literals range from 1 to 65,535. Each read costs
one child call and reserves 8,192 page bytes, including in `join2`.
Kaji rechecks the granted revision on resume. Source-only programs using
either operation use the `ExactV1` image profile. Older programs retain
their original image format and fingerprints.

## Continue a partial read

A page may end partway through a long line. To get the next bytes, pass
the page itself to `read_next`. This block returns the second line of
the two-line file above.

```rust
{
    let file = kaji.file("lib.rs").await?;
    let first = kaji.read(file, 1).await?;
    Ok(kaji.read_next(first, 1).await?)
}
```

A continuation starts at the previous end byte. It resumes within the
same line if the page reached its byte limit. Counts range from 1 to 64.
Each continuation reserves one read and 8,192 page bytes. A final page
returns `Err("no_continuation")` without another call. In `join2`, this
is an outer error and neither lane runs. Return the pages you want the
model to see. A saved program's local evidence includes all completed
reads. Continuing requires `ContinuationsV1` or a later image profile.

### Stop at the end of the file

Check `page.complete` before continuing when the file might fit in one
page. This program returns the first page if it reaches EOF. Otherwise
it reads one more page and returns that page, which may still be partial.

```rust
{
    let file = kaji.file("lib.rs").await?;
    let page = kaji.read(file, 1).await?;
    let last = if page.complete { page } else { kaji.read_next(page, 1).await? };
    Ok(last)
}
```

You can also read `page.line` (the first line, counted from 1) and
`page.start` and `page.end` (file byte offsets, counted from 0 with the
end excluded). Two pages can start on the same line. These fields leave
the page available to return or continue. Checking them costs no tool
calls. The example reserves three calls and uses two if the first page
is complete. See [PageInfoV1](../planning/guest-release-a.md#pageinfov1)
for reader compatibility.

## Named strings in a guest request

In a model turn, `fabric_exec` accepts an optional `payloads` object
alongside the required `source`. A guest can obtain a string by its
literal name without `.await` or `?`. For example, this request searches
the granted files for one occurrence of `fn load(`.

```json
{
  "source": "{ let q = kaji.payload(\"query\"); Ok(kaji.grep(q).await?) }",
  "payloads": {"query": "fn load("}
}
```

Send an object in `payloads`. Kaji also accepts Fabric's older `strings`
name, or a map encoded as JSON once or twice. Only the container is
decoded. All forms share the same input limits and repeat counter. A
request containing both field names or duplicate keys is rejected. The
journal retains the original tool arguments.

Kaji parses only `source` as code. Payloads may contain quotes, newlines
and other text. Each use creates an owned `String` and counts against the
guest memory budget. Tool limits still apply. For example, a multiline
payload cannot be a grep query. A missing key or invalid argument rejects
the program before its first tool call.

For an exact path, `kaji.file` accepts a direct reference to a named string.
The checker resolves the value before dispatch. Variables and computed
keys are rejected. The path must pass the same checks as a literal and
cannot expand the operator's file grants.

```json
{
  "source": "{ let f = kaji.file(kaji.payload(\"file\")).await?; Ok(kaji.read_at(f, 1, 1).await?) }",
  "payloads": {"file": "lib.rs"}
}
```

A successful request uses one exact find and one read. Changing the
payload on resume invalidates the pending invocation.

Use at most 16 distinct keys of 1–64 ASCII letters, digits, underscores,
periods or hyphens. Values together may contain up to 8,192 UTF-8 bytes.
The complete JSON arguments must fit in 65,536 bytes. Keep secrets out
of payloads because the journal retains the request.

A nonempty map selects the `InputsV1` profile and pins every key and
value, including unused ones. Changing any of them prevents resuming
the saved program. Reordering keys has no effect. Omitting `payloads`
and supplying `{}` are equivalent. For saved programs use the same map on stdin.

## Bind named inputs to a saved program

Use `--payloads-stdin` immediately after the source file for both
`check` and `run`. Supply one JSON object of strings. The flag accepts
the map itself, without a `payloads` wrapper. Standard input and the
combined encoded request each have a 65,536-byte limit.

```sh
cat > path.kaji <<'PROGRAM'
{
    let f = kaji.file(kaji.payload("file")).await?;
    Ok(kaji.read_at(f, 1, 1).await?)
}
PROGRAM
printf '%s\n' '{"file":"lib.rs"}' > inputs.json
kaji program check path.kaji --payloads-stdin < inputs.json
```

After reviewing the program and map, set `reviewed_id` to the reported
image ID and grant the file separately.

```sh
kaji program run path.kaji --payloads-stdin --expect-image "$reviewed_id" --file lib.rs < inputs.json
```

The checker reports requirements without echoing the strings. The program
can return its inputs, so keep them and its output private. Changing any
value invalidates the reviewed ID. Selecting a file through a payload
still requires a grant. In Rust, `program::Invocation::bind(source, map)`
takes a `BTreeMap<String, String>`. Use `requirements()`, `run()` or
`run_pinned()` on the returned invocation. Each run checks fresh grants.

## File access and output

- Supply 1–32 distinct `--file` paths relative to the **working directory**.
  The program cannot add paths. Directory grants, symlinks, parent traversal
  and mount crossings are excluded. Use ordinary UTF-8 text files up to
  1 MiB. The [workspace restrictions](inspect.md#read-and-disclosure-limits)
  still apply. A missing file grants no access to descendants.
- Each invocation starts with new handles and a fresh budget of 32 child
  calls and 16 MiB of physical file reads. Evidence checks count toward
  that allowance. Kaji rechecks earlier receipts as it executes the program.
- A local `join2` waits for both workers. If one read panics and unwinds,
  that lane returns `Err("Unsupported")`. Its sibling keeps its own result.
  Kaji charges bytes already read by either worker and publishes handles
  only for successful reads. A process abort still interrupts the run.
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

### Repeated calls

Within one turn the third consecutive identical program triggers a
warning in the next model request. The sixth rejects its entire batch
before any sibling runs. A different source string or payload value
resets the count. Display IDs, key order and explicit empty maps do
not affect it. The counter uses the original batches, including any
exchanges omitted to fit the context limit. Each new turn starts fresh.

## Find granted files

Use `kaji.find("**/*.rs").await?` for up to eight files. To count a larger
set of granted files, pass an integer literal from 1 through 32.

```rust
{
    let files = kaji.find("**/*.rs", 32).await?;
    Ok(files.len())
}
```

Both forms return file handles in direct Find order. An incomplete search
returns `incomplete_search`. A complete result above the chosen limit
returns `find_limit`. Narrow the glob to reduce the match count.

Find costs one child call. A lookup for each of 32 files would exceed the
32-call turn budget. Iterate over `files.into_iter().take(2)` to budget for
two lookups. This limits subsequent work, leaving the search unchanged.

A saved program can return the whole list. In a model session, every
returned handle takes space in the next request. Prefer a count or a few
selected results. If the latest exchange cannot fit, the turn fails with
`context_limit` instead of sending a partial result.

## List granted names

To see the immediate entries in the workspace root and one directory,
save this block as `names.kaji`.

```rust
{
    let root = kaji.ls(".").await?;
    let src = kaji.ls("src").await?;
    Ok((root, src))
}
```

For an existing tree containing these three files, run

```sh
kaji program run names.kaji --file README.md --file src/main.rs --file src/bin/check.rs
```

The result contains `[["README.md","src/"],["bin/","main.rs"]]`.
Directories have a trailing slash. Only names backed by a granted file
appear. An empty list cannot distinguish a missing directory from a
directory without any grants. Each call uses one `find` search and can read
matching granted files to verify their revisions. The CLI evidence includes
those paths. A partial scan returns `incomplete_search`.

Pass `"."` or an exact relative directory of up to 125 UTF-8 bytes,
without globs, traversal or a trailing slash. A named string payload also
works in a model request. Results are strings. Use `kaji.find` or
`kaji.file` when the next operation requires a file handle.

## Choose one match with a fold

Use `fold` when a bounded list should produce one value. This program
reads only the last candidate, falling back to one unique marker when
the candidate list is empty.

```rust
{
    let hits = kaji.grep_all("candidate").await?;
    let first = kaji.grep("fallback").await?;
    let selected = hits.into_iter().fold(first, |_, hit| hit);
    Ok(kaji.read(selected, 1).await?)
}
```

Both searches always run. The callback receives the previous selection
and the next hit in list order. Here it discards the previous selection.
An empty list returns the seed unchanged. An incomplete search still
fails. Use a current [FoldsV1 reader](../planning/guest-release-a.md#foldsv1).
