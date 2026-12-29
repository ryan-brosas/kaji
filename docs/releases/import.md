# Import a trusted local MCP tool

The Linux [inspect build](inspect.md) includes a one-shot MCP stdio client.
An operator can list and call explicitly approved read-only tools.
You can [bind a result before execution](#use-a-lookup-as-program-input)
or let a saved program [request a search term](#request-a-search-term-during-execution).
Models cannot invoke imported tools. An embedded Rust host can
[share approved metadata](#share-catalog-metadata-with-a-guest-model) with a guest model.
Imported tools stay outside the [outward-facing MCP server](mcp.md).
There is no HTTP transport,
credential forwarding, automatic reconnection or install step.

## Prepare a private registration

Use only trusted, reviewed standalone servers. Choose a private directory
(mode 0700) outside both the working directory and any Git checkout. The
current user must own it and both files below. Use canonical absolute
paths and regular files without symlinks or hard links.

* Install the reviewed executable as `server` (mode 0700, up to 32 MiB).
  Use a Linux ELF executable or a self-contained Python script starting
  exactly with `#!/usr/bin/python3 -IBS` followed by a newline. Kaji passes
  no command-line arguments. The server must work without user files.
* Create `PROFILE.json` (mode 0600, up to 8 KiB). Pick a unique server ID
  and allow 1–16 distinct tool names. Use 1–64 ASCII letters, digits,
  underscores or hyphens per name. Classify the effects yourself.

```json
{"id":"docs","read_only":["lookup","status"]}
```

```sh
profile=/trusted/docs/PROFILE.json
kaji import register "$profile"
kaji import list "$profile" REGISTRATION
kaji import call "$profile" REGISTRATION docs.lookup DIGEST "argument text"
kaji import call "$profile" REGISTRATION docs.status STATUS_DIGEST
```

`register` prints the registration fingerprint without launching the
server or writing a registry. Review the profile and executable before
using its `registration` value in place of REGISTRATION. `list` starts
the approved image and returns the handshake, permitted aliases, wire
names, schemas and descriptor digests. Treat the metadata and descriptions
as untrusted. Inspect each descriptor before substituting its own `digest`
for DIGEST or STATUS_DIGEST.

A call opens a fresh channel and repeats discovery. The digest binds the
registration, negotiated version, capabilities, server identity and exact
tool descriptor. A missing or changed descriptor blocks invocation. A
changed registration requires fresh review. Output is withheld if the
registration changes before orderly shutdown.

## Search an approved catalog

Use `import list` to review the approved descriptors. Save the top-level
`catalog` fingerprint separately from each tool's `digest`. To find a
lookup tool without calling it, save this program as `discover.kaji`.

```rust
{ Ok(kaji.tool_search("lookup")) }
```

From the project root, grant the program its usual explicit files.

```sh
kaji import explore "$profile" REGISTRATION CATALOG --guest discover.kaji --file src/lib.rs
```

This starts the reviewed server and repeats discovery. The host closes
the channel before compiling the program. The fingerprint covers the
registration, handshake and sorted set of approved aliases, descriptor
digests and field names. Page order alone can change. A different tool
set, schema or handshake requires a new review.

The four methods below are synchronous. Each takes one string literal.

| Expression | Result |
| --- | --- |
| `kaji.tool_search("look")` | Sorted aliases containing `look`, case-sensitive. An empty string matches all. The guest receives `Some` with a list or `None` for no matches. JSON shows an array or `null`. |
| `kaji.tool_input("docs.lookup")` | Name of the required string argument, or an empty string for no arguments |
| `kaji.tool_output("docs.lookup")` | Required string result field, or an empty string if none is declared |
| `kaji.tool_digest("docs.lookup")` | Approved descriptor fingerprint |

Search accepts up to 129 ASCII letters, digits, dots, underscores and
hyphens. The other methods require an exact approved alias. Only the
filtered list of up to 16 tools is visible. Descriptions stay outside the
program. Local reads stay within the file grants. The report separates
local calls from `import.calls`, which is zero for discovery. Keep
`import.catalog` with the image ID to identify the entire snapshot.
The image alone covers only what the program compiled.

This command cannot call an imported tool. For a lookup, review the
specific tool digest and use `import run` in a separate invocation.

## Share catalog metadata with a guest model

On Linux with the `guest` and `deepseek` features, a Rust host can attach
one reviewed [catalog](../../packages/kaji-runtime/src/program/import.rs)
when opening a guest session. Only use this option if the selected
provider may receive the approved aliases, field names and descriptor
digests. The catalog digest is part of the model instructions.

```rust
let options = options.with_catalog(&catalog, approved_digest)?;
let session = Session::open(options).await?;
```

Construct `Catalog` from the filtered tool summaries and handshake.
Pass the digest retained at review time. The host checks the pin before
opening the journal. Use the same snapshot on resume, when projecting
context and when reviewing a replacement request. A new handshake or
changed descriptor needs fresh review and a new session even if the
model never searched for that tool.

The model can use the four discovery methods above in `fabric_exec`.
It can also run ordinary local programs. The session holds no server
channel or callback. Search adds no file reads or evidence, and the
results are untrusted metadata. A saved transcript or request preview
can contain the disclosed values. Keep both private.

## Use a saved listing with the CLI

On Linux, save the result of `import list` in a new private directory
outside any checkout. Listing starts the approved server. Inspect the
saved JSON, including every alias and field name, before allowing a model
to see the metadata. Keep the reviewed `catalog` digest separately.

```bash
saved=$(mktemp -d "$HOME/kaji-catalog.XXXXXXXX")
(
    umask 077
    kaji import list "$profile" REGISTRATION > "$saved/list.json"
)
```

For example, try this from the [scripted fixture](inspect.md#install-a-private-copy).
Replace `CATALOG` with the digest you approved.

```bash
kaji ask --state-dir "$saved/session" --profile scripted --mode guest \
  --disclose-catalog "$saved/list.json" CATALOG \
  'Where does this CLI reject extra arguments, and which test covers it?'
```

The scripted answer still follows its recording. A live provider can
receive the catalog digest and discover aliases, descriptor digests and
field names. The CLI recomputes the digest from the saved snapshot. It
never contacts the server on this path. Changes on the server since
listing are invisible. To refresh the snapshot, list and review again.

Pass the same flag on guest commands that take `--profile`, including
resume, context preview and recall. Use an absolute path to a private
regular file of at most 256 KiB. A missing or changed catalog cannot
authorize a new turn in the original session. History and final status
remain available without the file. Discovery grants no permission to
call a tool.

## Use a lookup as program input

Suppose the approved `ci.lookup` tool takes a revision and returns the
name of one failing check. Save the following as `regression.kaji`.

```rust
{
    let hit = kaji.grep(kaji.payload("check")).await?;
    Ok(kaji.read(hit, 1).await?)
}
```

After reviewing the registration and descriptor above, run the lookup
and local search from your checkout. Replace the uppercase placeholders
with the approved values. Omit `--text REVISION` for a no-argument tool.

```sh
kaji import run "$profile" REGISTRATION ci.lookup DIGEST --text REVISION \
  --bind check regression.kaji --file tests/cli.rs
```

Kaji checks the grant names and compiles the program with a placeholder
before starting the server. The compiled program must reference the selected
key. A reference in an unused helper does not count. An invalid program
or a missing input stops the lookup.

The server must return one nonblank text block. Kaji compiles the program
again with that string. If the text fails a check, such as the rules for
a file path, Kaji stops before reading granted files. Kaji takes the file
snapshot after the lookup and checks it again around execution.
The program file and registration must still match at publication.
A lookup can therefore have run even when a later error withholds output.
There is no automatic retry. The server never sees the program or grants.

The JSON contains the usual program result and local evidence. `calls`
and `bytes_read` count the guest execution, excluding grant snapshots.
`import.calls` counts the single tool invocation separately from discovery.
The `import.receipt` fingerprint binds the registration, alias, descriptor,
optional argument, program identity, image and sorted file revisions.
The image covers the source, key and exact text.
The fingerprint identifies the inputs for comparison. It is neither a
signature nor a durable record of a unique invocation.

A tool error, ambiguous response or timeout yields no program output.
A completed guest error returns JSON with `isError: true` and exits 1.
Treat evidence and result text as private, untrusted data. The program
can return the input itself or use it to select a granted file.

## Request a search term during execution

Use `--guest` when a local check determines whether a lookup is necessary.
For example, save this program as `conditional.kaji`. It asks the approved
CI tool for a failing check only if the granted files mention the test suite.

```rust
{
	let guards = kaji.grep_all("mod tests").await?;
	if guards.is_empty() {
		Ok(None)
	} else {
		let query = kaji.import_query("ci.lookup").await?;
		let hit = kaji.grep(query).await?;
		Ok(Some(kaji.read(hit, 1).await?))
	}
}
```

Supply the same reviewed registration and digest as above.

```sh
kaji import run "$profile" REGISTRATION ci.lookup DIGEST --text REVISION \
	--guest conditional.kaji --file src/lib.rs
```

Use exactly one lookup with the literal alias you approved. Choose
`import_query`, [`import_field`](#use-a-declared-string-field) or
[`import_list`](#use-a-list-of-checks). The call can occur in a branch.
Keep it outside loops, helpers, callbacks and parallel calls.
The guest cannot supply the argument.
The server receives only the operator's input. Whether the server receives a
request can reveal the outcome of the branch. Use only a trusted server.

Kaji checks the program, registration, alias and file snapshot before
execution. If the branch skips the call, Kaji starts no server, reports
`import.calls` as zero and returns a null receipt. It cannot check a live
descriptor on that path. When the call runs, Kaji checks the descriptor
again before dispatch. Each search term must be a nonblank string of at
most 128 UTF-8 bytes with no carriage return or newline. Use these values
for literal searches. They cannot supply file grants or globs.

The static limit of 32 calls includes the query. The report counts local
calls and evidence separately. The image covers the program and alias.
The receipt also covers the returned text. Treat any program output as
private. A tool failure stops execution and withholds earlier evidence.
The lookup can finish even if the program later fails. Kaji never retries
it automatically. By default the client keeps no record after exit.

## Use a declared string field

Run `kaji import list` and review the permitted tool's descriptor. Each
listing includes a `guest.query` expression that reads the entire text
block. If the output schema requires one string, the listing also includes
a `guest.field` expression that reads just that value.

For example, if `ci.lookup` returns `{"check":"rejects_extra_arguments"}`,
use the listed expression in the conditional program above.

```rust
let query = kaji.import_field("ci.lookup", "check").await?;
```

Run the same `--guest` command with the approved digest. The program
receives `rejects_extra_arguments`. Kaji checks the literal field against
the approved schema before calling the tool. It verifies the full response
and its JSON text mirror before extracting the string. The usual search
term limits apply to the extracted value.

Changing the field changes the program image. `--record` saves only
the validated term. Neither recording mode can resume under a different field selection.
This lookup cannot enumerate tools, change the alias or supply arguments.
Use [catalog search](#search-an-approved-catalog) separately for discovery.

## Use a list of checks

If the descriptor declares a bounded array of strings, `kaji import list`
includes a `guest.list` expression. For example, a tool named `docs.lookup`
could declare this output schema.

```json
{
  "type": "object",
  "properties": {
    "checks": {"type": "array", "items": {"type": "string"}, "maxItems": 8}
  },
  "required": ["checks"],
  "additionalProperties": false
}
```

Use the listed expression once, then loop over the result locally.

```rust
{
    let checks = kaji.import_list("docs.lookup", "checks").await?;
    let mut counts = kaji.collector(8)?;
    for check in checks {
        let hits = kaji.grep_all(check).await?;
        counts.push(hits.len())?;
    }
    Ok(counts)
}
```

The tool receives one request. Kaji checks the array against the declared
limit and validates every term before the first search. For a response
of `{"checks":["needle","missing","other"]}` and one match each for
`needle` and `other`, the result is `[1,0,1]`. Order and duplicates survive.
An empty array returns an empty collection and still has a receipt.
The compiler budgets for eight iterations even if the schema sets a
smaller limit.

## Recover a conditional lookup

Choose what to save with `--guest` before starting the program.

| Option | Private run file | What happens on resume |
| --- | --- | --- |
| `--record RUN` | The validated term, compact list or skip decision | Run the local program again with fresh handles |
| `--record-report RUN` | The decision, result, local evidence and execution costs | Return the completed report after checking the grants |

Both files contain plaintext. **A report can include local file excerpts
and paths even when the guest returns only a count or skips the lookup.**
Choose a new absolute filename in a private directory like the one you
[prepared for registration](#prepare-a-private-registration). Keep it
private and in place.

```sh
run=/trusted/ci/check-27.run
kaji import run "$profile" REGISTRATION ci.lookup DIGEST --text REVISION \
	--guest conditional.kaji --record "$run" --file src/lib.rs
```

Kaji creates the file exclusively and saves the request fingerprint
before starting the server. With `--record` it saves the validated term
or compact JSON array before the guest uses it, or a skip decision at
completion. For exact recovery replace `--record` with `--record-report`.
Kaji then saves the decision and complete report together before writing
stdout. An interruption before that save leaves the run uncertain, even
if the server replied. The original report includes `import.replayed: false`.

If you lose the output, replace either recording option with `--resume`
and keep the other inputs unchanged.

```sh
kaji import run "$profile" REGISTRATION ci.lookup DIGEST --text REVISION \
	--guest conditional.kaji --resume "$run" --file src/lib.rs
```

Kaji checks the registration, alias, descriptor digest, argument, program,
workspace and granted file revisions. It never starts a server on resume.
The report shows `import.replayed: true`, `import.calls: 0` and the
original receipt, or a null receipt for a skipped lookup. The saved value
describes the earlier response. It cannot confirm current server data.

For a completed report, `calls` and `bytes_read` describe the original
guest execution. Checking file revisions still reads the granted files,
as it does for a fresh invocation. These grant checks are separate from
the guest counters. Resume executes no guest instructions, installs no
handles and runs no guest searches. The saved handle strings identify
historical evidence only. The file checksum detects damage. Anyone who
can rewrite the file can also replace the checksum.

If Kaji reports `import_uncertain`, the original process may still be
running or the server may have received a request with no saved result.
Wait for the original process to finish. Check the server's records before
authorizing any new call. Never delete the file to retry a pending run.
Keep the original file even if you have a copy. A copy cannot resume it.

## Results and limits

The client accepts MCP `2025-11-25` with a static tools capability.
Servers may also advertise prompts, resources, logging and completions.
Their advertisements are pinned in the handshake. The client uses only
`tools/list` and `tools/call` after initialization.
It supports closed object input and output schemas with
`additionalProperties: false` and either no properties or one required
plain string. An output object may instead require one array of strings
with an explicit integer `maxItems` from 1 through 8. Inputs cannot be
arrays. Supply the input string as one argument of at most 1,024 UTF-8
bytes. The listing includes an advertised `outputSchema` and the descriptor
digest binds it. Keep secrets out of arguments, profiles and output. Shell
history and process listings may retain them.

Each connection allows 4 listing pages, 32 advertised tools and at most
one invocation. The client accepts one newline-terminated JSON-RPC response
per request, up to 32 KiB per frame. It rejects reverse requests, progress,
schema references, resource links, media and independent structured results.
For a successful result with a declared output schema, `structuredContent`
must be an object that matches the schema. The result must also contain one
text block that parses to the same object with unique keys. A direct
`call` returns the text. Without an output schema,
`structuredContent` is optional. On a tool error, Kaji does not require the
declared shape. In both cases, any `structuredContent` must still match one
text block with unique keys. The [Kaji server](mcp.md) uses this mirrored
shape. The sandbox cannot launch a checkout-backed `kaji mcp serve`
invocation that requires arguments or files.

Successful output is JSON with `isError: false` and an `untrusted_text` array
of up to 8 blocks totaling 8 KiB. The array may be empty when no output schema
is declared. Tool errors keep the text and set `isError: true` with exit status
1. Protocol errors, timeouts and lost connections fail with a diagnostic and
no result. Kaji does not retry a failed call. Never run returned text as
instructions. Check failures before any manual retry.

The host needs Bubblewrap, Linux user and PID namespaces, a merged
`/usr`, GNU timeout and prlimit. Kaji stages the exact pinned bytes in the private registration
directory and mounts only that file at `/server`. The directory must
allow temporary file creation. Use an executable filesystem for ELF
servers. After an interrupted host process, check for leftover
`.kaji-import-*` copies when no sessions are running. The server runs in
an empty read-only `/work`, with a cleared environment, system binaries and
libraries, no checkout and no host network. A private PID namespace bounds
descendants. The server has a three-second wall deadline and the exchange
has four seconds including shutdown. Per-process limits include two CPU
seconds, 256 MiB of address space and 64 file descriptors. No unsandboxed
fallback is available. These limits provide no aggregate cgroup quotas
or syscall filtering. Keep the host and its system libraries trusted.
