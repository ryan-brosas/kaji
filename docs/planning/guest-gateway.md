# Production HTTPS worker gateway for kaji-rust/1

[Planning index](README.md) · [Worker transport](guest-transport.md) · [Migration](guest-migration.md) · [Credential grants](credentials.md) · [Run the experiment](#run-the-experiment)

**Terminate worker TLS in the Rust gateway. Make the project authority decide whether each request can change state.** A certificate can become ineligible between two requests on the same HTTP/2 connection. The gateway must still reject the second request after rotation, revocation, transfer to another worker or allocation expiry.

This is the proposed production boundary for the Rust harness. The [Axum exercise](examples/native-guest/tests/bytecode/unified/https_gateway.rs) runs real HTTPS on loopback, issues temporary client certificates and tests both sides of a key change. It models a single worker and a test signer. Kaji's local CLI continues to run without an HTTPS service.

## Walk through a live rotation

A resident VPS is running a suspended lookup group for owner epoch 2. It renews a lease over HTTP/2 connection A. The service needs to rotate its key while the guest remains attached to the same invocation.

| Step | What happens | Which certificate can renew? |
|---|---|---|
| 1 | Worker presents active leaf G7 on A and submits a signed request for a fresh local key | G7 |
| 2 | Registrar issues G8 as a candidate. A retry returns the same public certificate | G7 |
| 3 | Worker opens connection B using G8. The handshake succeeds. B is allowed to confirm possession | G7 |
| 4 | B activates G8. One authority transaction retires G7 and switches the active generation | G8 |
| 5 | A sends another renewal on its existing HTTP/2 connection | G8 only. A receives a denial before the lease writer runs |
| 6 | B retries the last acknowledged renewal sequence | G8 receives the original expiry while the lease remains valid |

The worker ID, allocation, owner epoch, operation ID, lease generation, pending lanes, fuel and call charges remain unchanged. Rotation overlaps **proof of possession** for a short period. Only one generation can authorize new work. Emergency revocation can interrupt any step and invalidate both generations.

## Choose the deployment shape

| Design | What owns peer identity | Operational consequence |
|---|---|---|
| Direct TLS in the Rust gateway | `tokio-rustls` and rustls validate the chain. The connection service attaches the verified leaf to each Axum request | One trust boundary and direct access to the connection for draining. The gateway owns certificate reload and connection limits |
| Dedicated TLS proxy | Proxy verifies the client and supplies an authenticated assertion over a separately protected hop | Useful for an established ingress fleet. Requires a trusted proxy identity, assertion binding, expiry, stripped external headers and a way to terminate stale streams |

Start with direct termination. Keep the gateway and [project supervisor](daemon.md#one-project-one-authority) in the same process initially, with separate listeners and typed interfaces. Keep the certificate signer independently protected. A worker route cannot reach the administrative interface or invoke a shell. The [MCP agent gateway](gateway.md) and user-facing Hub use different principals and route tables.

```text
provisioner ── authenticated create record ───────────────┐
                                                        ▼
worker ── server TLS ── registrar routes ── issuance record ── managed signer
worker ── mutual TLS ── worker routes ── project authority ── session writer
                              │              │
                              │              └── revocation events → connection owners
                              └── scoped object grant → artifact service
operator ── Hub administrator route ── project authority
```

### Ownership in Rust

| Component | State it owns | Boundary |
|---|---|---|
| TLS listener | Server identity, client trust snapshot, handshake budget, live connection IDs | Produces a verified peer and connection cancellation handle |
| Axum adapter | Route-specific decoding, limits, request IDs and response conversion | Builds a typed command. No direct VM or database mutation |
| Registrar | Pending enrollment, issuance request, candidate generation, delivery receipt | Verifies provisioning and key possession. Uses a signer by stable issuance ID |
| Project authority | Active instance and generation, revocations, versioned policy, assignments and admission order | Serializes the effect of activation, revocation and tool claims with other project writes |
| Worker service | Private keys, current identity references, connection pools, deadlines and report spool | Reconnects independently of the guest. Keeps secrets outside all worktrees |
| Signer | Protected issuing keys, issuance records and serial allocation | Accepts authorized profiles and verified public keys. Returns certificate chains and status |

The registrar prepares candidate records through the authority's writer. The activation pointer has one writer even when multiple registrar or gateway processes are running. Issue certificates outside the database transaction. The signer cannot grant a job or change ownership.

## Axum and rustls connection path

Use [Axum](https://docs.rs/axum/0.8/axum/) for typed handlers, [Hyper HTTP/2](https://docs.rs/hyper/1/hyper/server/conn/http2/) for connection management, [Tokio](https://docs.rs/tokio/) for bounded asynchronous I/O and [tokio-rustls](https://docs.rs/tokio-rustls/0.26/tokio_rustls/) for TLS. Use an explicit rustls provider and TLS 1.3 configuration. The experiment uses AWS-LC. Keep dependency features in the host. The guest image and VM checkpoint contain no transport objects.

1. **Select the listener.** Give enrollment and enrolled workers separate origins, route tables and TLS configurations. Enrollment authenticates the server and requires a provisioning proof. The worker listener requires a client certificate from its dedicated issuer set. Configure the worker listener with mandatory [client verification](https://docs.rs/rustls/0.23/rustls/server/struct.WebPkiClientVerifier.html). Never fall back to the enrollment configuration after a failed handshake.
2. **Bound the handshake.** Reserve capacity before spawning handshake work. Bound unauthenticated connections, handshake time, certificate chain size and per-source concurrency. Require the configured service name and `h2` ALPN. Disable early data and start with session tickets disabled. A new connection must establish live eligibility even if resumption is added later.
3. **Bind the peer.** Obtain the verified leaf and validated issuer context from the accepted TLS session. Parse the expected identity SAN and certificate purpose. Bind issuer, serial, leaf fingerprint, validity and connection ID in an immutable type created only by the listener. Check request authority against the permitted origin on every stream. Never derive a role from an HTTP header.
4. **Route narrowly.** Serve `TokioIo<TlsStream<_>>` with Hyper's HTTP/2 builder. Adapt the Axum router using `TowerToHyperService`. Supply shared handles through `State` and the listener's peer through a private request extension. A missing worker peer is an internal wiring failure. Fail closed.
5. **Authorize twice where needed.** Reject an ineligible peer before consuming an expensive body. Recheck live enrollment, generation, assignment and policy at the transaction that issues the claim or publishes a result. This closes the race between an early eligibility check and a later revocation.
6. **Bound delivery.** Set per-connection stream, decoded header, body, queue, idle and request deadlines. Use separate limits for polling, renewals and artifacts. Backpressure large transfers before delaying cancellation or revocation. A slow body must never hold a writer lock.

The proposed internal boundary keeps connection evidence separate from the untrusted request body.

```rust
struct VerifiedPeer {
    issuer: IssuerId,
    leaf: CertificateFingerprint,
    instance: InstanceId,
    generation: Generation,
    not_after: AuthorityTime,
    connection: ConnectionId,
}

struct Admission<C> {
    peer: VerifiedPeer,
    request: RequestId,
    command: C,
}
```

A parsed `VerifiedPeer` is evidence of the handshake. Store the authority's current decision separately. If authorization state cannot be read, refuse new work and retain the last confirmed cutoff. An unavailable registry must never turn a cached positive decision into an unlimited grant.

### Routes and allowed identities

| Method and route | Allowed principal | Commit or response |
|---|---|---|
| `POST /v1/enrollments/redeem` | Bootstrap endpoint, scoped ticket, allocation proof and signed key request | Reserve one issuance. Return its public chain or pending status |
| `POST /v1/enrollments/recover` | Bootstrap endpoint, same bound enrollment and fresh proof of the original key | Retrieve the previous issuance after a lost response |
| `POST /v1/identities/rotate` | Current active worker | Stage one new key for this instance under the approved profile |
| `POST /v1/identities/activate` | Exact candidate on a new mTLS connection | Promote once. Allow the current winner to acknowledge an identical retry |
| `POST /v1/workers/hello` and `/v1/workers/reconcile` | Active worker | Negotiate versions and recover receipts, transfers and stops |
| `POST /v1/attempts/claim` and `/v1/attempts/renew` | Active worker with matching assignment, owner and lease | Conditional admission or original renewal receipt |
| `POST /v1/reports` and transfer routes | Active worker with matching operation or transfer scope | Record evidence and verify object references before acceptance |

Reserve revocation, trust-root changes and profile expansion for the authenticated administrator path. Never expose an admin operation by adding a flag to a worker request. A candidate can only confirm possession. It cannot poll, transfer checkpoint bytes, claim work or renew a lease.

Use the [transport envelope](guest-transport.md#request-and-connection-contract) for control operations. Bound CSR bodies separately and accept the chosen DER media type on issuance routes. Reject duplicate authorization headers, duplicate JSON keys, unknown command fields and mismatched instance claims. Scope retry IDs to a stable principal and operation with a normalized request digest. Renewals must survive a legitimate key rotation without losing their identity.

Return a sanitized denial for unauthorized requests. Distinguish invalid input, oversized payload, stale generation, retry conflict, throttling and temporary unavailability through stable error codes. TLS failures occur before an HTTP response exists. Keep request bodies, tickets, private keys and raw enrollment proofs out of errors and tracing.

## Issue a certificate safely

### Durable records

Keep one registry under the project authority. The primary key of a worker includes the project incarnation. A host restored from backup must prove it still belongs to the live incarnation before claiming work.

| Record | Unique identity | Essential state |
|---|---|---|
| Provisioning intent | Project, enrollment ID | Expected worker and allocation, instance, profile, audience, ticket digest, challenge, cutoff and disposition |
| Worker | Project, worker, instance | Status, active generation, pending generation, revision and revocation sequence |
| Issuance | Issuer, issuance ID | Public key digest, request digest, expected parent generation, selected profile, expiry, signer state and public chain receipt |
| Certificate | Issuer and serial, unique leaf fingerprint | Worker generation, public key digest, validity, purpose and state |
| Invalidation | Project and monotonically increasing sequence | Affected identity or issuer, decision, cutoff, policy revision and outbox delivery status |

Enforce one active generation and at most one live candidate per worker instance. A retry with the same issuance ID and request digest returns the recorded outcome. A different key under the same request ID is a conflict. Use the [storage protocol](storage.md#commit-one-result) for conditional writes, receipt publication and durable delivery.

### From bootstrap to activation

1. **Provision.** Bind a short-lived enrollment to an operator-confirmed VPS or a specific provider allocation. Distribute the registrar's expected DNS name and root bundle independently. The worker generates its key under the dedicated service account. Transfer only the public request and enrollment proof.
2. **Reserve.** Check the ticket digest, audience, purpose, expiry, provisioning identity and challenge. Verify the signature on the certificate signing request (CSR). Atomically reserve the enrollment for that request and public key. A consumed ticket cannot authorize a second issuance.
3. **Sign.** Select an approved key type and certificate profile. Construct the name and extensions from the registry. Set a unique serial, end-entity constraints, client authentication purpose and the minimum required key usage. Encode exactly one worker identity SAN. Discard the CSR's requested name and privileges. The example uses `spiffe://kaji.test/projects/fixture/workers/worker-b/boot-1` as an illustrative URI. This layout alone supplies no workload attestation.
4. **Validate the returned chain.** Check the public key, issuer, serial, purpose, identity, name constraints, validity and approved extensions independently. Cap the leaf at the minimum of issuer validity, profile lifetime, enrollment authorization and allocation expiry. Refuse issuance if the remaining lifetime cannot cover activation. Recheck the pending record, revocation sequence and allocation before publishing the candidate.
5. **Activate.** Require a new connection authenticated by the exact issued key. Confirm the candidate, instance and expected predecessor are still eligible. Switch the active pointer and commit the receipt before admitting work. Until then the issued public certificate has no tool authority.

If a signer times out after accepting the request, query by issuance ID before another signing attempt. Keep the enrollment reserved while the outcome is unknown. If a certificate appears after revocation or allocation expiry, record and retire it without activating it. A lost response after successful issuance can be recovered only for the original public key and approved binding.

## Rotate three kinds of credentials

### Worker leaf and key

Have the service schedule rotation from the actual validity interval, with jitter and margin for clock error, backoff, signer delay and a failed rollout. A starting experiment could begin at two thirds of the usable lifetime. Move earlier if the measured recovery window requires it. Prefer a new key. Keep the previous key available only for the bounded transition.

```mermaid
sequenceDiagram
    participant W as Worker service
    participant G as HTTPS gateway
    participant A as Project authority
    participant I as Signer
    W->>G: Rotate on A with G7 and fresh CSR
    G->>A: Reserve candidate for active G7
    A->>I: Issue with stable request ID
    I->>A: G8 chain
    A->>A: Recheck instance and publish candidate
    A-->>W: Public G8 certificate via gateway
    W->>G: Activate on B authenticated with G8
    G->>A: Compare active G7, candidate G8 and revision
    A->>A: Retire G7, activate G8, append invalidation
    A--xW: Activation reply lost
    W->>G: Retry activation on B
    G-->>W: Existing receipt if G8 is still current
```

Install the candidate in a separate local key slot. Confirm authority state before replacing the local active pointer. On restart, recover the recorded rotation ID, compare both local public-key digests to the authority and keep new claims closed until the winner is known. Never restore G7 simply because acknowledgment of G8 went missing.

A failed candidate handshake leaves the previous generation eligible until its original cutoff. An expired candidate cannot displace it. If the predecessor expires before promotion, require authenticated recovery under the configured enrollment policy. Two concurrent rotations against G7 cannot both become active. A winning promotion invalidates the other request's expected predecessor.

### Gateway server certificate

Obtain a new server chain for the configured origin, check its names, purpose, validity and key match, then construct a complete rustls configuration off the accept path. Swap the immutable configuration used for new handshakes. Keep the worker trust bundle and mandatory client verification in the new configuration. Test a fresh worker connection before draining old HTTP/2 sessions. On failure keep the last valid configuration until its cutoff and surface degraded readiness.

### Issuer and trust bundle

Roll worker and server roots independently. Distribute a versioned bundle through an authenticated update channel while the old trust path is healthy. Confirm clients can validate both generations, switch issuance, rotate leaves, inventory remaining users and retire the old issuer. Bound the overlap. Old and new versions must share the same instance registry and revocation order.

For a compromised issuer, stop issuance, distrust the issuer at all gateways, invalidate affected identities, interrupt streams and recover through a separately trusted provisioning path. Routine overlap is inappropriate for emergency revocation. A missing trust update leaves a worker blocked until trust can be re-established.

## Revoke across open connections

An HTTP/2 connection can carry many unrelated requests. Verifying mTLS once at accept time cannot settle later authorization. Track active connections by instance, issuer and fingerprint for prompt shutdown. Keep correctness in the authority transaction so a delayed shutdown notification cannot authorize another effect.

```text
begin serialized authority write
  check operator permission and expected worker revision
  mark instance revoked and retire active and staged certificates
  consume outstanding enrollment and rotation grants
  close claims, renewals and artifact authorizations for this scope
  identify in-flight operations needing evidence
  append revocation decision and durable invalidation event
commit
```

1. **Before commit.** A previously committed tool claim may already have reached an external system. Record its disposition and block conflicting work until reconciled.
2. **After commit.** Reject subsequent claims, renewals, activations and result publication through the revoked principal, including requests on old connections. Reauthorize before returning a prior receipt. A retry cannot recreate access.
3. **Drain.** Deliver invalidations to every gateway, object service and supervisor. Stop accepting new streams, cancel relevant long polls and reset affected transfers. Send HTTP/2 GOAWAY for graceful retirement. Use immediate closure when compromise requires it. GOAWAY alone does not terminate already accepted requests.
4. **Reconcile.** Stop cooperative tools, terminate owned processes when authorized, revoke downstream credentials and check external job locators. Accept late evidence only through an independently authorized intake. A stale report cannot directly advance the frame.

If a gateway loses the invalidation feed, compare a durable sequence watermark and refresh missing records. If the current authority cannot be reached, refuse new admissions. Check transfer scope at bounded part boundaries. A short-lived standalone object URL may still work until expiry. For workloads requiring immediate withdrawal use an online authorization check or a revocable object-service grant. Bytes already sent cannot be recalled.

Track revocation **committed**, **observed by gateways** and **effects accounted for** separately. A partitioned VPS cannot be guaranteed to stop instantly. Bound autonomous work by the last confirmed lease, independent provider controls and the worker's offline policy. Treat uncertain external mutations under the [reconciliation rules](guest-migration.md#reconcile-in-flight-tools).

## Placement and lease limits

| Decision | Resident VPS | Disposable worker |
|---|---|---|
| Enrollment | Operator confirms the service through a trusted setup channel. Bind a fresh incarnation after reprovisioning | Validate the requested allocation and boot identity. Deliver a one-use ticket outside the image and guest |
| Key storage | Service-owned protected key store, with separate current and candidate slots | Per-allocation storage. Exclude credentials from snapshots, build layers and returned artifacts |
| Rotation | Renew before expiry and prove the new key while the same supervisor retains its job journal | Rotate only if useful work and final export still fit. Otherwise drain and replace |
| Restart | Reconcile the prior attempt IDs before assuming a new service incarnation can work | Treat the replacement as a distinct instance. Reverify the checkpoint and obtain a new ownership decision |
| Revocation | Remove enrollment, credentials and active streams. Verify process disposition | Fence the instance, revoke access, inspect exported evidence and confirm provider teardown |

Treat each bound as an independent upper limit. A successful certificate rotation alone never extends a lease. For a new renewal compute the hard end from the active leaf, policy, assignment, credential grant, provider authorization and safe execution cutoff. Recheck that the account generation behind the grant is still live. See [credential renewal](credentials.md#renewal-and-rotation) and [worker lease timing](guest-transport.md#lease-renewal-and-fencing).

For example, a box expires at 12:30 UTC. Reserving three minutes for export and two for teardown puts the last execution cutoff at 12:25. A required account grant expires at 12:23. A renewal at 12:22:45 for 30 seconds can grant at most 15 seconds. A new certificate valid until 12:30 leaves that limit unchanged. Final export needs its own narrowly scoped grant and must still fit the remaining allocation window.

## Run the experiment

From the repository root, use stable Rust and a native C toolchain for AWS-LC and bundled SQLite. The tests bind ephemeral loopback ports. They generate fresh keys and certificates in the test process and need no external signer or cloud account.

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge test --no-llvm-fallback --locked --offline --manifest-path "$manifest" \
  --target-dir target/native-guest --test bytecode https_gateway
```

The [HTTPS fixture](examples/native-guest/tests/bytecode/unified/https_gateway.rs) uses two Axum routers with distinct TLS policies, Hyper's HTTP/2 client and server, Tokio and rustls. Each channel keeps its connection open across requests. The authority uses the [existing SQLite lease checks](examples/native-guest/tests/bytecode/unified/transport.rs) for a previously assigned test invocation. The tests are included in the [planning regressions](examples/regressions.sh).

| Test | Evidence |
|---|---|
| Bootstrap isolation | Registrar cannot reach renewal. Workers cannot reach redemption. Missing tickets, invalid CSRs, oversized bodies and repeated redemption fail. An issued key cannot renew before activation |
| Anonymous peer | A worker connection without a client certificate cannot obtain HTTP/2 service |
| VPS rotation | Reject key reuse and competing candidates. Retry the same CSR. Activate the new key twice safely. Reject the old channel and preserve the earlier renewal receipt |
| Instance revocation | Revoke during rotation. Reject further renewal on the existing channel, including retry of an old receipt. Block activation on the candidate's open channel |
| Resident leaf expiry | Advance fixture time beyond leaf validity while the allocation remains valid. Reject activation and further rotation |
| Disposable deadline | Parse the actual issued DER certificate independently. Verify the issuer-selected identity SAN, client-auth purpose and capped expiration. Bound the lease at the same allocation deadline |

The fixture uses a test-wide timeout, a handshake timeout, an 8 KiB request-body limit and per-connection HTTP/2 limits. It simulates authority time and uses one instance, one pending key and a single-process registry. The private test signer and synchronous SQLite calls run inside the fixture. Production needs a durable registry, independent signer, bounded writer, connection admission limits, per-request deadlines and coordinated stream cancellation. The separate checkpoint experiment still uses framed mTLS. This exercise does not send the full VM checkpoint over HTTP/2 or provision a live worker.

## Integration gates

1. **Listener isolation.** Test trust bundles, SNI and authority mismatches, invalid client purposes, anonymous peers, failed reloads, oversized headers and slow bodies. Verify that bootstrap and worker routes remain disjoint on every listener.
2. **Persistent issuance.** Interrupt reservation, signing, certificate delivery and activation. Replay the same operation and a competing request. Require one live generation and a recoverable issuance receipt. Confirm the issued certificate matches the approved profile.
3. **Revocation races.** Run two gateway replicas over one authority. Pause a request after its first eligibility check, revoke through the other replica and resume. Require the final conditional write to fail. Drop invalidation notifications and force a watermark resync.
4. **End-to-end continuity.** Stream a real guest checkpoint over HTTPS while rotating the worker key. Interrupt a part, activate the new identity, resume from verified ranges and compare the VM result and budget with the local oracle. Revoke during export and verify the last independent save remains readable by an authorized replacement.
5. **Live placement.** Enroll a test VPS, then a disposable allocation under an explicit cost ceiling. Exercise issuer rollover, credential expiry, shutdown and teardown. Require the authority to report unresolved effects separately from transport failures.

Measure handshake rejection by reason, issuance backlog, remaining certificate lifetime at rotation, activation latency, lease margin under transfer load, time from revocation commit to last gateway observation and time to account for outstanding effects. Keep operator-visible decisions linked to the original move or attempt. Limit identity details to the restricted audit trail.
