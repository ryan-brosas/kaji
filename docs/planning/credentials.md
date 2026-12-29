# Authentication, credentials and secrets

[Planning index](README.md) · [Provider lifecycle](providers.md#credential-lifecycle) · [Profile sync](profile-sync.md) · [Security](security.md) · [Offline exercise](#offline-exercise)

**Keep the signed-in agent on a trusted host by default.** A disposable box running a test usually needs a source snapshot, a deadline and a way to return results. It needs no model account. Start with one local Rust harness and one explicitly selected provider account. Add remote grants only when execution leaves the host.

## Decide where authentication lives

| Execution path | Where the credential lives | What the job receives |
|---|---|---|
| Native Kaji loop | Host credential store and scoped provider transport | Tool inputs and filtered results. The model sees no credential fields |
| Existing Claude Code, Codex, OpenCode or Pi session | The client's own trusted user profile | A separate [gateway binding](gateway.md) for authorized Kaji operations |
| Trusted VPS running an agent | Independently enrolled account under a dedicated principal with private storage | A host-local sign-in or approved workload identity, bounded by the host's policy |
| Disposable tools worker | Provider access stays on the host. The trusted worker service handles transfer | A materialized snapshot and bounded output directory. No credential-bearing channel inside the test process |
| Full external agent in a disposable VM | Only a qualified provider integration with acceptable exposure, scope, cost and lifetime | Prefer a mediated inference connection. Direct temporary credentials require explicit admission and separate isolation |
| Vendor-hosted task | The vendor's documented identity and secret facilities | Only inputs and permissions the hosted adapter can verify. Unknown controls restrict placement |

A client launched with a direct credential can use that credential. Native shell tools, plugins, config interpolation and descendants may share its authority. An environment variable, an ephemeral home or a helper returning a key does not isolate it from that client. Where the client cannot separate model access from arbitrary workspace code, keep it on a trusted host and run only approved jobs remotely. If its native tools cannot target a remote worker, offer a specific Kaji operation through MCP or decline remote placement.

## Client qualification

Record client release, provider, login method, organization policy, account alias, storage mode, child-process isolation and verified logout behavior. Test each combination on synthetic profiles before admitting real accounts. The references describe upstream functionality. Deployment choices below are proposed Kaji policy.

| Client | Native authentication | Kaji integration |
|---|---|---|
| [Claude Code](https://code.claude.com/docs/en/authentication) | Interactive Claude or Console login, API keys and supported provider integrations. Organization rules such as `forceLoginOrgUUID` can rule out environment or helper credentials | Use the organization's required sign-in on the trusted host. Treat `apiKeyHelper` as executable code and its returned key as exposed to the client. Confirm account and billing route before launch |
| [Codex](https://developers.openai.com/codex/auth/) | ChatGPT sign-in, API key and eligible enterprise automation options. Credential storage can include a keyring or a file under `CODEX_HOME` | Use native login for the selected workspace. Check method eligibility for the requested feature. Never distribute `auth.json`. Treat local CLI execution and hosted task submission as separate capabilities |
| [OpenCode](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/services/site/src/docs/content/providers.mdx) | `/connect` authenticates a provider. `/models` selects a model | Pin the provider and model together. Qualify the provider plugin and its storage and refresh behavior. A matching model name on another provider does not authorize switching billing accounts |
| [Pi](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/docs/providers.md) | `/login` supports provider-specific OAuth or keys. Pi can use `auth.json`, environment sources and some cloud identities | Pin one source. Treat command-backed key resolution as executable. Pi logout can leave environment sources and upstream grants intact. Recheck effective access before reporting disconnection |

For interactive login, use the vendor's trusted UI or supported device flow in a private operator session. Keep login out of recorded PTYs, Herdr scrollback, model context, team chat and mobile notifications. Never have an actor handle a browser callback or device code. If the sign-in surface cannot be isolated, pause at `needs_auth`. Use a documented status interface that returns safe metadata or ask the operator to confirm locally. Never import a native subscription token into Kaji's provider driver.

## Separate the authorities

A single task may need several unrelated permissions. For example, a Codex reviewer can read one patch through Kaji while a Pi actor runs tests. Neither needs permission to push, acquire another actor's account or create a VM.

| Authority | Trusted owner | Permitted effect |
|---|---|---|
| Operator and device | Local harness or optional paired controller | Select an account, approve a plan, cancel a run |
| Model billing | Native client or Kaji provider broker | Request an approved model at a fixed origin under a budget |
| MCP | Per-server connector | Call selected operations for one resource and audience. Obtain separate downstream authorization |
| Git and artifacts | Workspace service | Fetch a reviewed revision and import an output manifest. Publish under a separate decision |
| VM provisioning | Infrastructure controller | Create and destroy an approved resource within a reservation |
| Worker enrollment | Worker service outside the job | Authenticate one instance generation. Task assignment still needs a live grant |
| Test secrets | Dedicated fixture service | Perform a narrow operation against synthetic or isolated test data |

Default to fake dependencies for tests. Where a real integration is necessary, offer a typed broker operation first. If a tool must read a secret directly, every process with access to that tool's execution domain is trusted with it. Require an isolated, reviewed test runner, a dedicated test account, bounded lifetime and explicit authorization. Decline untrusted patches that require direct access. Keep production credentials out of disposable jobs.

## Rust boundary

Use the existing [provider transport](providers.md) for native inference. Keep the minimum implementation in process on the developer's machine. External clients own their refresh mechanisms. A Kaji adapter should never compete with them for a rotating token.

- `AccountRef` is a non-secret alias scoped to owner, issuer, tenant, provider, billing project and purpose. Resolve it through trusted configuration. A repository may request a purpose but cannot supply a helper, credential path or destination.
- `CredentialStore` resolves Kaji-owned material within the trusted transport. Prefer an OS credential service or an approved secret manager. Fail explicitly when unavailable. Use maintained OAuth and TLS libraries. Keep sensitive values out of serializable types, error chains and debug output. Minimize copies and clear buffers where supported.
- `GrantAuthority` evaluates the authenticated caller against the approved task, policy, cost reservation and current generation. Expose operations such as `read_snapshot` and `invoke_model`. There is no agent-facing secret lookup tool.
- `ScopedTransport` adds authentication only after checking the approved destination, method, model and request limits. Disable cross-origin forwarding and arbitrary proxy targets. Reserve usage before dispatch and reconcile actual or unknown charges afterward.
- `AuthStatus` projects only alias, purpose, state, expiry class and safe remediation. The audit log records grant ID, decision, reason, target generation and timing. A grant ID alone has no authority.

A proposed grant record binds project, actor, attempt, worker generation, writer epoch, policy revision, account generation, operation, resource, budget and expiry. Resolve caller identity from the authenticated channel. Keep authoritative grant state outside the worker. A caller-supplied task ID cannot establish ownership.

### Renewal and rotation

Cap expiry at the earliest of assignment deadline, worker lease, credential validity and policy limit. Use authority time and a conservative local cutoff. On renewal re-evaluate all bindings and remaining budget. Reject expired grants, changed scope and retired generations. Use a fresh admission for a new owner.

For a Kaji-owned OAuth account, serialize refresh per issuer, tenant and account. Recheck the generation under the lock. Commit a rotated token only if the account remains active at that generation. Logout first disables the account and advances the generation. A late refresh cannot reactivate it. On uncertain refresh outcome, stop and reconcile with the issuer or require sign-in. Preserve the difference between revoked Kaji access, cleared local storage and confirmed provider revocation.

On a provider authentication failure allow one supported refresh before any accepted effect, subject to the [retry policy](providers.md). A permission denial requires a policy decision. A quota limit requires a budget decision. Never silently try another personal account. If a stream fails after acceptance, preserve partial output and unknown billing status before considering another attempt.

## Disposable worker walkthrough

Suppose a local agent asks to run `forge test` on snapshot S7. A test build can execute arbitrary repository code. Treat dependency installation, build scripts and tests as untrusted from the first command.

1. **Plan.** Pin S7, the image, command, output limits and deadline. Reserve cost and record the cleanup owner before provisioning. Classify source sensitivity independently of credential access. Use a reviewed export that excludes private config, Git credentials, local caches and unapproved files. Block suspicious content pending review.
2. **Enroll.** The [infrastructure controller](environments.md) authenticates the expected instance using supported platform identity or an expiring, single-use bootstrap channel. Bind it to the pending create operation and worker generation. Reject duplicate claims. If trustworthy enrollment is unavailable, decline sensitive work.
3. **Prepare.** A separate worker service receives an assignment for S7. Transfer approved bytes through the authenticated service. Use a fresh job principal and private scratch space. Keep the service identity, metadata service, login homes, agent sockets and controller APIs inaccessible. A host administrator or compromised kernel remains outside this isolation guarantee.
4. **Run.** Start with an allowlisted environment and descriptors. Prefer prebuilt or verified dependencies with network disabled. A private dependency fetch belongs in an isolated trusted preparation step with no project scripts and an approved export. If the job needs network access, qualify its exact destinations and data permissions separately.
5. **Collect.** Grant writes only to a new output namespace for this attempt. Validate paths, sizes and types. Treat reports, diffs and logs as untrusted. Scan before import and quarantine unexpected sensitive output. Restrict raw output access. Redaction cannot undo exposure or establish that arbitrary output is safe.
6. **Retire.** Close new admissions and revoke the assignment before releasing the box. Stop the process tree, withdraw network access, dispose of scratch storage and request instance deletion. Track grant closure, upstream revocation where applicable, artifact disposition and provider-confirmed destruction independently. An independent deadline and cleanup controller cover a crashed launcher.

### When the agent itself must run in the box

Require a version-qualified client and provider combination that permits automation. Prefer a trusted inference endpoint outside the guest if the vendor supports that route. Bind requests to one account, model set, cost cap and data policy. A mediated endpoint can still be abused by code that can call it. Isolate the agent from its command subprocesses and apply the same operation limits at the endpoint.

For direct temporary credentials require a provider-enforced lifetime and scope acceptable even if the VM disappears immediately after issuance. An internal lease cannot shorten a vendor bearer credential. If revocation is unavailable, report residual exposure until actual expiry. If the only available method is a personal interactive login or a long-lived key, keep the agent on the trusted host. Never bake sign-in state into images, snapshots or shared caches.

### Failures the operator must see

| Event | Required behavior |
|---|---|
| Worker loses the network | Refuse new broker effects. Allow only already leased local computation until cutoff. Report last contact and possible residual access |
| User cancels during inference | Fence new requests, attempt cancellation and record uncertain in-flight effects. No automatic replay |
| Laptop hands off to a VPS | Verify destination account eligibility and placement first. Transfer approved checkpoint data only. Advance ownership and issue fresh grants. Retire the old binding |
| Controller restarts after issuing a grant | Reconcile durable grant and assignment records by operation ID. An ambiguous issuance blocks duplicate dispatch until resolved |
| User removes an account | Invalidate dependent grants and queued work. Report native logout and issuer revocation separately. Other unrelated accounts remain active |
| Cleanup times out | Mark cleanup pending, keep the resource in inventory and retry through the controller. Never interpret silence as deletion |
| Possible secret disclosure | Stop affected work, revoke or rotate at the issuer, restrict artifacts and logs, identify affected attempts through metadata and require a fresh trusted environment |

The TUI should answer “Which account is paying, what can this job access, and when does that access end?” Show a clear distinction between `needs_auth`, `policy_denied`, `expired`, `revoked` and `cleanup_pending`. A paired phone may cancel work or open a decision record. Keep login and recovery inside trusted vendor surfaces.

## Offline exercise

Run the [Rust grant model](examples/credential_grants.rs) from the repository root with [pinned Prism Forge](verification.md#prism-forge).

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/fixtures/Cargo.toml --target-dir target/fixtures --test credential_grants
```

The fixture uses synthetic identifiers and a caller supplied by the test. It assumes the requested operation was preapproved. It checks exact resource matching, host-only model access, lease bounds, revocation, generation changes and disconnection. Its 30 time units illustrate renewal. It implements no login, transport, secure storage, budget accounting or VM isolation.

## Release gates

1. **Local harness.** Exercise one explicit provider source, a missing source, cancellation and restart. Seed synthetic markers and assert absence from serialized events, logs, model-visible content, errors and tool environments. Require one refresh during contention and no resurrection after logout.
2. **External clients.** Qualify one build and account type at a time in isolated test profiles. Verify effective identity, billing selection, logout, disabled fallback and private login handling. Reject unsupported combinations.
3. **Disposable execution.** Use a controlled test service and synthetic identities. Verify no credentials in the image, job environment, output or retained snapshot. Race lease expiry, controller restart, cancellation and lost deletion acknowledgment. Check that the old worker cannot perform a new effect after handoff.
4. **Full remote agents.** Require evidence for vendor eligibility, execution isolation, endpoint restrictions, cost enforcement and real upstream expiry. Keep this optional for the local harness.
