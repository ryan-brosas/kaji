# Inspect a verified fix with Fovea or Contour

Use the Linux `fix` feature and the [local fix workflow](fix.md). After
`kaji fix verify` returns a passing candidate, you can request a Fovea map
or a Contour review before deciding whether to accept. Each invocation
runs one pinned tool. Both tools are optional. Inspection leaves the
decision journal, source checkout and candidate files unchanged.

## Prepare trusted tools

Obtain a trusted Linux Node executable and a standalone JavaScript CLI
bundle for each tool outside the project and fix directory. Consult the
[pinned upstream references](../planning/upstream.md#first-imports-to-evaluate)
and independently verify the origin of each file. Kaji does not install
packages. A launcher that imports sibling files, depends on a package
directory or downloads components needs a separately reviewed standalone
build. Node must work with the system libraries visible in the sandbox.

Use absolute canonical paths. Files must be regular, have one link, belong
to you or root, and deny group and world writes. The executable limit is
192 MiB. The `.js`, `.mjs` or `.cjs` bundle limit is 16 MiB. Keep the
files and their parent directories under operator control.

Compute and record the approved pins once during setup.

```sh
kaji fix adapter-pin /opt/tools/node /opt/tools/fovea.mjs
kaji fix adapter-pin /opt/tools/node /opt/tools/contour.mjs
```

Each line is a BLAKE3 fingerprint of the runtime and bundle, including
the script format. Computing it runs neither file. Store the pins outside
the project. Review updates before replacing an approved pin. A matching
pin confirms byte identity. It cannot establish trust in a new download.

## Inspect the candidate

Set `state` to the private fix directory and `digest` to the latest verified
digest from `kaji fix show`. Supply the previously approved pin for each
tool.

```sh
kaji fix adapter "$state" "$digest" fovea /opt/tools/node /opt/tools/fovea.mjs "$fovea_pin"
kaji fix adapter "$state" "$digest" contour /opt/tools/node /opt/tools/contour.mjs "$contour_pin"
```

| Tool | Fixed CLI arguments | Read-only input | Output |
| --- | --- | --- | --- |
| Fovea | `sketch /work 900` | Verified candidate files, excluding Git metadata | UTF-8 map |
| Contour | `review --root /work --json --max-tokens 1000` | Candidate files and a freshly constructed staged Git diff | Version 1 staged report |

Contour's synthetic commit uses the exact base tree. Its index points to
the tested candidate tree. This omits the source commit message, author,
history, refs, hooks and remotes. Use the outer report's `base` for the
original commit ID. Each report binds `output` to the adapter, pin, fix
session, journal revision, digest, base commit and candidate tree. Treat
the output as untrusted project content. Keep it private. Acceptance and
patch export remain separate local operations.

Kaji compares Contour's `baseline` with the synthetic commit ID. The
report must have `schemaVersion` 1, `root` set to `/work` and `target` set
to `staged`. The nonempty `changed` list must name every staged path
exactly once and no others. Git supplies the names with rename detection
disabled. A mixed-language change loses the entire report if the tool
omits one path. Matching names do not establish analysis quality or
confirm that every finding appears in the report.

## Limits and recovery

The operator's current fix digest and the approved tool pin are required.
Kaji holds the session writer lock and rechecks the source, candidate,
workspace identity and approval window before releasing output. A stale
or final session, tool mismatch, timeout, nonzero exit, oversized stream,
empty output or invalid UTF-8 on stdout yields no report. Contour JSON must
have unique keys, at most 32 levels and at most 1,024 entries per container.
If present, `truncated` must be boolean false. Inspect the session with
`kaji fix show` before retrying.

The [fix sandbox](fix.md) runs the copied executable and bundle in
`/tool`, with the verified copy in `/work`, no network access and no
inherited credentials. Standard tools and libraries remain visible.
The adapter has a 30-second execution deadline, 15 CPU seconds and 64 KiB
per output stream. Node runs in jitless mode with a 96 MiB old-space
limit. V8 needs additional virtual address space at startup, so adapters
use 1 GiB of address space with a 256 MiB data limit. Ordinary fix tests
retain their 256 MiB address-space limit. Interrupted staging directories
remain private under the session's `test-copy-` prefix.

Rust hosts can call `kaji_runtime::fix::adapter::{pin, inspect}`. Both
functions perform blocking local I/O. The [offline tests](../../apps/cli/tests/adapter.rs)
exercise the command contracts with local fixtures. To include real Node
execution of small local JavaScript bundles, run

```sh
KAJI_TEST_NODE=/opt/tools/node KAJI_REQUIRE_SANDBOX=1 \
  forge test --no-llvm-fallback --offline --locked -p kaji --features fix --test adapter
```

## Installed tool checks

An offline Linux pilot used Node 24.22.3 with two separate one-file
candidates. The operator must still verify and pin each local installation.

| Tool | Observed behavior |
| --- | --- |
| [pi-fovea 0.33.5](https://www.npmjs.com/package/pi-fovea/v/0.33.5) | The published CLI mapped an R function. The JavaScript case needed an unavailable `ast-grep` binary and yielded no map. |
| [pi-contour 0.5.4](https://www.npmjs.com/package/pi-contour/v/0.5.4) | The published entry point imports sibling chunks. A standalone ESM build produced with esbuild 0.28.1 for Node 24 reported the staged JavaScript file. On the R candidate it returned an empty `changed` list. Kaji withheld that report. |

On a third candidate with both JavaScript and R edits, Kaji withheld
the partial Contour review. Both successful single-file cases returned
identical output on repeat. Kaji also withheld output after a session
digest, script or source changed. These checks used temporary tools
outside the repository. Kaji distributes neither bundle and grants no
additional tools to the sandbox.
