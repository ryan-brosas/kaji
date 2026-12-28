# Authenticated worker transport for kaji-rust/1

[Planning index](README.md) · [Worker protocol](daemon.md#worker-protocol) · [Guest migration](guest-migration.md) · [Credentials](credentials.md) · [Run the experiment](#run-the-experiment)

**A worker proves its identity on every connection. The authority decides what that identity may do on every operation.** An enrolled VPS can download a checkpoint into standby while the source is frozen. Only the migration decision can change ownership. Even after activation, every new tool attempt needs a current lease, an authorized request and available budget.

This is the proposed remote binding for Kaji's Rust harness. Local execution keeps its existing private IPC and VM. The [test transport](examples/native-guest/tests/bytecode/unified/transport.rs) exercises TLS 1.3, actual certificate enrollment, resumable checkpoint download and a lease exchange under the [two-process migration test](examples/native-guest/tests/bytecode/unified/migration.rs). It uses bounded test frames over loopback. The [HTTPS gateway](guest-gateway.md) adds a separate Axum exercise for certificate issuance, activation, rotation and revocation on open HTTP/2 connections.

## One interrupted move

A developer wants the laptop free while an enrolled VPS or fresh disposable worker finishes the current Rust block. The first lookup group is suspended with one result recorded. The new worker connects outbound. The phone remains a session observer.

```mermaid
sequenceDiagram
    participant P as Provisioner
    participant W as Worker B
    participant R as Registrar
    participant H as Worker gateway and authority
    participant S as Artifact service
    P->>W: Approved endpoint, trust bundle, one-use enrollment
    W->>R: Server-authenticated TLS, enrollment proof and signed CSR
    R->>W: Issued client identity and expiry
    W->>H: mTLS, hello and reconcile
    H->>W: Standby assignment and scoped manifest grant
    W->>S: mTLS, fetch and verify part 0
    S--xW: Stream interrupted
    W->>H: New mTLS connection, reconcile same instance and move
    H->>W: Confirm same checkpoint and current grant
    W->>S: Request remaining verified ranges
    W->>H: Ready for move M, checkpoint C and instance B1
    H->>W: Committed activation, owner epoch 2 and lease
    W->>H: Renew sequence 1
    H--xW: Renewal acknowledgment lost
    W->>H: Retry same renewal under current authority
    H->>W: Original expiry for sequence 1
```

A missing reply always has a specific recovery question. For enrollment, did the registrar issue an identity for this public key? For transfer, which bytes are already verified? For activation, who owns the invocation now? For a renewal, what absolute expiry did the authority commit? A successful reconnect alone answers none of them.

## Choose the wire protocol

Follow the [daemon transport choices](daemon.md#transport-choices). Use a worker-only HTTPS origin with TLS 1.3, HTTP/2, bounded long polling and typed request bodies. The worker opens outbound connections, which works behind NAT and requires no inbound worker port. Keep the bootstrap endpoint separate because the worker has no client certificate yet.

| Binding | Benefit | Cost or boundary |
|---|---|---|
| HTTPS requests and bounded polls | Individual deadlines, clear retry identities, standard range transfer and separate connection pools | Reconciliation and request deduplication belong to the application |
| One bidirectional streaming RPC | Low idle latency and efficient sustained messaging | Still needs durable replay, priority, flow control and stream recovery after a proxy or process restart |
| SSH workspace helper | Useful for a configured host and bounded operations | A lost SSH channel cannot prove continued job ownership or provide the guest checkpoint protocol |

Start with HTTPS. Reconsider streaming RPC if measured poll churn or control latency justifies it. Preserve operation IDs, receipts and lease semantics across either binding. Disable early data for state-changing traffic. Never retry through plaintext, a user-facing Hub route or a different authority.

Use a small control pool with capacity reserved for renewal, stop acknowledgments and reconciliation. Put artifact transfers on independent connections with bounded concurrency and bandwidth. HTTP/2 multiplexing alone still shares connection windows, TCP loss recovery and memory limits. Cap concurrent polls so they cannot consume the control pool. Keep phone and TUI clients on their own authenticated [Hub](hub.md) interface.

## Enrollment and certificate lifecycle

### Establish trust before first contact

The provisioner creates a pending record containing project incarnation, worker ID, expected boot or allocation, enrollment ID, allowed profiles, placement, issuer, expiry and a digest of a high-entropy one-use ticket. Deliver the gateway name, trusted server roots and enrollment material through a channel the operator already trusts. Fetching a trust root from the endpoint being authenticated would make the first connection unauthenticated.

| Worker | Initial binding | Identity lifetime |
|---|---|---|
| Existing VPS | Operator confirms the machine through a managed channel such as SSH with a verified host identity. Pair a dedicated unprivileged service | Worker ID can persist. Register each new boot or service incarnation and reconcile previous attempts |
| Disposable allocation | Bind the provider allocation and pending create operation. Use supported workload identity with a fresh challenge or a restricted single-use bootstrap channel | Generate a fresh key and instance ID after boot. Cap validity at allocation expiry. Never clone an enrolled disk into another worker |

A bootstrap ticket authorizes one enrollment under the stored restrictions. It cannot claim work, read artifacts or approve tools. Keep it out of command lines, repositories, guest environments, images and logs. If the launch channel cannot establish the intended allocation, keep sensitive work off that machine.

### Issue a worker identity

1. The worker service generates its private key locally outside the guest sandbox. Prefer a non-exportable platform key where supported. Otherwise isolate the key under the service account. Only the public key and signed certificate request cross the wire.
2. Connect to the registrar over server-authenticated TLS. Validate the configured hostname, chain and validity interval before sending enrollment material. Bind the request to the pending enrollment, instance, protocol audience and fresh challenge. Verify the platform assertion where required. A signed certificate request proves key possession. The provisioning record establishes entitlement.
3. The registrar verifies the request signature and derives the certificate subject, identity, validity and purposes from policy. Ignore requested authorization extensions. Reserve the enrollment for the exact key and request digest through a conditional write. Allow only one pending issuance.
4. Issue through a managed signer using a stable issuance ID. Persist the issued certificate fingerprint, serial, public key binding and receipt before enabling the identity. If the signer reply is ambiguous, query that issuance ID. A lost delivery permits retrieval of the original public certificate after proof of the same key and enrollment binding. A different key requires a new enrollment.
5. Prove possession again on the first mTLS connection. Atomically mark the generation active after validating the registration and capabilities. Retire the bootstrap grant. A registered worker with no assignment remains idle.

Suggested registry states are `pending → issuing → issued → active → draining → retired`. Revocation can close any live state. Expire unused issuance records and revoke orphaned certificates. Keep separate IDs for certificate generations and worker instances so rotating a key does not silently take ownership of an attempt.

### Validate both peers

Use distinct trust stores for gateway server identities and worker issuers. Verify the server DNS subject alternative name and server-auth purpose, and require a verified client chain with client-auth purpose at the worker endpoint. Use an issuer-assigned, unambiguous identity such as a URI SAN plus the registered issuer and leaf fingerprint. Resolve the authenticated peer to a live registry row. Treat body fields such as `worker_id` and `project` as assertions to compare against that row.

Terminate mTLS at the gateway that enforces enrollment. If a separate proxy terminates TLS, require an authenticated internal hop with a protected binding to the verified peer. Discard caller-supplied identity headers. Restrict certificate authority keys to the signer. The scheduler, artifact service and worker need only their own service keys and trusted public roots.

On **each** request recheck active identity generation, certificate expiry, project incarnation, worker instance, assignment, policy and revocation. A cached TLS connection can outlive a certificate or a policy change. Bound connection age, check at chunk boundaries and actively close affected streams on revocation. Start with full worker handshakes and no session tickets. Any future session resumption must preserve peer validation and current authorization.

### Rotate without moving the guest

Renew early enough for backoff and clock uncertainty. Authenticate a fresh public key with the current identity and a live registry decision. Permit a short overlap for the same instance while the new connection proves possession. Switch new requests to the new generation, drain the old pool and revoke the superseded generation. Recheck the binding on every in-flight operation. Do not extend attempt deadlines or migrate the owner epoch during rotation.

Roll server or worker issuer roots through a versioned trust bundle with an overlap window. Verify distribution before switching signers. If a worker misses the window, require authenticated reprovisioning. Revocation immediately closes new claims, renewals and artifact access, invalidates affected grants and triggers investigation of started effects. A revoked machine cannot re-enroll itself using its old certificate.

## Request and connection contract

Use the [versioned control envelope](daemon.md#protocol-v1) with a typed body, opaque request ID and protocol version. Bound each control record to 64 KiB initially. Serialize large counters as decimal strings when a browser might inspect them. Reject unknown required features, conflicting identifiers and oversized collections before performing work. Put object bytes on the data path.

These are proposed route groups. The registrar accepts only enrollment and issuance recovery. All other worker routes require mTLS. Restrict every artifact request to an explicit object, direction, instance, project and transfer grant.

| Operation | Important bindings | Result on retry |
|---|---|---|
| `POST /v1/enrollments/redeem` | Enrollment ID, challenge, signed key request, allocation proof | Same issuance receipt after key proof, or reject changed input |
| `POST /v1/workers/hello` | Authenticated generation, instance, supported versions, guest ABI and limits | Current negotiated profile and authority incarnation |
| `POST /v1/workers/reconcile` | Instance, durable control cursor, attempts, outstanding report IDs, move IDs and transfer roots | Current decisions and bounded continuation cursor |
| `POST /v1/workers/poll` | Negotiated capabilities, remaining capacity and last applied command cursor | Redeliver unacknowledged commands. An offer grants no execution |
| `POST /v1/attempts/claim` | Offer revision, instance, owner epoch, operation, input digest, budget and policy | Same accepted attempt and original grant, or current fenced status |
| `POST /v1/attempts/renew` | Attempt, instance, owner epoch, lease generation, renewal sequence and request ID | Same committed expiry while current. Reject stale or expired authority |
| `POST /v1/reports` | Stable report ID, original attempt, provenance and verified result roots | Original receipt for matching content. Reject conflicting reuse |
| `POST /v1/moves/ready` and `/v1/moves/decision` | Move ID, verified cut, target instance and readiness expiry | Existing decision plus a fresh check of eligibility to activate |
| `GET /v1/objects/{id}` and `PUT /v1/transfers/{id}/parts/{index}` | Authorized immutable object, byte range or indexed part, expected digest and length | Return the same bytes or durable part receipt |

Keep the **connection generation** separate from the **worker instance**, **certificate generation**, **actor owner epoch** and **attempt lease generation**. Replacing a TCP connection changes no other identity. A reconnect may supersede an old poll stream without invalidating a valid queued report. Key deduplication by stable caller scope, operation and request ID with a canonical request digest. Reject reuse with a different body. Do not key deduplication by socket or TLS session.

For example, a renewal exchange for an already claimed attempt could look like this. The times are illustrative authority seconds. The response includes a fresh time sample even when it returns a previously committed expiry.

```json
{"id":"r17","body":{"op":"renew","attempt":"a7","instance":"b1","owner_epoch":"2","lease_generation":"4","seq":"1"}}
```

```json
{"id":"r17","ok":{"attempt":"a7","instance":"b1","owner_epoch":"2","lease_generation":"4","seq":"1","authority_now":10,"expires_at":40}}
```

The gateway obtains the principal from the authenticated connection. The body identifies the intended operation. Reauthorize every request even on an existing HTTP/2 connection. Do not let reconnects reset credit limits or cause outstanding work to be offered again.

## Lease renewal and fencing

The [HTTPS gateway](guest-gateway.md#placement-and-lease-limits) rechecks account generation and provider credential validity when enforcing the grant deadline. A change to certificate generation alone cannot extend a lease.

Distinguish **presence** from **authority**. Heartbeats report capacity and health. A transfer grant permits bounded staging. An owner epoch allows the designated actor driver to propose a transition. An attempt lease authorizes one specific tool submission and its supervised execution. Holding any one of these does not confer all the others.

Start with the daemon's experimental 30-second lease and renew at about 10 seconds with bounded jitter. Make the cadence configurable. Measure round-trip tails, scheduler delays and time spent in control queues before setting production defaults. Keep one renewal in flight per lease. Reuse its ID and sequence after ambiguous delivery.

### Authority transaction

```text
begin serialized transaction
  load live enrollment, assignment, policy, attempt and lease
  require matching instance, owner epoch, attempt and lease generation
  require active scope, no stop, sufficient budget and authority_now < lease.expiry
  hard_end = min(assignment deadline, grant expiry, identity validity,
                 provider safe execution cutoff, policy deadline)
  require authority_now < hard_end
  if retry of latest sequence
      require same request digest and still-valid recorded expiry
      return recorded expiry with a fresh authority time sample
  require requested sequence == stored sequence + 1
  expiry = min(authority_now + lease duration, hard_end)
  persist sequence, digest, expiry and receipt atomically
commit before acknowledging
```

If any bound shortens below an existing receipt, fence or replace that generation. Never honor an old receipt past the new limit. A failed conditional update requires an authoritative read. A timeout cannot extend the old lease. An expired attempt needs reconciliation and an explicit new decision. A lease renewal cannot revive a stopped invocation or roll back a move.

### Worker cutoff

Let `s` be the local monotonic time immediately before **this** request and `r` its receive time. Let `A` be the fresh authority time at reply and `E` the committed absolute expiry. The sample must correspond to this exchange. Use checked durations and a safety allowance for clock-rate error, processing and suspension.

```text
remaining = max(0, E - A - (r - s) - safety_allowance)
local_cutoff = min(r + remaining, local_job_cutoff, local_export_cutoff)
```

Subtracting the full round trip is conservative. Do not restart a full lease duration when a reply arrives. Reject replies for a different generation, sequence or request. Recheck local revocation and stop state before applying a reply. Without a trustworthy fresh time sample, keep the earlier cutoff and reconcile. On restart or a suspend interval whose duration cannot be established, invalidate the local timer and request fresh authority.

| Authority time | Event | Result |
|---:|---|---|
| 0 | Attempt starts | Expiry 30, hard end 55 |
| 10 | First renewal commits. Reply lost | Authority stores expiry 40. Worker still observes its earlier cutoff |
| 18 | Retry sequence 1 | Same expiry 40. At most 22 seconds remain before network and safety deductions |
| 33 | Sequence 2 commits | Expiry 55, capped by hard end |
| 55 | Sequence 3 arrives | Refuse renewal and stop admission |

Closing the transport immediately closes new effect admission. Already admitted work may continue only within its explicit offline policy and last confirmed cutoff. At cutoff, cancel cooperative work, terminate owned processes where required, retain evidence and mark anything unconfirmed for [reconciliation](guest-migration.md#reconcile-in-flight-tools). A network partition cannot prove a remote process stopped.

## Stream a checkpoint

Use the [portable manifest](guest-migration.md#build-a-portable-checkpoint) to describe the immutable cut. The move decision independently binds the manifest root to the project incarnation, move, source epoch and destination instance. Transfer grants can expire or rotate without changing the checkpoint. A digest provides integrity. Access comes from current policy and the scoped grant.

### Upload from the source

1. Pin a consistent export and reserve transfer bytes at the authority. Declare each object's exact size, digest, part size and indexed part digests. Cap object count, total bytes, decompressed size and outstanding writes. Page large manifests under the verified root.
2. Send an indexed part over mTLS, with a bounded body and an idempotent part identity. Validate expected offset and length with checked arithmetic. Reject overlaps and conflicting content. Authorize the transfer before accepting bytes.
3. Stream into private staging storage. Compute the part digest while writing. Flush or confirm durable multipart storage, then atomically record completion for this index. Return the committed receipt. If the reply disappears, query status or resend the identical part.
4. Reassemble and verify the final object length and digest. Publish immutable bytes before attaching references. Pin every required object independently of the source, then mark the cut available for standby restore. Keep incomplete objects out of the runnable namespace.

### Download to standby

Fetch only authorized missing parts. For HTTP range downloads bind the request to an immutable object version using a strong validator. Confirm `206`, matching `Content-Range`, total length and exact part length. A full `200` response to a partial request cannot be appended. Restart a bounded full fetch or request the correct range. Avoid transparent content transformations that change byte offsets. Never forward a client identity or transfer grant to an unapproved redirect.

Record the transfer ID, root, part geometry and durable verified ranges in the worker spool. Revalidate the stored prefix or range set on reopen. Match the authenticated manifest before reusing it. Discard an unfinished part, preserve verified siblings and request only the gaps. A changed root requires a new authorized transfer. Reuse a cached object only after checking both authorization and integrity.

Verify the **complete** object before decoding a frame. Validate the guest ABI, verifier facts, workspace roots, resource ledger and pending operations in a fresh standby store. Publish readiness only after the reopened store matches the cut. Receipt of the last byte cannot trigger execution. Activation comes from the [migration authority](guest-migration.md#commit-a-single-owner).

### Bound the data path

An initial production experiment can use 1 MiB parts, four in flight per worker and a separate total byte limit across transfers. Four such part buffers consume at least 4 MiB before TLS, HTTP, hashing, decoding and disk queues. Stream large objects to disk and charge buffers against physical worker capacity. Slow the artifact pool first when renewal latency rises. Leave control capacity available for cancellation and terminal evidence.

On disk pressure, stop new claims and preserve the last verified prefix and unsettled reports. Expire staging reservations through the authority. Release transfer pins only when the successor owns the required roots or a confirmed abort makes them unreachable. Follow the [artifact lifecycle](storage.md#artifact-lifecycle).

## Reconnect without starting another guest

Treat connection loss as a change in what the worker knows. The [guest supervisor](guest-async.md) owns the invocation independently of the HTTP client. A request task ending cannot authorize a retry or cancel a supervised child implicitly.

```text
disconnected → authenticate → negotiate → reconcile → ready
       ↑                                     │          │
       └──────── temporary failure ──────────┴──────────┘
                     revoked or incompatible → blocked
                          approaching expiry → draining
```

1. **Close admission.** Cancel polls and reconnect timers for the old connection. Keep the last confirmed cutoff, command cursor, current move, acknowledged frame revision, unsettled attempts, report spool and verified transfer ranges. Do not reset guest fuel, parent budget or the next operation ordinal.
2. **Reconnect with limits.** Use exponential backoff with jitter, bounded by the next renewal cutoff, remaining provider lifetime and shutdown deadline. Reserve time for cleanup. Honor server retry guidance only within those bounds. Treat hostname, trust, enrollment and incompatible-version failures as blocked states. Never disable verification to restore availability.
3. **Compare identities.** Verify the authority incarnation, project and worker instance. A new certificate generation for the same authorized instance may reconnect. A replacement worker or restored authority requires fresh reconciliation and fencing. Do not reuse old activation messages across incarnations.
4. **Reconcile before polling.** In bounded pages exchange the last applied command cursor, outstanding report IDs, attempt leases, move IDs and verified checkpoint roots. Process stops and revocations first. Look up committed report receipts, then resubmit unresolved reports with their original IDs. Advance the cursor in the same local transaction as the corresponding state change.
5. **Restore remaining work.** Query the durable move decision and check the currently authorized instance. Inspect live job locators, validate pending grants and resume only authorized transfer ranges. Apply approved late receipts before requesting new claims. Release the VM to the ready queue only after all required control and storage checks pass.

| Failure | Recovery |
|---|---|
| Registrar signed the CSR but its response disappeared | Query issuance by enrollment and key proof. Never mint a second identity on an ambiguous retry |
| Checkpoint stream broke halfway through a part | Retain committed parts. Repeat the incomplete part against the same root |
| Readiness committed but activation did not arrive | Read the existing decision. Remain in standby if there is no decision |
| Old poll completes after a new connection becomes ready | Ignore superseded stream notifications. Deduplicate durable commands by their original IDs |
| Renewal committed but the worker saw no reply | Keep the previous cutoff, retry the same sequence and accept only a still-current receipt |
| A report arrives from an expired attempt | Return an existing matching receipt if authorized. Route new evidence to reconciliation. Do not advance the active frame directly |
| VPS reboots mid-command | Register the new instance. Inspect the supervisor journal, target locator and accepted outcomes before deciding if work can resume |
| Disposable box disappears permanently | Fence the old allocation, verify exported roots and restore under a new instance and owner epoch. Report gaps in unsynced changes |
| Worker certificate expires during a long download | Stop transfer, renew through authorized recovery or re-enroll, and reauthorize the same immutable ranges |

A connected phone can display last verified checkpoint, confirmed lease cutoff, last acknowledged report and transfer progress separately. “Reconnecting” must not imply either cancellation or successful completion. A lost device subscription has no effect on the worker lease.

## Rust implementation boundaries

Keep the transport below the harness. The guest receives typed values and operation outcomes. It cannot call the registrar, choose the worker origin or access machine keys.

| Owner | Rust implementation direction | What crosses the boundary |
|---|---|---|
| Registrar | Authenticated provisioning service and managed signer. Use a durable issuance table | Public key request, provisioning evidence and issuance receipt |
| Worker gateway | [rustls](https://docs.rs/rustls/0.23/rustls/) with mandatory client verification, [tokio-rustls](https://docs.rs/tokio-rustls/) and an HTTP service such as Hyper or Axum | A validated peer identity attached by the listener to each request |
| Connection supervisor | Tokio task with bounded control channels, explicit timeouts and separate HTTPS pools | Commands, receipts, lease deadlines and reconnect decisions |
| Authority writer | Short conditional transactions against registration, ownership, lease and report records | Accepted transition or typed denial after commit |
| Artifact pipeline | Bounded byte streams, incremental digest verification, staging files and a durable range index | Verified object handles, progress and missing ranges |
| Guest supervisor | Existing verified VM, pending operations and cancellation scopes | Stable invocation and attempt IDs. No socket, TLS or storage objects in the frame |

Construct the authenticated principal inside the TLS service. Pass it to application handlers independently from deserialized request fields. Give each route the narrow set of operations it needs. Maintain one task for renewal scheduling rather than putting renewal behind a long-poll receive. Use a monotonic timer with missed ticks skipped, explicit deadlines and a stop latch. Drain child attempts and the bounded report spool through the [shutdown protocol](guest-async.md#cancellation-and-shutdown).

Never hold a database transaction while waiting for an HTTP body, certificate signer or object store. Persist an intent, perform bounded I/O, then compare the expected revision and current authority at commit. Keep private keys and bootstrap materials out of structured traces, crash artifacts and guest checkpoints. Trace the decision, issuer generation, move, attempt, sequence and byte counts under the project's retention policy.

## Run the experiment

From the repository root, use stable Rust with a native C toolchain for bundled SQLite and AWS-LC. The test needs permission to start a child process and open ephemeral loopback ports. Fetch the updated development dependencies once.

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge test --no-llvm-fallback --locked --offline --manifest-path "$manifest" \
  --target-dir target/native-guest --test bytecode 'async_runtime::migration::'
```

The command runs four [migration tests](guest-migration.md#run-the-experiment), four [transport tests](examples/native-guest/tests/bytecode/unified/transport.rs) and six [HTTPS gateway tests](guest-gateway.md#run-the-experiment). The integration path executes both late-result adoption and a repeated immutable lookup.

- **Enrollment.** The parent creates temporary server and worker issuers with [rcgen](https://docs.rs/rcgen/). A private pipe delivers a public trust root and random single-use ticket. The child generates the key locally and submits a signed request over server-authenticated TLS. Invalid tickets, malformed requests and reuse are rejected.
- **mTLS.** Both checkpoint connections require TLS 1.3 and the registered certificate fingerprint. A real handshake test covers a missing client certificate, an untrusted server root, an inactive registration and an identity mismatch.
- **Resume.** Send one 1 KiB part and drop the connection before acknowledgment. The worker reopens SQLite, rechecks the stored prefix, authenticates again and requests the next index. Verify per-part and final SHA-256 digests using [AWS-LC for Rust](https://docs.rs/aws-lc-rs/). Reject gaps, corrupted bytes and out-of-range parts. A changed root does not inherit the previous progress.
- **Renewal.** The worker exchanges a renewal before advancing the VM. The authority checks the owner and stores the sequence and expiry transactionally. A separate synthetic-clock test covers the duplicate, skipped sequence, stale owner, hard cap and expiry cases.

The framed migration fixture uses a fixed sequence of connections, one registered identity, a single synthetic lease and length-prefixed frames up to 64 KiB. It stages the checkpoint in parts and compares full readbacks for this small test. The registrar and its keys live in the test process. The test does not implement production HTTPS, cloud identity verification, persistent issuance, certificate rotation, a general reconnect scheduler or a real provider deadline. All new dependencies are confined to the planning crate's development dependencies.

## Integration gates

1. **Identity.** Exercise the HTTPS registrar and gateway with a persistent signer, duplicate issuance requests, wrong audience, invalid certificate purposes, expiry, key rotation and revocation during an open stream. Require isolation between project, browser and worker credentials.
2. **Control.** Inject dropped acknowledgments, simultaneous polls, stale epochs, clock skew, process suspension and authority restart. Verify that no expired generation gains a new admission and retries never lengthen a committed lease.
3. **Transfer.** Interrupt uploads and downloads at part and publication boundaries. Simulate disk exhaustion and lost staging indexes. Keep renewal and stop latency within the measured safety margin at maximum transfer load.
4. **Placement.** Enroll a test VPS and a disposable allocation. Rotate a key, interrupt a suspended join, replace the allocation and compare the recovered guest trace with the local oracle. Require verified exports, preserved budgets, revocation and confirmed teardown.

Measure time to first authenticated poll, renewal round-trip tails, remaining lease margin, reconnect duration, duplicate receipt counts, unacknowledged spool age, retransmitted bytes and time to first resumed VM transition. Keep high-cardinality identifiers in restricted traces and aggregate metrics by failure class and worker profile.
