# Inventory MCP declarations

Build with `cargo build --locked --features profiles`. This standalone
command reads a private snapshot from stdin. It never discovers clients,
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
