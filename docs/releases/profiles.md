# Compare client profiles and stage isolated projects

Build with `forge build --no-llvm-fallback --locked --features profiles`. The `inventory`,
`resolve`, `exposure`, `preview` and `diff` commands read snapshots from stdin. On Linux,
`scan` reads files you name and `skill-preview` compares staged skill trees.
None of these commands looks for installed clients, expands variables,
writes settings or starts a server. Keep snapshots private and remove credentials before use.

On Linux, [`sandbox apply` and `sandbox rollback`](#stage-an-isolated-project)
write new project directories in a private sandbox. They leave installed
clients alone.

## Example

The Pi project disables a server declared at user scope.

```sh
target/debug/kaji profile inventory <<'JSON'
{
  "dialect": "pi-v1",
  "user": "{\"mcpServers\":{\"kaji\":{\"command\":\"kaji\"}}}",
  "project": "{\"mcpServers\":{\"kaji\":{\"enabled\":false}}}"
}
JSON
```

The report has `user.kaji` set to `declared`, `project.kaji` set to
`disabled_override` and `name_conflict` set to true. The conflict warns
about a shared name even when an override is intentional.

## Resolve the kaji declaration

Run `kaji profile resolve < snapshots.json` with the same input as
`inventory`. For the example above, the result is
`{"dialect":"pi-v1","source":"user_with_override","declaration":"disabled","name_conflict":true}`.
The warning covers all server names. The other fields describe only
the entry named `kaji`.

| `source` | What the snapshots show |
| --- | --- |
| `user` or `project` | Only this scope declares the server. |
| `project_replaces_user` | A full Pi or OpenCode V2 project entry replaces the user entry, including its enablement flag. |
| `user_with_override` | A partial Pi project entry inherits the user flag unless it sets `enabled`. |
| `missing_base` | A Pi override has no matching entry in the supplied user snapshot. |
| `ambiguous` | Both scopes declare the server and Kaji lacks a verified precedence rule for this client. |
| `absent` | Neither supplied scope declares the server. |
| `incomplete` | One snapshot was omitted. |

The first three rows return `declared` or `disabled` in `declaration`.
The rest return null. Pi must trust a project before reading its settings.
This command cannot tell whether a client trusts or uses either snapshot.

## Resolve OpenCode V2 layers

To find which file last declared `kaji`, give `profile resolve` the four
arrays below. Supply 1 to 32 JSONC documents in total. Leave a group
empty if you have no snapshots for it.

```sh
kaji profile resolve <<'JSON'
{
  "dialect": "opencode-v2",
  "layers": {
    "user": [],
    "direct": ["{\"mcp\":{\"servers\":{\"kaji\":{\"type\":\"local\",\"command\":[\"kaji\"]}}}}"],
    "directories": ["{}", "{\"mcp\":{\"servers\":{\"kaji\":{\"type\":\"local\",\"command\":[\"kaji\"],\"disabled\":true}}}}"],
    "managed": []
  }
}
JSON
```

Kaji reads user settings, then direct project files, then files under
`.opencode`, then managed settings. Within each project group, list
ancestors first and the current directory last. At the same location,
list JSON before JSONC. The last exact `kaji` entry replaces the whole
earlier entry. A different server leaves it unchanged.

Here `source` is `directories`, `index` is 1 (the second file in that
group) and `declaration` is `disabled`. The repeated name sets
`name_conflict` to true. The `layers` arrays give per-file counts and
declaration states in input order. If no file declares `kaji`, `source`
is `absent` and both `index` and `declaration` are null.

Kaji trusts the order you supply. It does not discover files, apply
environment or integration overrides, or evaluate managed policy. Supply
a `servers` map whenever a document contains `mcp`. A partial entry with
only a disable flag fails the read.

## Inspect Pi tool exposure

Run `kaji profile exposure < snapshots.json` with `dialect` set to `pi-v1`.
Supply the same snapshots as `resolve` and a `tool` field with the raw tool
name offered by the server. The name must contain 1 to 128 printable ASCII
bytes. The command does not echo it or any pattern from the snapshots.

```json
{
  "dialect": "pi-v1",
  "user": "{\"mcpServers\":{\"kaji\":{\"command\":\"kaji\",\"exposure\":\"hidden\"}}}",
  "project": "{\"mcpServers\":{\"kaji\":{\"toolExposure\":{\"read*\":\"direct\"}}}}",
  "tool": "read_file"
}
```

The report includes the same `source`, `declaration` and `name_conflict`
fields as `resolve`. For this example, `exposure` is `direct`, `reason` is
`wildcard`, and `origin` is `project`. A rule's `origin` is `user` or
`project`. For the default, `origin` is `default`.

Pi selects an exact `toolExposure` entry first, then the first matching
wildcard, then `exposure`, then `codemode`. Only `*` is a wildcard. The
report normalizes the `codemode-deferred` alias to `codemode`. A project
override replaces the entire `toolExposure` map when it supplies one and
inherits the map when it omits it. A full project entry replaces the user
entry. The `reason` identifies the selected `exact`, `wildcard`, `server`
or `default` rule. If more than one wildcard matches, the first one
in the original snapshot wins. Exact matches still take precedence.

When a declaration is `disabled`, `reason` is `disabled`. When both scopes
are present and no entry exists, `reason` is `missing`. An omitted scope or
an override without a user entry gives `unknown`. These cases have null
`exposure` and `origin`. Some JavaScript object property names cannot be
resolved without an explicit exact rule and are rejected. The report covers
the supplied configuration only. It does not establish trust, installation,
tool presence or availability.

The command uses the declaration checks described below. It rejects unknown
envelope fields and malformed or unsupported declarations. It does not
validate unrelated native settings or credentials.

## Scan staged files

On Linux, change to a private directory containing copies of the settings
you want to inspect. Run the binary by its absolute path or put it on
your PATH. Review the request yourself. Anyone who controls it can ask
for a report about files accessible beneath this directory.

```sh
kaji profile scan <<'JSON'
{"dialect":"pi-v1","user_path":"user.json","project_path":".pi/mcp.json"}
JSON
```

Supply one or both paths. Use distinct regular files with one hard link
each. Paths must be relative and cannot contain control characters,
empty components, `.` or `..`. Kaji rejects symbolic links and mount
crossings. It needs `openat2`, procfs and an ext, XFS, Btrfs or overlay
filesystem. The request and the combined UTF-8 file contents each have
a 256 KiB limit.

The report combines the `inventory` and `resolve` fields. An omitted
scope gives `incomplete`. An unreadable or invalid file fails the whole
scan. Kaji rechecks each file and its path after parsing. Keep the copies
unchanged during the scan because these checks cannot guarantee an
atomic snapshot of the files.

For [OpenCode V2 layers](#resolve-opencode-v2-layers), replace `layers`
with `layer_paths` and give a path for each document. The same limits
and file checks apply across all four groups. The report matches
`resolve` for the same documents.

## Preview a skill shared by Codex and Pi

Codex and Pi can use the same project directory under `.agents/skills`.
On Linux, compare private staging copies before changing a shared directory.
From the repository root with `kaji` on your PATH, try the same skill
for both clients. The shell creates two temporary copies.

```sh
(
set -eu
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/codex" "$stage/pi"
cp -R examples/skills/inspect-unwrap "$stage/codex/"
cp -R examples/skills/inspect-unwrap "$stage/pi/"
cd "$stage"
kaji profile skill-preview <<'JSON'
{
  "name": "inspect-unwrap",
  "base": null,
  "project": null,
  "desired": {
    "codex-v1": "codex/inspect-unwrap",
    "pi-v1": "pi/inspect-unwrap"
  }
}
JSON
)
```

Use `base` for the last jointly managed copy and `project` for the copy
currently on disk. Use `null` for absence. Supply both client decisions.
A path requests that copy. A client with `null` releases its claim and
permits the other client to keep the directory. Use `{"hidden":true}`
when the client must not discover the skill.

If the example copies match, the result is
`{"action":"install","consumers":["codex-v1","pi-v1"]}`. Different
requests, or one client requiring a skill that the other must not see,
give `consumer_conflict`. Use separate roots to resolve that conflict.
An existing tree without a managed base gives `unowned`. Changes or
deletions since the base give `local_change`. Otherwise the action is
`keep`, `install`, `replace` or `remove`. The consumer list includes
only clients that requested a copy.

Review the request yourself. The [scan path rules](#scan-staged-files)
apply to all four directories. Each must end in the skill name and
contain a [supported SKILL.md](skill-format.md). Unknown header fields
and unsupported kernels invalidate the request. Kaji compares relative
file names and exact UTF-8 contents, including resources and scripts.
It ignores empty subdirectories and permission bits and never runs
scripts. The report omits paths and text. Keep all copies stable
during comparison. This preview changes no files, records no ownership
and cannot confirm what an installed client will load.

## Input

For `inventory` and `resolve`, supply one UTF-8 JSON object of up to
256 KiB including framing. For the two-scope form, include
`dialect` and at least one of `user` and `project`. Each supplied scope is
a string containing one configuration document. The dialects name Kaji's
supported snapshot formats. They do not certify an installed version.

| Dialect | Declaration map | Supported entries |
|---|---|---|
| `claude-code-v1` | JSON `mcpServers` | Command string or HTTP/SSE URL with explicit transport. Local approvals and disable settings are outside this snapshot. |
| `codex-v1` | TOML `mcp_servers` | Command string or URL. `enabled = false` marks a disabled entry. |
| `opencode-v2` | JSONC `mcp.servers` | Local command array or remote URL with explicit type. Use `disabled: true`. Comments and trailing commas are supported. |
| `pi-v1` | JSON `mcpServers` | Command string or URL. A project can override only `enabled`, `exposure` and `toolExposure`. `enabled: false` disables an entry. |

## Reading the report

Each supplied scope gives counts of `entries` and explicitly `disabled`
entries. The `kaji` field describes the exact server name. It can be
`absent`, `declared`, `disabled`, `override` or `disabled_override`.
An omitted scope is null. A declaration alone says nothing about trust,
effective policy, tool availability or whether a client is running.

`name_conflict` flags repeated names within or across snapshots. Pi maps
hyphens to underscores. OpenCode keeps hyphens and replaces other
non-alphanumeric characters with underscores. Claude Code and Codex
compare exact names. This version accepts printable ASCII server names
and restricts Pi names to letters, digits, underscores and hyphens.

For Pi, `exposure` and each value in the `toolExposure` map must be
`codemode`, `codemode-deferred`, `deferred`, `direct` or `hidden`.
Hiding tools leaves the server's enablement flag unchanged.

The command checks the declaration shape only. It ignores unrelated
settings and does not validate credentials or resolve all configuration
layers. Duplicate keys, malformed documents, unsupported declarations
and unknown envelope fields fail the entire read with a generic error
and no report. See the [remaining qualification work](../planning/profile-sync.md#release-gates).

## Preview a project change

Use `profile preview` to compare the project server named `kaji` with its
last verified entry and the settings its consumers request. This example
returns `{"action":"replace","dialect":"codex-v1"}`.

```sh
target/debug/kaji profile preview <<'JSON'
{
  "dialect": "codex-v1",
  "user": "",
  "project": "[mcp_servers.kaji]\ncommand = 'kaji'\nenabled = false",
  "base": {"command":"kaji","enabled":false},
  "desired": [{"command":"kaji","enabled":true}]
}
JSON
```

Use `profile diff` with the same input to see which settings changed.
The example adds `"local_changes":[]` and `"requested_changes":["enablement"]`
to the preview. The first list compares the base with the current project.
The second compares the project with the requested entry. If consumers
disagree, `requested_changes` is null.

Each list contains distinct categories in alphabetical order. Adding or
removing an entry includes `presence`. For OpenCode, the first command
element is the executable and the remaining elements are arguments.
Unrecognized fields appear together as `other`. Kaji omits the field
names and values. Inspect the private snapshots before approving a change.

All five fields are required. Supply both native documents as strings.
Use an empty TOML document or `"{}"` for JSON only when the corresponding
scope is known to be empty. A failed read leaves the comparison unresolved.
Supply the last verified project entry as a JSON object in `base`, or
`null` for no ownership record. Put one complete entry per consumer in
`desired`. An empty array means no consumers remain. The 256 KiB limit
includes the entire envelope.

The preview compares all fields, including unknown settings and array order.
It ignores comments and object key order, except the order of Pi wildcard
entries in `toolExposure`. Pi uses the first matching wildcard. Preview and
diff compare their original order in the project snapshot, base and every
consumer entry. A change in wildcard order counts as a `tools` change.
Consumers that request different wildcard orders disagree. Reordering
exact keys has no effect. Preserve wildcard order in the JSON you submit,
including `base` and `desired`. A serializer that sorts keys can change
which rule matches first.

Entries being compared must use strings, booleans, signed 64-bit integers,
arrays or objects. The Codex format reserves `$__toml_private_datetime`
because the TOML decoder uses that key for dates. Partial Pi overrides
cannot serve as the base or as a request.

The first matching rule determines the action.

| Condition | Action |
| --- | --- |
| Consumers disagree | `consumer_conflict` |
| Names collide after normalization, a user-level `kaji` exists or the project uses a Pi override | `name_conflict` |
| The project entry exists without a base, even if identical to the request | `unowned` |
| The project entry changed or disappeared since verification | `local_change` |
| Current and desired entries agree, including both absent | `keep` |
| A new entry is requested | `install` |
| No consumers remain for the unchanged entry | `remove` |
| An unchanged entry has a new requested value | `replace` |

Every action is a read-only prediction. Kaji trusts the caller to supply the
base and all consumers for this comparison. The report establishes neither
ownership nor permission to change settings. Review client policy, trust
and activation separately.

## Stage an isolated project

Use an empty directory outside your current directory, Git worktrees, and
client settings. Keep the directory and its ancestors under trusted control.
Use an absolute path without symbolic links. You must own the parent with
mode `0700`. Reserve one parent per sandbox. Choose a new, nonhidden name.
Keep the parent outside `.agents`, `.claude`, `.codex`, `.config`, `.opencode`,
and `.pi` directories. The filesystem
requirements for [scan](#scan-staged-files) also apply here.

Run this Linux example from your checkout. The executable and manifest are
example paths. Kaji records them without opening them.

```sh
private=$(mktemp -d)
root="$private/review"
target/debug/kaji profile sandbox apply "$root" 0 <<'JSON'
{"dialect":"codex-v1","executable":"/opt/kaji","manifest":"/private/catalog.json","files":["src/lib.rs"]}
JSON
target/debug/kaji profile sandbox status "$root"
```

The first command creates generation 1. Both reports give the dialect,
generation, and BLAKE3 digest of the configuration bytes. The field
`restored_from` identifies the source of a rollback. Otherwise it is null.
`active` is always null. No command checks trust, starts a client, or
grants access. Keep the generated files private.

| Dialect | File below `$root/1/project` |
| --- | --- |
| `claude-code-v1` | `.mcp.json` |
| `codex-v1` | `.codex/config.toml` |
| `opencode-v2` | `opencode.jsonc` |
| `pi-v1` | `.pi/mcp.json` |

Each file declares one `kaji` server. Its command runs
[`mcp profile`](mcp.md#register-a-group-of-programs-and-prompts) with the
manifest and one `--file` per grant. Choose an inspect build for that
command. File grants refer to the server's working directory. Check that
directory, the executable, and the manifest before any separate launch.
Keep workspace files out of the managed tree.

Supply these four required fields and any [optional skill](#include-one-skill)
in one JSON object of at most 256 KiB. Use absolute
paths for the executable and manifest and 1 to 32 distinct relative file
paths. Each path allows up to 4,095 ASCII letters, digits, slashes, dots,
underscores, and hyphens. Omit empty components, `.`, and `..`. File grants
cannot start with a hyphen or include hidden components.

For a change, pass the current generation after the root. Keep the dialect
fixed. To restore an earlier generation, give its number last.

```sh
target/debug/kaji profile sandbox apply "$root" 1 <<'JSON'
{"dialect":"codex-v1","executable":"/opt/kaji","manifest":"/private/catalog.json","files":["src/main.rs"]}
JSON
target/debug/kaji profile sandbox rollback "$root" 2 1
```

Generation 3 contains the bytes of generation 1. Earlier generations
remain in place. An unchanged request leaves the files untouched. A root
holds up to 64 generations. Start a new sandbox when you reach the limit.

### Include one skill

Add a `skill` string to the apply request. Supply the full text of one
reviewed [SKILL.md](skill-format.md), up to 8 KiB. Kaji takes the directory
name from the header. Paths, scripts and companion files are unsupported.
Review what the instructions ask a client to do before using the project.

With the Linux `profiles` build on your PATH, try a new private sandbox.
The last command checks discovery with Kaji's [local catalog](skills.md).

```sh
private=$(mktemp -d)
root="$private/review"
kaji profile sandbox apply "$root" 0 <<'JSON'
{
  "dialect": "pi-v1",
  "executable": "/opt/kaji",
  "manifest": "/private/catalog.json",
  "files": ["src/lib.rs"],
  "skill": "---\nname: kaji-review\ndescription: Check a proposed patch.\ndisable-model-invocation: true\n---\nSummarize the evidence and missing tests.\n"
}
JSON
kaji skills list --root review "$root/1/project/.agents/skills"
```

The catalog lists `review/kaji-review`. Codex and Pi use
`.agents/skills` in the staged project. Claude Code uses `.claude/skills`
and OpenCode V2 uses `.opencode/skills`. This example checks Kaji's catalog.
Check discovery, trust and invocation rules in each client separately.

The sandbox report adds `skill_digest` for the exact Markdown bytes.
The configuration `digest` remains separate. For selection, use the
catalog digest, which also covers the root and label.

Changing just the skill publishes a new generation. Omitting `skill`
leaves it out of the next project. Rollback restores both settings and
the earlier skill, if present. A matching retry leaves the files unchanged.
Use a skill-aware Kaji build to read any history containing a skill,
even if a later generation omits it.

### Recover an interrupted change

Repeat the original command with the same input and expected generation.
Kaji verifies the history under a lock on the private parent. If the last
generation still has a pending receipt, only a matching retry can finish it.
An interruption before publication can leave a private `.kaji-stage-*`
directory beside the root. Kaji ignores these directories. Inspect each
one privately before you remove it while all writers are stopped.

Kaji rejects missing project files, edits, links, extra entries, and moved
roots. If verification fails, preserve the directory for inspection.
Keep an independent copy of the last report. Local receipts cannot detect
loss of the entire history or deletion of both the latest generation and
its receipt. They cannot protect against a writer with your credentials.

## Codex project pilot

An offline Linux pilot launched Codex `0.172.0-alpha.2` app-server with
a temporary home. The test mounted the generated `.codex` and `.agents`
directories read-only in a disposable repository. With project trust,
Codex discovered the staged MCP server and listed the project skill.
Kaji initially rejected the [thread label](mcp.md#protocol-and-limits)
that Codex adds to calls. After the fix, an empty argument object returned
text from the granted file. An extra path argument still failed validation.

Without project trust, Codex did not load the project MCP server but still
listed the project skill. A fresh process launched without the staged
configuration and skill mounts listed neither. In both cases a direct call
reported an unknown server. An identical apply retry and the client launches
left the staged generation unchanged. Sandbox status reported `active` as null.

A second exercise used a fresh Codex process for each generation. Generation 2
changed the file grant and skill name. A sandbox rollback created generation 3
from generation 1. Each process listed the expected skill and returned text
from its granted file. The restored configuration and skill digests matched
generation 1.

The pilot did not test automatic activation, live reload, in-place removal,
existing user installations, live models, or other client builds.
