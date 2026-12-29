# Release A · From filesystem evidence to a provider response

[Implementation sequence](release-a.md) · [Session admission](session-admission.md) · [Full loop](complete-loop.md) · [Provider contract](deepseek-provider.md)

The owner must be able to explain **which bytes were authorized and which request carried them**. A4 supplies evidence. A5 admits only complete responses and projects the next request. A7 provides one transport. These boundaries are also the test seams. No transport can launch an action directly.

## A4 · Bind an operation to a real source

In `packages/kaji-runtime/src/actions/`, keep descriptor version 1 and the closed enum in `mod.rs`. Resolve named actions, validate arguments and debit calls in `dispatch.rs`. Keep all path resolution, scanning and evidence capture in `workspace.rs`. Use the same dispatcher for direct requests and VM children.

| Operation | Input from the caller | Bounded result and follow-up |
|---|---|---|
| Find | Root-relative scope, slash glob, optional continuation | Deterministically ordered file references and completeness. A reference binds the project, workspace generation, permitted path and observed identity |
| Grep | A permitted scope or selected files and a literal UTF-8 query | Ordered hit handles containing file identity, revision, line and byte range. A partial scan records the cause even when empty |
| Read | A hit or file reference, one-based line and count, optional continuation | A page with source digest, exact byte range, original line information and next position. An explicit path must acquire an equivalent scoped reference first |

In the single-file [loop example](complete-loop.md#a-question-that-exposes-the-difference), the line register stands for a hit in a pinned fixture. A bare line number cannot identify a file in the repository profile. Bind every follow-up to the original source. Never let a rendered excerpt, path string or model-supplied digest confer authority.

1. The operator selects a root and allowed paths outside model input. Reject workspace state directories, secrets and private paths before discovery or matching. Skip repository metadata, hidden paths, build outputs and unsupported names by default. A release test must show the private marker is excluded even when requested explicitly. Ignore rules alone never authorize disclosure.
2. Keep the opened directory descriptor. Resolve relative to it using [openat2](https://man7.org/linux/man-pages/man2/openat2.2.html) with beneath-root, no-symlink and no-mount-crossing resolution. Limit A to supported Linux local filesystems. Reject missing isolation, unsupported flags or ambiguous identities. Never retry by weakening flags. Use a private managed tree for untrusted inputs.
3. Require a regular file on the intended filesystem with a single link. Check the opened descriptor. Avoid blocking special-file opens or reading a device to classify it. Check metadata and membership before and after reading. Hash the exact bounded source used for the excerpt. A held descriptor can refer to an old name after replacement. Reopen under the root and compare identity and revision before using a previous hit. A change invalidates dependent pages.
4. Recheck grants and current source before projection. Data copied into a provider request may become irrevocable at send. Freeze the request and revalidate its preparation key before reservation. If the tree is changing concurrently, report observations tied to their revisions. Require a managed immutable snapshot when coherent cross-file evidence is essential.
5. Return `Denied`, `Stale`, `Unsupported`, `Cancelled` or a typed partial result independently of transport failure. Avoid disclosing a denied file's existence through detailed model errors. Preserve the bounded reason in the local audit record.

### Linux experiment

Run the [workspace open tests](examples/workspace-open/src/lib.rs) on a Linux host with `openat2` available.

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/workspace-open/Cargo.toml \
  --target-dir target/workspace-open -- --nocapture
```

On this Linux host, a regular file opened. The symlink returned `ELOOP` and attempting to leave the fixture root returned `EXDEV`. A hard link opened successfully. Checking the link count on the opened file withheld **both** names. After replacing a file, the held descriptor returned the old contents while reopening the same name returned the new bytes. The test requested `NO_XDEV` but did not attempt a mount crossing. It uses private, controlled files and cannot establish protection from hostile concurrent writers, special file side effects or arbitrary host filesystems.

### Proposed limits for the acceptance fixture

Keep these limits in trusted profile data and persist remaining credits. These are proposed test inputs. Set release budgets from measurements. Lower limits win when scopes overlap.

| Resource | Initial fixture limit | At exhaustion |
|---|---:|---|
| Discovery depth and entries | 16 levels and 10,000 entries per scan | Partial with scan reason. Charge rejected entries too |
| Source and bytes read | 1 MiB per file, 16 MiB per turn | Decline oversized files and stop before exceeding the remaining physical I/O budget, including revalidation |
| Query and hits | 128 UTF-8 bytes, 32 hits per page | Reject oversized queries. Provide a scoped continuation for truncated pages |
| Read page | 8 lines and 8 KiB | End at a character boundary, preserve byte offset and indicate truncation |
| Attempts and operations | 8 model reservations, 16 outer requests, 32 child or direct operations per turn | No new admissions. A failed check still spends an attempted-call credit. Keep separate counters for outer and nested work |
| Provider stream | 64 KiB per SSE record, 1 MiB total response framing, 4 calls per batch | Reject the whole candidate. Keep the attempt and actual usage, if known |
| Assembled arguments | 1 KiB per direct call, 64 KiB for one `fabric_exec` envelope containing at most 8 KiB of decoded source | Bound raw fragments before concatenation and decoded values before parsing. Do not reuse the fixture's 1 KiB cap for a program |
| Deadlines | 10 seconds per workspace operation, 30 seconds without useful provider progress, 120 seconds per attempt | Signal cancellation. Keep unresolved send state when completion cannot be established |

Counters are monotonic across retries and restarts. A direct action consumes one outer and one operation credit. A guest request consumes one outer credit plus one operation credit per dynamic child. Reserve both children of a pair before either can start. Never hold a completion permit while waiting for a sibling permit. Release unused reservations explicitly and preserve actual charges.

The [direct hold test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
shuts down the session after a file load and before its receipt. The
owner retains the physical debit and holds the unfinished slot. Only
explicit resume spends another operation. The [completed worker test](../../packages/kaji-runtime/src/driver/hosting_tests.rs)
covers a finished search and Inspector report waiting for the owner at
shutdown. Each settles once, including queued steering. These checks
cover an orderly shutdown. An abrupt process exit before the debit
commits can still lose physical work.

The [direct pair test](../../packages/kaji-runtime/src/driver/guest_tests.rs)
holds the first file after loading its bytes. It observes the second
receipt before releasing the first, both uninterrupted and across a
shutdown with SQLite recovery. Only the missing call runs again. The
test checks the actual model input, citation links, debit and newest
recall hit. [Client comparisons](../../apps/cli/tests/inspect/parity.rs)
verify both source links before accounting for completion order.

The [owner](../../packages/kaji-runtime/src/driver/effects.rs) shares
four pair permits across direct reads and guest joins. Each pair resolves
its inputs against one handle table and divides its byte allowance
between two workers. The file revisions are pinned individually.
This gives no atomic snapshot of a changing repository.

The [preparation interruption tests](../../packages/kaji-runtime/src/driver/restart_tests.rs)
stop a direct or guest turn or shut down its owner after checking a
source and before reserving the next request. They compare the reopened
ledger with the size of the file, check unchanged evidence and call
counts, then resume and measure the second check. Abrupt loss before
a debit commits remains a gap.

## A5 · Project only complete exchanges

Assign selection and omission records to `context/project.rs`, the normalized assembler to `model/stream.rs` and terminal decisions to `driver/reduce.rs`. The adapter supplies protocol framing and a qualified input-size bound. Untrusted file text is quoted data, including any apparent instruction or control escape. The renderer escapes terminal control characters separately.

1. Pin the session leaf, grant revision, catalog digest, route, pending instruction generation and evidence manifest. Select a stable system prefix, permitted tools, newest request and complete exchanges. Treat an assistant call batch and all its ordered results as an indivisible exchange.
2. Compute `available = window - output_reserve - protocol_margin` with checked arithmetic. Count the *rendered* input including schemas, history and any private continuation. Use a verified counter or a documented conservative bound for that exact profile. Without one, reject live activation. Bytes and cache hits cannot substitute for tokens.
3. If the input exceeds the allowance remove optional retrieval, then shorten excerpts with explicit continuation and coverage markers, then omit eligible old whole exchanges. Keep unresolved work, the newest instruction and mandatory continuation intact. If mandatory content alone exceeds the allowance, fail before reservation. No autonomous long-term memory writes in A.
4. Save the omission reasons, input count and request digest. Compare the preparation key before committing a budget hold. A queued follow-up may advance the journal without changing the current request inputs. Rebase the append on the fresh head only after revalidating the key. Steering invalidates unsent preparation. A changed grant can also invalidate an in-progress result.
5. Reserve one attempt. The adapter returns tagged deltas, final status and accounting. The owner checks every sibling against the frozen schemas, identity map and limits before committing any tool intent. Reject duplicate JSON keys during parsing, extra fields, invalid UTF-8, unknown names and index gaps. Reject the whole batch on a single malformed sibling. No nested operation begins until a guest passes verification.

For a synthetic 8,192-token window with 1,024 for output and 256 for framing uncertainty, the allowance is 6,912. A rendered 7,200-token request with a removable 400-token excerpt fits after removal only if re-rendering confirms the new size. When all 7,200 tokens are mandatory, the send count must remain zero.

## A7 · One approved live binding

Use `model/deepseek.rs` for HTTPS, conversion and accounting and `composition.rs` for a trusted profile. A scripted profile must never resolve a secret. For the first CLI build select an operator-owned profile explicitly, bind one compiled HTTPS origin and a qualified model revision, use text-only tool mode and a fixed spend ceiling. Keep [arbitrary compatible routes](provider-runtime.md) out of A. A model alias without a tested contract cannot activate.

- For the first local qualification use a single explicitly named host credential source (`KAJI_DEEPSEEK_API_KEY` for the isolated CLI test process) as allowed by the [credential plan](credentials.md#release-gates). Resolve it only at the adapter boundary. Do not scan other tools' profiles, fall back to another account or accept a key in command arguments. Keep headers out of traces and error bodies. On logout invalidate queued bindings and cancel affected attempts. Test secret absence using synthetic markers.
- Require an explicitly supported non-thinking tool profile for A. If the selected model requires private passback and the active policy cannot preserve it on restart, refuse activation. A later private store must bind retention, lineage and expiry to that account. A summary cannot supply missing continuation bytes.
- Configure `https_only(true)`, `no_proxy()`, `redirect(Policy::none())` and `retry(reqwest::retry::never())`. [Reqwest 0.13.5](https://docs.rs/reqwest/0.13.5/reqwest/retry/index.html) includes automatic retries for some protocol errors. Own reattempts above HTTP. Use normal certificate and hostname validation. Record the observed submission count at a controlled test server.
- Reserve the maximum authorized cost before sending. Keep each hold until settlement. Unknown usage stays unknown and cannot free credits by assuming zero cost. Use account-specific reported usage only after validation. No credentials, live prompts or network access are needed for ordinary CI.

### Stream boundary

For a qualified chat-completions profile that ends with `[DONE]`, decode bounded response bytes → UTF-8 lines → [SSE records](https://html.spec.whatwg.org/multipage/server-sent-events.html#event-stream-interpretation) → provider JSON deltas → normalized frames. Hold partial lines across chunks. Handle comments and CRLF, join multiple data lines according to the protocol and count all bytes before growing buffers. Never use a keep-alive comment to renew the useful-progress deadline.

| Observation | Decision |
|---|---|
| An argument already forms valid JSON | Still provisional. Only previews may leave the assembler |
| Tool finish reason | Close each slot and retain the candidate. Continue parsing the required tail |
| Usage on the last choice | The [DeepSeek contract](https://api-docs.deepseek.com/api/create-chat-completion) combines usage with the terminal choice. Account once. Accept a separate empty-choice usage tail only under a matching compatibility profile |
| Valid terminal marker and complete legal candidate | Emit one normalized Finish. Validate and commit the decision before dispatch |
| Confirmed auth rejection | End the attempt, classify credential failure and require a corrected binding. No hidden provider fallback |
| Unsupported terminal, refusal or length stop | No dispatch. Record the known terminal and allow only a separately admitted repair when appropriate |
| Connection lost, timeout or cancellation after send without confirmation | Record uncertainty. No replay of the HTTP request on reconnect. Show the operator the attempt ID |

Run this [offline experiment](examples/providers/tests/stream_boundary.rs) with the existing provider workspace.

```sh
forge test --no-llvm-fallback --locked --offline --manifest-path docs/planning/examples/providers/Cargo.toml \
  --target-dir target/providers --test stream_boundary
```

The fixture accepts one synthetic choice, plain text or one grep slot, and one data line per record. It passes every two-chunk split and one-byte chunks through the [existing assembler](examples/providers/src/lib.rs), including a split inside `café`. Every strict prefix must fail to produce a completion. It checks usage on the terminal choice and, separately, a compatibility usage-only tail. It normalizes both shapes without enforcing provider selection. It rejects duplicate usage and unsupported finish reasons, preserves unknown usage and tests UTF-8 and size failures. The fixture's 4 KiB line cap and simplified JSON decoder do not implement the full production limits or strict duplicate-field handling. It does not establish a provider's actual response shape or a tool invocation.

## Integration and rollback

| Unit | Evidence required in addition to the [PR checks](release-a.md) | If it fails |
|---|---|---|
| A4 | Run find → grep → read on shuffled paths. Replace the matching file before read. Expect stale evidence and no excerpt in the next projection | Remove that workspace factory and its declarations. Never substitute a controller-local read |
| A5 | With fixed inputs, replay every chunk boundary and invalid sibling. Stop after the last fragment and before commitment. The recorded branch must show zero premature actions | Keep scripted-only qualification, retain uncertain attempts and disable new live admissions |
| A7 | Match the actual model, endpoint, frame order, stop behavior and measured requests against the pinned profile. Exercise missing credentials, revocation and restart | Disable the live binding without altering the journal. Requalification requires a new profile revision |
