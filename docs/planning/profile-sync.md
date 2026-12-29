# Managing agent profiles across environments

[Planning index](README.md) · [Gateway](gateway.md) · [External actors](external-agents.md) · [Workers](environments.md) · [Offline exercise](#offline-exercise) · [Credentials](credentials.md)

A developer adds a review skill on a laptop. They want it available to Claude Code locally, Codex on a VPS and OpenCode and Pi in disposable workspaces. The VPS already runs a personal MCP server. Pi has no permission to run custom hooks. On a phone the developer needs to see exactly which actors can review the next patch.

**Sync reviewed intent and resolve it separately on each target.** The project supervisor publishes immutable profile revisions. A small Rust reconciler on each enrolled machine compares the requested revision with its last verified installation and the current client state. The [gateway](gateway.md) handles live operations. A synced profile grants no access by itself.

## What travels

| Resource | Portable definition | Resolved and retained locally |
|---|---|---|
| MCP server | Stable name, allowed transport, approved package or service identity, expected tools, permitted operations, auth requirement | Executable location, OS build, connection, OAuth grant, enablement and workspace approval |
| Skill | Reviewed tree digest including instructions, references and any scripts, dependency list, activation description | Discovery root, collision checks, local overrides and script execution permissions |
| Hook | Named observation, pinned collector, permitted fields, timeout and failure behavior | Exact event mapping, matcher, launcher path and separate execution consent |
| Agent | Role, instruction digest, required capabilities, model preference, tool ceiling, budget and fallback policy | Native agent definition or launch brief, provider availability, account, effective native permissions and session ID |

Exclude credential files, OAuth caches, environment dumps, command history, transcripts, trust decisions, local approvals and entire home directories. Use [continuity](continuity.md) for checkpoints. Store only a logical credential requirement in the profile. A missing grant produces `needs_auth` on that machine. Never route the secret through the Hub or a generated skill.

### Example revision

Illustrative TOML for the proposed profile schema. The lock record resolves every named artifact to immutable bytes before approval.

```toml
schema = 1
profile = "review"
revision = 18
parent = 17
clients = ["claude-code", "codex", "opencode", "pi"]

[servers.kaji]
transport = "stdio"
package = "gateway"
required_tools = ["evidence_read", "workflow_get"]
credential = "project-participant"

[skills.kaji-review]
tree = "review-instructions"

[hooks.activity]
observation = "tool_finished"
collector = "local-observer"
required = false

[agents.reviewer]
instructions = "reviewer-brief"
model_class = "code-review"
workspace = "read-only"
allowed_tools = ["evidence_read", "workflow_get", "mesh_ask", "workflow_start"]
```

The [review skill](examples/gateway/kaji-review/SKILL.md) also calls `mesh_ask` and `workflow_start`. Its dependency list adds both to the server requirements. Verify the union against the role ceiling, actual catalog and current grant before declaring this skill usable. Read-only workspace access can coexist with a scoped request to start a review. Never infer permission to edit files or publish a result from that request.

Store the manifest and lock in a reviewed project revision or a private supervisor registry. Pick one publisher per profile. A repo change proposes a revision. A trusted operator promotes its exact digest. A target's locally edited file can become a draft through an explicit, field-by-field import. Unknown fields and opaque shell fragments stay local. Resolve concurrent proposals against the same parent by compare-and-swap and rebase the losing draft.

## Compile for each client

Use the [gateway integration references](gateway.md#client-integration-profiles) for MCP registration, skills and lifecycle events. The table shows project candidates for qualified releases. Detect the installed client, version, account scope, effective config roots, workspace trust and higher-priority settings before choosing a destination. Default to isolated profiles for managed actors. Existing user installations start in inspect-only mode.

| Client | MCP and agent settings | Skills and optional events | Important check |
|---|---|---|---|
| [Claude Code](https://code.claude.com/docs/en/settings) | Project `.mcp.json` under `mcpServers.kaji`. Use a qualified [subagent](https://code.claude.com/docs/en/sub-agents) under `.claude/agents/` or a launch brief | `.claude/skills/kaji-review/` and a scoped hook in `.claude/settings.local.json` | Detect a conflicting local server and pending approval. Keep user state in `~/.claude.json` private |
| [Codex](https://developers.openai.com/codex/mcp/) | Trusted `.codex/config.toml` table `[mcp_servers.kaji]`. Prefer a launch brief until the native [agent schema](https://developers.openai.com/codex/subagents/) is qualified | `.agents/skills/kaji-review/` and `.codex/hooks.json` | Check inline hooks and inherited settings for duplicates. Preserve unrelated TOML tables and comments |
| [OpenCode V2](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/services/site/src/docs/content/config.mdx) | `opencode.jsonc` under `mcp.servers.kaji` and a version-qualified agent definition | `.opencode/skills/kaji-review/` and a reviewed event plugin under `.opencode/plugins/` | Account for merged ancestor and nested config and managed policy. Preserve JSONC comments. Reject unknown dialects |
| [Pi](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/settings.md) | Trusted `.pi/mcp.json` under `mcpServers.kaji`. Resolve model preferences at launch and pass a role brief | `.agents/skills/kaji-review/` and an optional Pi extension | Project servers replace same-name user entries. Check normalized server names, combined resource lists and whether built-in MCP is enabled |

A client adapter must explain each mapping as exact, constrained, unavailable or unknown. A model alias may resolve differently on two hosts only within the approved fallback set. An unavailable optional observation yields degraded visibility. An unenforceable mandatory tool ceiling blocks admission. A prompt asking an agent to stay read-only cannot enforce that rule. Use the [sandbox and policy checks](security.md) to constrain native tools independently.

### Physical ownership matters

Index ownership by machine installation, OS principal, resolved root and resource selector. A selector identifies a map entry, a uniquely matched hook or an entire skill tree. Resolve all consumers of a physical resource before planning a change, including other projects sharing user scope. Reject ambiguous aliases and paths escaping the approved root.

For Codex and Pi sharing `.agents/skills/kaji-review/`, identical content needs one installation and two consumer records. Removing Codex leaves Pi's copy in place. If Pi needs v17 while Codex needs v18, stage isolated roots or hold both. If either client must be prevented from discovering the other's skill, isolate them even when their digests match. Removing one consumer cannot hide a still-shared directory.

Treat hooks as executable resources. Match the owned registration by its recorded structure and unique identity. Leave ordering and unrelated array elements intact. Hold on duplicate matchers. A plugin or extension that runs on discovery must be staged outside discovery roots until separately authorized. Skill scripts receive the same review as other executable code.

## Rust design and persistence

Build on the [component lifecycle](components.md), [storage service](storage.md) and [worker protocol](daemon.md#worker-protocol). Keep the planner pure so a phone preview and a worker apply can be compared using the same inputs.

| Component | Responsibility |
|---|---|
| `ProfileRegistry` | Publish a monotonic revision with parent, schema, artifact digests, minimum adapter versions and target selectors. Pin content while any attempt needs it |
| `ClientAdapter` | Inspect effective sources without executing project code. Compile typed resources into narrowly scoped edits and supply a version-specific verification probe |
| `ProfilePlanner` | Resolve consumers, merge overlays, check capabilities and produce a deterministic plan with per-resource preconditions and restart requirements |
| `TargetInstaller` | Own filesystem access, staging, journal recovery, local consent checks and rollback on one machine |
| `ProfileStatus` | Project sanitized acknowledgments into the CLI, TUI and Hub. Keep desired, installed and active revision distinct |

Apply personal defaults, team profile, project choices, role and target bindings in that order for explicitly overridable preferences. Reject ambiguous same-level writes. Intersect permission ceilings across every layer and respect administrator restrictions. A target can disable an optional hook without creating a competing global revision. A project cannot override a denied permission.

Persist the published revision and target assignment centrally. A target key includes enrollment generation, principal, workspace and client profile. Record a monotonic assignment sequence separately from the profile revision. Store the local base digest, selectors, consumer set, adapter build and last verified active generation in a per-machine ledger. Keep native snapshots private, short-lived and outside the repository. Only send resource IDs, status codes, approved digests and capability summaries upstream.

## Reconcile one assignment

1. **Inspect.** Resolve effective sources and ownership without launching untrusted clients. Validate schema, pinned artifacts and OS compatibility. Reject duplicate keys, ambiguous merges, unexpected links and unsupported encodings.
2. **Plan.** Compare the verified base, observed local entry and desired entry using the table below. Show a redacted semantic diff. Classify every server command, endpoint change, new skill script, extra tool and hook as a potential change of authority.
3. **Authorize.** Bind approval to target generation, assignment sequence, plan digest, expected file digests, client build and policy revision. Expire it on drift. Require local approval where the vendor demands it. A mobile decision cannot bypass native trust prompts.
4. **Stage.** Fetch missing content by digest over the authenticated worker channel. Verify the publisher and bytes before unpacking. Reject absolute paths, traversal, links and excessive expansion. Render using typed edits such as `toml_edit` for TOML and lossless JSONC edits. If round-trip preservation fails, return a manual diff.
5. **Commit.** Serialize writers per physical root. Recheck authority, sequence and file contents under lock. For managed roots, switch a complete staged generation before launch. For existing files, require a quiescent client and coordinated writers, journal each preimage and expected postimage, flush temporary siblings and rename with original access controls. A multi-file update can be interrupted. If concurrent edits cannot be excluded, offer an isolated profile.
6. **Verify.** Parse again, resolve effective precedence, inspect actual MCP discovery and run a permitted read. Check skill discovery and the selected actor configuration. Test approved hooks using synthetic events in isolation. If reload is uncertain, report `restart_required` until a new process confirms activation. Record the base and acknowledge only the verified scope.

### Three-way decisions

Evaluate in order after checking the target generation, connectivity, qualification and approval. A complete inventory is required. A failed read is unknown state and must never count as an absent entry.

| Condition | Action |
|---|---|
| Consumers request incompatible content | Hold and offer isolation |
| Entry exists without an ownership record | Leave untouched, even for identical content. Offer explicit adoption with a preview |
| Owned entry differs from base, including local deletion | Preserve local change. Offer a target override, a reviewed upstream draft or explicit restoration |
| Clean entry equals desired, including both absent | Skip write and check effective activation |
| Absent and newly requested | Install |
| Clean owned entry with changed desired value | Replace only that resource |
| Clean owned entry with no remaining consumers | Remove only that resource |

A user editing an unrelated key invalidates the file precondition. Reinspect and regenerate the edit against the new document. A user editing the owned server command creates a conflict even if the central revision also changed. Never settle either race using modification time.

On restart, compare each journaled resource with its before and after digests. Resume an authorized plan only if its generation and sequence are still current. Otherwise restore verified preimages where the current bytes equal the planned postimage. Preserve any third value and report a repair request. Keep the affected actor unavailable until verification succeeds. Revoke compromised bindings immediately, even if local cleanup must wait.

## Cross-environment rollout

Use a pull protocol over each worker's outbound connection. Notifications are hints. On reconnect, request a fresh assignment snapshot and current revocations. Every apply request carries the target generation, sequence and plan digest. Repeated identical requests return the recorded outcome. Reject reused sequences with different plans. Ignore delayed acknowledgments from retired workers. Retain explicit removal records until acknowledged or the enrollment is retired.

| Target | Rollout of review revision 18 | Hub status |
|---|---|---|
| Laptop, Claude Code | Canary passes MCP discovery. Existing process still has revision 17 | Installed 18, active 17, restart required |
| VPS, Codex | Offline during publish. On reconnect a locally edited Kaji command conflicts. Personal servers remain untouched | Last verified 17, conflict on server |
| Disposable box, OpenCode | Boot a clean root, fetch pinned assets, obtain a fresh task binding and verify before claiming work | Active 18 |
| Disposable box, Pi | Same skill digest, optional extension withheld by policy | Active 18, visibility degraded |

Keep a running attempt pinned to its verified config, adapter, workspace and gateway binding. Avoid mutating discovery roots that can hot-reload during a turn. For handoff, provision and verify the destination against the pinned requirements before transferring ownership. If only a newer incompatible profile is available, pause for a reviewed migration. When a disposable worker exits, revoke its binding, clear its private overlay and retire its generation. A reused hostname cannot inherit a previous installation receipt.

A disconnected host may keep its last verified profile for permitted local work within the lease. It cannot receive immediate revocations. Enforce expiry locally and deny privileged remote operations without current authorization. If revision 19 removes a hook while the VPS is offline, apply the latest authorized snapshot on reconnect and reconcile removals before resuming. Never replay every missed installation in order.

### Operator workflow

Proposed CLI commands share the same supervisor API as the TUI and [mobile Hub](hub.md).

```sh
kaji profile inspect --target laptop/claude-code
kaji profile plan review@18 --target vps/codex
kaji profile apply --plan plan_42
kaji profile status review
kaji profile rollback review --to 17
```

Show a matrix with one row per target, desired, installed and active revisions, last contact, missing capabilities and pending action. From a phone, inspect a redacted diff, approve the exact canary plan, pause rollout or request rollback. Keep credentials and private conflict contents on the affected machine. Require a fresh plan when approval expires. Record the operator and affected targets in the [audit trail](observability.md).

Promote a canary only after the required discovery, role and workflow checks pass for that client build. Pause that cohort on failure. A rollback publishes a new revision using previously reviewed content under today's policy. A revoked package, stale credential or changed local entry can prevent rollback. Report partial success per target and keep unaffected profiles running.

## Offline exercise

Run the [Rust planner tests](examples/profile_sync.rs) from the repository root with [pinned Prism Forge](verification.md#prism-forge).

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/fixtures/Cargo.toml --target-dir target/fixtures --test profile_sync
```

The fixture models one physical resource with synthetic values. It checks convergence, protection of unowned entries, local edits and deletions, shared skill consumers, disconnected and replaced workers, independent qualification and approval, and a report that omits native values. It does not parse vendor files, write settings, enforce real permissions or communicate with workers.

## Release gates

The opt-in [inventory command](../releases/profiles.md) implements part
of gate 1. [Process tests](../../apps/cli/tests/profile.rs) supply synthetic user
and project documents for all four clients. They check repeatability,
private values in success and failure cases, duplicate keys, conflicting
names, disable flags and unchanged inputs. Pi overrides follow its
[pinned MCP guide](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/mcp.md).
The Linux [staged scan](../releases/profiles.md#scan-staged-files)
reads only the files the operator names. [CLI tests](../../apps/cli/tests/profile/scan.rs)
compare the four formats with inline reports and check path confinement,
read limits and missing files. A [runtime test](../../packages/kaji-runtime/src/profile/scan.rs)
checks that an edit or replacement invalidates a read. Staged files
cannot establish which sources an installed client would load.

The [scope report](../releases/profiles.md#resolve-the-kaji-declaration)
distinguishes missing snapshots, full Pi and OpenCode V2 replacements
and partial Pi overrides. Same-name declarations across scopes remain
unresolved for Claude Code and Codex. Pi's
[tool lookup](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/mcp-servers.ts#L123-L146)
uses exact entries before the first matching wildcard, then the server
exposure or `codemode`. The [exposure report](../releases/profiles.md#inspect-pi-tool-exposure)
applies these rules to one supplied raw name. It reads matching wildcard
rules in their original order. A [project override](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/extensions/mcp/config.ts#L101-L111)
can replace the entire tool map. Preview and diff retain wildcard order
from the project, base and each consumer when comparing Pi declarations.
Exact-key order does not affect this comparison.

For OpenCode V2, [ordered snapshots](../releases/profiles.md#resolve-opencode-v2-layers)
follow the [loader](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/core/src/config.ts#L371-L453)
for supplied user, direct, directory and managed settings. The
[MCP plugin](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/core/src/config/plugin/mcp.ts#L12-L29)
replaces each server by exact name. [Inline tests](../../apps/cli/tests/profile.rs)
and [staged tests](../../apps/cli/tests/profile/scan.rs) cover the winning
declaration and file order. Discovery, integration overlays, managed
policy and client activation remain open.

The Claude Code format is a local fixture. An isolated offline run also
exercised the Codex format. No installed client has been fully qualified.
Version detection, complete scope resolution, trust and approval checks,
skill discovery across builds, agents and hooks remain open.
The [read-only preview](../releases/profiles.md#preview-a-project-change)
implements the three-way decision for a supplied project `kaji` entry.
`profile diff` uses the same decision and reports local and requested
changes by category. It withholds the requested list when consumers
disagree. The comparison covers supplied declarations only.
[CLI tests](../../apps/cli/tests/profile.rs) cover conflicting consumers, prospective
user-scope collisions, unowned entries, local edits and deletion, Pi wildcard
order and clean changes. Preview and diff never write settings. The caller supplies
the base and consumer set. [Enrollment and approval decisions](examples/profile_sync.rs)
remain simulated. The preview cannot verify ownership, authorize installation,
publish a revision or confirm activation.

The Linux [shared skill preview](../releases/profiles.md#preview-a-skill-shared-by-codex-and-pi)
checks the Codex and Pi case from the [ownership example](examples/profile_sync.rs)
using staged packages. [Process tests](../../apps/cli/tests/profile/skills.rs)
cover matching copies, resource conflicts, releasing one or both claims,
incompatible visibility, local edits and unowned trees. Comparison uses
file names and contents. The [catalog](../../packages/kaji-runtime/src/skills/files.rs)
still binds selection to a root and label. The operator supplies all
claims and the base. Gate 3 still requires discovering actual consumers,
recording ownership and preserving existing installations through recovery.

The Linux [sandbox](../releases/profiles.md#stage-an-isolated-project)
implements project staging for gate 2. The
[renderer](../../packages/kaji-runtime/src/profile/render.rs) emits one local
MCP declaration for each supported format. An [optional skill](../releases/profiles.md#include-one-skill)
adds one reviewed Markdown file at the planned client path. The
[project reader](../../packages/kaji-runtime/src/profile/sandbox/project.rs)
checks the directory layout, private file modes and skill name. The
[publisher](../../packages/kaji-runtime/src/profile/sandbox.rs) verifies the
history, publishes a new generation, and checks its receipt before reporting
success. [Process tests](../../apps/cli/tests/profile/sandbox.rs) cover scans of
generated projects, unchanged retries, stale updates, pending receipts,
local edits, skill-only changes and rollback of both files. An offline
exercise read each generated skill through Kaji's catalog and checked
that a user-only skill stayed out of its prompt.

The [registration test](../../apps/cli/tests/mcp/registration.rs) reads
the command and arguments from each published Claude Code, Codex,
OpenCode V2 and Pi configuration. For each format it starts a fresh Kaji
MCP process in a synthetic checkout after the first apply, after a file
grant change and after rollback. Each launch must list the expected tool
and read just the selected source. Rollback also restores the original
configuration digest. This checks Kaji's generated registrations without
running a vendor client.

The [Codex project pilot](../releases/profiles.md#codex-project-pilot)
also launched one installed build in fresh processes for a staged change and
rollback. Automatic activation, live reload, existing-install recovery, skill
discovery across clients, role limits and hook behavior still need qualification.

1. **Read-only inventory.** Test versioned fixtures for all four clients with multiple scopes, conflicting names, disabled servers, malformed input and seeded private values. Require zero changes and no private content in previews, logs or reports.
2. **Managed sandbox.** Generate isolated profiles and launch each qualified build. Verify exact tool availability, one discoverable skill, correct role constraints and optional hook behavior. Repeat apply and require zero file writes.
3. **Existing installations.** Prove comment preservation, shared ownership, concurrent-edit detection, installation interruption after each rename, recovery and clean removal. Compare unrelated bytes and permissions before and after every run.
4. **Fleet.** Disconnect a VPS, replace a worker during apply, rotate credentials, revoke a hook, retry a lost acknowledgment and roll back a failed canary. Require no stale activation, no unauthorized launch and an accurate per-target Hub view.

Measure time from publication to verified activation per client build, pending restarts, conflicts, rollback failures and bytes transferred for unchanged assets. Track offline targets separately so a successful canary cannot conceal a stranded worker.
