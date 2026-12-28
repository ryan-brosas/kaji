# Inventory MCP declarations and preview changes

Build with `cargo build --locked --features profiles`. This standalone
command group reads private snapshots from stdin. It never discovers clients,
opens a configuration path, expands variables, writes a profile or starts
a server. Keep snapshots private and remove credentials before use.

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

## Input

Supply one UTF-8 JSON object of up to 256 KiB including framing. Include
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

All five fields are required. Supply both native documents as strings.
Use an empty TOML document or `"{}"` for JSON only when the corresponding
scope is known to be empty. A failed read leaves the comparison unresolved.
Supply the last verified project entry as a JSON object in `base`, or
`null` for no ownership record. Put one complete entry per consumer in
`desired`. An empty array means no consumers remain. The 256 KiB limit
includes the entire envelope.

The preview compares all fields, including unknown settings and array order.
It ignores comments and object key order. Entries being compared must use
strings, booleans, signed 64-bit integers, arrays or objects. The Codex
format reserves `$__toml_private_datetime` because the TOML decoder uses
that key for dates. Partial Pi overrides cannot serve as the base or as a
request.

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
