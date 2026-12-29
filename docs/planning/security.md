# Security and permissions

[Planning index](README.md) · [Plugins](plugins.md) · [Tool execution](code-mode.md) · [Remote ownership](continuity.md) · [Rust decision model](examples/security.rs) · [Credentials](credentials.md) · [Resources and effects](guest-resources.md)

**Trust decides what Kaji may load. A grant limits what a principal may do. Approval records a human decision about one proposed operation. A sandbox limits what an executing process can reach.** Each check has its own owner and lifetime. This proposal ties them together across the CLI, terminal, Hub and workers.

## Follow one change from a laptop to a phone

A developer opens an unfamiliar repository. It recommends the [Inspector plugin](plugins.md), a local MCP server and a test script. Lead wants to send a trace to a VPS, run tests on a disposable worker and apply a patch locally.

| Moment | Operator sees | Enforcement |
|---|---|---|
| Open checkout | Restricted mode, three proposed resources, origin and changes | Read selected files through the host within an approved root. Project instructions, executable hooks, server startup and uploads remain inactive |
| Enable Inspector | Exact package revision, guide and requested trace access | Resolve approved factories. Give its actor one read handle for T9. Leave the separate server and script disabled |
| Delegate analysis | Inspector, T9, proposed VPS and data classification | A local-only trace fails placement. Offer local analysis or a separately authorized redacted extract with a new handle |
| Test P1 | Base B, patch P1, recipe revision, worker image, limits and data sent | Require both permission to transfer this snapshot and a suitable isolated runner. Mount only the staged copy |
| Review on phone | Tests and independent review for P1, diff, local destination and expiry | Only an eligible operator can approve application. A positive test report has no decision authority |
| Return to laptop | Already approved on phone, application pending | A second client receives the existing decision. If the checkout changed, stop and show a fresh diff. Never silently apply P2 |

For the first release choose a narrow local default. Allow explicitly scoped reads of ordinary project files. Ask once for exact writes and authorized boundary crossings. Deny unknown effects, unavailable isolation and out-of-scope data transfers. Let teams preauthorize bounded recurring work later through reviewed policies with an owner, expiry, usage cap and revocation path.

## Trusted computing base

Trust the installed host build, its operator-controlled configuration, the authority store and the enforcement mechanisms of each approved environment. An in-process Rust factory has the process's privileges even if its declared interface is narrow. Review and distribute it as part of the host. Keep unreviewed executable code out of that process.

Treat model output, repository content, skill text, chat, remote logs, MCP metadata, plugin suggestions and generated programs as input. They may propose operations. Only authenticated commands and trusted runtime facts can supply identity, grants, policy or decisions. A compromised machine administrator can read data placed on that machine. Place sensitive workloads only where that residual risk is acceptable.

| Boundary | Authority | What crosses |
|---|---|---|
| User device → supervisor | Authenticated principal with project roles, revocable device session | Typed commands and expected revisions. Reauthenticate for changing trust roots, machine enrollment and broad grants |
| Actor → dispatcher | Runtime-bound actor, task, attempt, delegation chain and lease | Validated action arguments. Reject caller-supplied identity, destination overrides and extra fields |
| Supervisor → worker | Enrolled machine identity, verified transport, current lease and worker-local limits | Scoped job specification, approved artifacts and short-lived handles |
| Worker → authority | Assigned attempt, output contract and current epoch | Bounded evidence and receipts. Revalidate results before a workflow consumes them |
| Client → evidence | Current project, task and artifact permissions | Redacted projection or time-limited access to one object. Recheck on expansion and download |

Start with one authoritative supervisor per project. Local mode uses a user-owned store and restricted local IPC. Remote clients use the [Hub contract](hub.md) with authenticated sessions, origin checks and per-command role checks. A viewer can inspect permitted results, an operator can run admitted tasks, an approver can decide within assigned scope and an administrator manages policy and enrollment. A solo developer can hold several roles. A team may require an independent approver. Enforce separation using principal IDs and task authorship, including when one person uses two devices.

## Trust on first open

1. Resolve the workspace through a trusted root handle. Identify a checkout by local machine, canonical root, repository identity and worktree. A matching remote URL or parent directory alone cannot confer trust.
2. Discover project recommendations as bounded inert data. Show which settings would affect provider destinations, package sources, tools, skill instructions, startup commands and worker placement. Keep the decision store outside the checkout.
3. Offer restricted mode, allow selected resources for this session, or remember selected revisions for this checkout. Record the operator, scope, origin and content digests. A decision to load instructions grants no filesystem, credential or process access.
4. Reevaluate changed resources on branch switches, package upgrades and config edits. A new worktree, restored snapshot or VPS needs its own evaluation. Keep approved bytes immutable between review and loading. Provide a way to inspect and forget each decision.
5. In headless mode use an explicitly selected profile. If a required decision has no authorized approver, return a structured blocked result. Never infer consent from unattended operation, a prior chat message or an extension callback.

## Compute the effective permission

Represent a grant as a set of allowed operations over specific subjects, resources, destinations and limits. Include issuer, parent grant ID, delegation depth, audience, issue and expiry times, use budget and revocation revision. Store authority server-side. Give actors opaque references bound to their authenticated channel.

```text
effective = host ceiling ∩ project policy ∩ principal role
          ∩ parent delegation ∩ actor template ∩ task grant
          ∩ tool binding ∩ worker policy ∩ current data restrictions
```

A missing required fact denies admission. A non-applicable layer must be explicit, such as a root task with no parent. Resolve resource sets conservatively. If a path or endpoint cannot be proven in scope, do not delegate it. Take the earliest expiry and strictest limits. Charge shared budgets atomically through the ancestor chain so ten children cannot each spend the same allowance.

| Example request | Rule | Reason |
|---|---|---|
| Inspector reads T9 in the assigned workspace | Allow | Current handle, policy and budget cover the read |
| Inspector asks for T10 via a nested guest call | Deny | Scope does not include T10 |
| Builder applies P1 to B within the allowed checkout | Ask | Eligible write requiring one-time review |
| Plugin requests an unclassified MCP operation | Deny | Server hints cannot establish an effect contract |
| Reviewer proposes sending source to a fallback model | Reevaluate | A new provider or region is a new data destination. Deny an excluded destination, ask if eligible and required |
| Test runner needs a missing isolation feature | Deny placement | Operator approval cannot provide an OS guarantee |

Derive the rule from the resolved action and resources. Explicit denial wins. Otherwise any matching confirmation requirement yields Ask. Allow requires positive coverage of every effect. For a mixed operation, disclose all known effects and check them individually. A single approval can cover a frozen, enumerated plan only if policy explicitly permits that grouping. Dynamic calls inside `fabric_exec` require their own admission. A shell invocation is arbitrary code within the runner's available capabilities. Command names alone cannot establish read-only behavior.

### Where the checks run

- **Plugin lifecycle.** Verify provenance and lock entries before staging. Bind tools to reviewed factory and schema versions. Prohibit activation effects beyond scoped setup. Enabling a package does not start its actors or MCP servers. A replacement generation invalidates incompatible pending requests.
- **Model and tools.** Filter discovery for usability, then validate every invocation at the dispatcher. Direct calls, MCP, code mode, background hooks and UI commands use the same host rule. A denied operation never reaches the handler. Treat outputs as untrusted content with source labels.
- **Actors and teams.** Intersect authority at spawn, claim and dispatch. Membership permits only specified board operations. A message may carry a reference, never the sender's access. Check each recipient on dereference. Reassignment advances the lease and invalidates the previous attempt's outstanding requests.
- **Context and egress.** Check both read permission and permission to send to the selected model, log, team, plugin or machine. Preserve the most restrictive applicable data label through summaries and derived artifacts until a reviewed release creates a new permitted extract. Recheck during [context construction](context.md), fallback and resume.
- **Terminal and Hub.** Render decisions in trusted host UI outside plugin slots. Escape untrusted content, show the actual resolved destination and disclose truncated previews. A widget can navigate to a request. It cannot submit approval through a generic tool callback.

## Approval protocol

Freeze a typed intent before prompting. Normalize arguments using the exact schema, resolve authoritative IDs and store the immutable record privately. Compute its digest using an established library and versioned canonical encoding. The preview is derived from that record and may omit secrets. It never serves as the comparison key.

| Binding | Freeze for review |
|---|---|
| Subject | Project, session, principal, actor, task, attempt, owner epoch and lease epoch |
| Implementation | Action, plugin generation, schema, service account, MCP server or provider revision |
| Inputs | Normalized arguments, base and patch digests, working directory identity, artifact versions and data labels |
| Destination | Machine identity, workspace, network destination, account, sandbox profile and image revision |
| Limits | Policy and grant revisions, approval audience, price ceiling, bytes, deadline and expiration |

```text
Apply patch once?                       Request R41 · expires 14:35 UTC
Builder / task 17 / attempt 2            vps-2 → laptop / kaji
Base B → patch P1                        2 files · +18 −4
Writes working tree                      No commit, push or network
Evidence   tests P1 passed · independent review P1 accepted
[Inspect full diff]   [Reject]   [Approve once]   [Back]
```

The host supplies the effect description. Default focus is inspection or Back. Back defers. Reject ends this request. A notification opens the live record and carries no approval credential. If essential details are hidden or the client is offline, disable approval. Identical pending requests for the same operation can share one inbox item. Rate-limit repeated requests after rejection.

1. **Request.** Persist a pending revision only for Ask. Release transient locks while waiting. If the caller times out, resolve the request's actual status before creating another.
2. **Decide.** Authenticate the operator, check scope and independence, and compare the expected pending revision, intent digest and deadline using the authority clock. Commit one decision and audit event atomically. Repeated command IDs return the existing receipt for identical input. A different client sees the winning decision.
3. **Reserve.** Reconstruct current facts. Recheck grants, approver eligibility, policy, cancellation, destination, sandbox readiness and input versions. Atomically consume the matching approved request, reserve budget and persist a dispatch record with a stable effect ID. Apply the same reservation discipline to allowed calls without a prompt.
4. **Execute.** Deliver the committed record through a durable outbox. The target checks audience, lease, expiry and local restrictions before starting. Bind file operations to the verified root and check expected versions as part of the mutation. Refuse operations whose preconditions cannot be enforced.
5. **Reconcile.** Record success, known failure or unknown outcome. A consumed approval stays spent. Redelivery uses the same effect ID and durable target receipt where supported. If an external service cannot establish the outcome, block dependent work for reconciliation. A missing reply cannot justify a second write.

A changed input or policy revision requires a fresh evaluation. Expiry, withdrawal and rejection are terminal for a request. Revocation blocks future admissions and signals cancellation to active workers. It cannot undo an operation already accepted externally. If the authority store cannot commit a required reservation or audit entry, stop before dispatch.

## Sandbox profiles and placement

Choose a profile by required effects, data sensitivity and code origin. Record the selected backend and actual restrictions in the attempt receipt. Verify prerequisites before sending data or executing code. Use a profile only on platforms with a tested implementation.

| Workload | Minimum boundary | Expected access |
|---|---|---|
| Reviewed native reader | Trusted host with scoped file or artifact service | Explicit read handles and bounded results. No arbitrary guest code |
| Checked guest program | Fresh isolated worker with private broker channel | No ambient workspace, network or credentials. Only admitted host calls |
| Executable plugin or stdio MCP | Separate supervised sandbox per trust domain | Approved executable and arguments, minimal environment, explicit mounts and brokered services |
| Repository builds and tests | Disposable runner with resource quotas and a clean writable overlay | Pinned inputs, temporary build storage and bounded artifact export. Private dependencies require a separately authorized fetch |
| Untrusted multi-tenant job | Separately isolated machine or approved VM-backed service | No shared writable state, host control sockets or long-lived identity. Disable placement until the backend is validated |

For Linux, evaluate an unprivileged launcher using namespaces, restricted mounts, a reviewed syscall policy and cgroup limits. Give each job a private temporary directory and explicit descriptor allowlist. Start with networking disabled. Mediate allowed external operations through a broker configured for the service and account. Apply wall time, CPU, memory, process count, disk and output caps. Terminate the job's process group and confirm resource release. A language VM, subprocess or ordinary container label alone is insufficient evidence.

For file tools, resolve relative to an authorized directory handle with platform-enforced containment. Reject unsupported links, special files and unsafe archive entries. Separate read-only source from scratch output. Export a bounded manifest of permitted artifacts, verify content and provenance and render previews safely. Applying a returned patch to the user's checkout is a separate local operation.

### Machine lifecycle

- **Laptop.** Keep provider credentials in a host broker backed by the [provider auth design](providers.md). Do not inherit the user's environment, SSH agent, home directory or desktop session into workers. Disable unsupported execution profiles on the current OS.
- **VPS.** Enroll through an operator-controlled channel with verified host identity. Bind the worker to a project, permitted data classes and a maximum profile. Use expiring machine credentials and authenticated transport. Worker-local policy can narrow any assignment. Recheck enrollment after reprovisioning.
- **Disposable worker.** Pin the image and job identity. Reserve cost, set an independent destruction deadline and issue only per-attempt artifact access. Record creation and cleanup receipts. On timeout revoke credentials, mark cleanup pending and retry teardown through the infrastructure controller.
- **Hosted task adapter.** Treat Codex Cloud and other hosted services according to documented adapter capabilities. Require an approved account, repository, retention policy and data destination. If execution guarantees are unknown, offer only tasks whose policy permits that hosting model. Never imply a full Kaji sandbox or session handoff.
- **Move or disconnect.** Transmit references and approved bytes, exclude credentials and reissue narrower grants at the destination. Advance the writer epoch before admitting new writes. Require live authorization for sensitive mutations. Offline work is limited to explicitly leased bounded computation until expiry. Immediate revocation cannot be guaranteed on a partitioned machine.

## Operations and audit

Record principal and device, actor lineage, policy revision, rule and reason code, sanitized resource identifiers, intent and decision IDs, grant references, lease, worker profile, budget reservation, effect receipt and cleanup status. Provide a redacted explanation such as `DENY destination_not_allowed · T9 local only · requested vps-2`. Keep detailed evidence separately access-controlled. Avoid raw credentials, bearer handles, prompts and full tool payloads in routine logs. Apply project retention and deletion rules to snapshots, exports and diagnostics.

For a lost phone revoke its sessions and review unconsumed decisions. For a retired worker block new placements, revoke its credentials and artifact access, fence leases and reconcile outstanding effects before retrying. For a withdrawn plugin disable its generation, stop subscriptions and inspect dependent attempts. Surface unresolved cleanup and uncertain writes in both the terminal and Hub. Preserve the decision history even when a plugin is removed.

## Reuse from Pi and Fabric

Use pinned behavior and test cases as references under the [reuse plan](upstream.md). The Rust example is original. Neither upstream's user interface supplies Kaji's distributed authority.

| Reference | Carry into Kaji | Adaptation |
|---|---|---|
| Pi [trust manager](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/trust-manager.ts) and [project trust resolution](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/project-trust.ts) | Canonical project identity, remembered decisions and explicit handling of interactive and headless modes | Scope decisions to a checkout, machine and reviewed resources. Keep executable grants separate |
| Pi [subagent trust regression](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/test/suite/regressions/8261-subagent-project-trust.test.ts) | Exercise child behavior under trusted and restricted projects | Verify a trusted parent still cannot delegate a denied operation |
| Fabric [approval tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/approval-controller.test.ts) | Separate policy-settled decisions from actions needing interaction | Deny before UI and expose the same pending record to multiple devices |
| Fabric [permission queue](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/core/permission-queue.ts) | Bind action, arguments and working directory. Track expiration, current epoch and one-use consumption | Add task, worker, data and budget bindings. Persist consumption with the reservation and outbox |
| Fabric [Linux CPython isolation](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/cpython-linux-sandbox.ts) | Require platform-specific enforcement and explicit failure on unsupported architectures | Validate each Rust worker profile independently. Avoid transplanting a runtime-specific filter into another language stack |

## Run the decision model

From the repository root, run the tests with [pinned Prism Forge](verification.md#prism-forge).

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/fixtures/Cargo.toml --target-dir target/fixtures --test security
```

The [standalone example](examples/security.rs) compares typed intents, applies a small allow/ask/deny rule and serializes competing decisions and reservations under one in-process mutex. It uses synthetic IDs, trusted Boolean inputs and a simulated clock. It has no authentication, database, remote execution or OS sandbox. The mutex demonstrates the required critical section on one machine. It cannot establish crash safety or exactly-once execution across hosts.

## Release gates

1. **Admission.** Run the same allowed, denied and approval-required cases through direct, guest, MCP and plugin paths. Assert identical resolved subjects and zero handler calls on denial. Exercise expired grants and shared parent budgets. Extend the [policy verification experiment](verification.md) with one-use consumption and a positive admission case.
2. **Approval durability.** Race phone and terminal, revoke between approval and dispatch, and change the patch, plugin generation or owner epoch. Restart after decision, reservation, send and receipt. Verify one durable reservation and explicit uncertainty whenever the external effect cannot be reconciled.
3. **Sandbox evidence.** For each supported backend use a disposable fixture with an allowed input, a private sentinel, bounded scratch and synthetic credentials. Assert expected visibility, enforced quotas, no ambient connectivity, successful cleanup and refusal when enforcement is unavailable. Record OS, architecture, backend revision and effective settings.
4. **Remote recovery.** Move a live session, disconnect a worker and retire a device. Verify stale grants cannot authorize new work, disallowed data never enters transfer manifests and failed destruction stays visible. Check artifact access again after team removal.
5. **Operational review.** Replay a decision from sanitized audit records. Verify the UI distinguishes denial, pending approval, admitted work, cancellation requested and unknown outcome. Check credential and private-content sentinels are absent from diagnostics and exported logs.
