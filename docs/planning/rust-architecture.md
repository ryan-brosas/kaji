# Rust crate architecture for release A

[Planning index](README.md) · [Implementation sequence](release-a.md) · [Complete loop](complete-loop.md) · [Component model](components.md)

**Ship one CLI and one embeddable Rust library.** The first usable release lets a developer ask a repository question, watch a streaming model inspect files, stop, and continue from a durable session. Start with a local Linux workspace, a scripted test provider, one opt-in DeepSeek route, and direct or checked Rust reads. Keep edits, shell execution, teams, external clients, a daemon and remote workers outside this release.

The original [design baseline](https://github.com/ryan-brosas/kaji/tree/1c3e555) shipped offline replay. See [delivery coverage](PROGRESS.md#delivery-coverage) for current features and the [release plan](release-a.md) for the remaining gates. The [loop experiment](examples/harness/src/inspect.rs) is a separate workspace.

## Two packages and one owner

| Decision | Keep two packages | Split into engine, adapters, storage, tools and guest crates now |
|---|---|---|
| Public contract | CLI consumes one library. Internal changes can land together | Cross-crate traits, IDs, errors and conversions need public definitions immediately |
| Build isolation | Optional dependency groups keep replay small | Independent feature selection and incremental rebuilds per crate |
| Authority | The turn owner and journal writer remain private to the library | Separate crates need a narrow interface for requesting and settling work |
| Cost today | Module direction requires review and tests | More manifests, dependency edges and opportunities for cycles before the first real caller |

The [root workspace](../../Cargo.toml) selects the [`kaji` CLI](../../apps/cli/Cargo.toml) as its default member. [The runtime manifest](../../packages/kaji-runtime/Cargo.toml) defines `kaji-runtime`, imported as `kaji_runtime`. Both use edition 2024, inherit version 0.1.0, forbid unsafe code in project sources and have publication disabled. Keep resolver 3 and a single production lockfile. Treat `0.1.0` as the current manifest version. Qualify the interfaces before making stability promises.

The [CLI replay test](../../apps/cli/tests/cli.rs) reads the root manifest with [the members program](../../examples/members.json). Moving the CLI and runtime changed its expected first line to `members = ["apps/cli", "packages/kaji-runtime"]`. The [frozen inspection repository](../../tests/fixtures/inspect/repo) keeps its original files and citation offsets. Keep independent planning workspaces out of the production dependency graph.

### Source layout

This map covers the current workspace. The design and interface sketches
below describe the Release A target. Use [delivery coverage](PROGRESS.md#delivery-coverage)
to check which workflows have shipped and what still needs qualification.

Start with the [CLI entry point](../../apps/cli/src/main.rs) or the
[runtime exports](../../packages/kaji-runtime/src/lib.rs). The columns
list modules under each package's `src/` directory. Some modules serve
several releases.

From the repository root, list the top-level module declarations in
both packages to check the map.

```sh
grep -EH '^(pub )?mod [[:alnum:]_]+;' apps/cli/src/main.rs packages/kaji-runtime/src/lib.rs
```

| Work area | `apps/cli` | `packages/kaji-runtime` |
| --- | --- | --- |
| Default replay | `main.rs` parses the supplied program and input | `agent` runs the conversation. `fabric` runs the bounded text pipeline |
| A · Inspect | `inspect`, `render` | `session`, `driver`, `journal`, `composition`, `scope`, `model`, `context`, `actions`, `guest` |
| B · Fix | `fix`, `work` | `fix` owns the proposal, tests, and acceptance. `fix::work` tracks delegated edits |
| C · Delegate | `review`, `remote` | `review` handles assignments and reports |
| D · Collaborate | `team` | `fix::team` owns the board and shared budgets |
| E · Run unattended | `job`, `inspect::daemon` | `fix::lease` tracks remote resources. `protocol` routes session control to the existing owner. [`herdr`](../releases/herdr.md) reads one local screen |
| F · Extend | `program`, `mcp`, `import`, `hub`, `profile`, `skills` | `program`, `inspector`, `protocol`, `profile`, `skills`, [`pi`](../releases/pi.md) |
| Shared support | [Process tests](../../apps/cli/tests) | `confined` resolves Linux files. `json` checks input bounds. [Interface tests](../../packages/kaji-runtime/tests) exercise the public library |

The [Hub browser files](../../apps/hub) ship inside the optional CLI host.
Rebuild it after changing those files. Both packages use the
[shared fixtures](../../tests/fixtures). The [planning examples](examples)
have their own workspaces.

For a steering change, start in the [socket adapter](../../packages/kaji-runtime/src/protocol/owner.rs).
The [journal](../../packages/kaji-runtime/src/journal/mod.rs) decides whether
to accept the command. The [driver](../../packages/kaji-runtime/src/driver/effects.rs)
applies pending input before sending the next request. The
[daemon process tests](../../apps/cli/tests/inspect/daemon.rs) check recovery
through the same socket.

Keep `agent::Provider::next`, `agent::run`, `fabric::Program::run`, the replay
bounds, and `VERSION` compatible. [Replay](../../packages/kaji-runtime/src/agent.rs)
counts provider calls. An interactive turn can have several attempts.

| Dependency direction | Ownership rule |
|---|---|
| `kaji → kaji_runtime::session` | CLI parses OS arguments and renders events. It never opens the database or submits tool receipts |
| `session → composition → driver` | Build and validate the graph once. Acquire the workspace and writer before returning a handle. Roll back partial activation in reverse order |
| `driver → context, model, actions, guest, journal` | Only the owner commits facts. A reducer maps validated facts to decisions. A bounded async shell starts work after commit |
| `guest → actions` (descriptor types only) | The guest sees types and returns a pending action. The driver sends it through the same dispatcher as direct requests |
| `journal, model, workspace → private value types` | Return typed outcomes to the owner. None can call back into the driver to schedule another turn |

Keep public commands and client events independent of private journal rows. Use `pub(crate)` for cross-module contracts, private fields for validated handles and a single private writer. Do not re-export `rusqlite`, `reqwest`, `syn`, Tokio channel types, a credential, or a raw filesystem handle through the session API.

**When to extract a crate.** Move the compiler and verifier first if a second consumer needs offline checking, a worker requires process isolation, or measured builds justify it. Its input should be source, a language profile and an immutable catalog. Its output should be diagnostics or a verified image. Leave grants, dispatch and the journal in the host. Extract a protocol crate only when an independently versioned client actually needs the wire DTOs. [Components](components.md) remain replaceable through factories regardless of package count.

## Public Rust interface

For a local Rust application beside the Kaji checkout, add the library
under `[dependencies]` in the application's `Cargo.toml`. Adjust the relative
path for your checkout. Omit `features` for replay alone.

```toml
kaji-runtime = { path = "../kaji/packages/kaji-runtime", features = ["local"] }
```

An embedding application that opens a session supplies its own Tokio runtime. The CLI builds one runtime only on the interactive path. Opening a session must never call `block_on` inside the caller's executor.

| Opt-in entry point in `kaji_runtime::session` | Contract |
|---|---|
| `Session::open(options).await -> Result<Session, Error>` | Options select an explicit workspace root, separate state directory, new or existing session, trusted profile and allowed tool surface. Reject unsupported features, unsafe roots and a competing owner before activation |
| `Session::inspect(state_dir, id).await -> Result<Snapshot, Error>` | Load an authorized read-only view. Do not migrate, acquire the writer, restore work or contact a provider |
| `session.composition() -> &str` | Read the activated storage, workspace, model and tool kinds without exposing private configuration |
| `session.id() -> SessionId` | Persist identity separately from a display title. Reopening an existing ID restores the selected branch without issuing a request |
| `session.handle() -> impl SessionHandle + use<>` | Return a cheap owned handle. Clones share one owner. No borrow of the session escapes into spawned tasks |
| `session.shutdown().await -> Result<(), Error>` | Consume the owner, stop admissions, settle or mark unknown work, join tasks and release the lock last. Dropping the owner requests cancellation but cannot certify settlement |

A handle is bound to one session and authorized branch. Use a static client interface so the compiler can enforce that a command future is safe to send to a Tokio task. The following contract is checked by Rustdoc. Fields are deliberately small to show ownership, correlation and error handling. The production API also needs validated ID parsing, formatting, structured evidence accessors and documented error implementations.

```rust
use std::future::Future;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CommandId(pub u128); // caller-generated, stable across retries
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TurnId(u128);
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Revision(u64);
#[derive(Clone)]
pub struct Cursor(String);     // opaque resume position for this subscription
pub struct EvidenceId(u128);
pub struct Snapshot {
    pub cursor: Cursor,
    pub revision: Revision,
    pub status: Status,
    pub recent: Vec<Committed>, // bounded authorized view at cursor
}
#[non_exhaustive]
pub enum Status {
    Idle, Running(TurnId), Held(TurnId), Uncertain(TurnId), Finished(TurnId),
}

#[non_exhaustive]
pub enum Command {
    Ask { text: String },
    Steer { turn: TurnId, text: String },
    FollowUp { text: String },
    Stop { turn: TurnId },
    Resume { turn: TurnId, expected: Revision },
}

pub struct Receipt {
    pub command: CommandId,
    pub turn: Option<TurnId>,
    pub revision: Revision,
    pub cursor: Cursor,
}

#[non_exhaustive]
pub enum Change {
    Accepted(CommandId),
    Resumed(CommandId),
    StopRequested,
    ToolSettled { evidence: EvidenceId },
    Answer { text: String, cites: Vec<EvidenceId> },
    Failed { code: String },
    Stopped,
    ReconciliationRequired,
}
pub struct Committed {
    pub cursor: Cursor,
    pub revision: Revision,
    pub turn: Option<TurnId>,
    pub change: Change,
}
pub struct Preview { pub turn: TurnId, pub attempt: u64, pub text: String }

#[non_exhaustive]
pub enum Error { Busy, Conflict, Denied, ExpiredCursor, Closed, Unconfirmed }
pub trait Feed<T>: Send + 'static {
    fn next(&mut self) -> impl Future<Output = Result<Option<T>, Error>> + Send;
}
pub trait SessionHandle: Clone + Send + Sync + 'static {
    type Events: Feed<Committed>;
    type Previews: Feed<Preview>;
    fn submit(&self, id: CommandId, cmd: Command)
        -> impl Future<Output = Result<Receipt, Error>> + Send;
    fn receipt(&self, id: CommandId)
        -> impl Future<Output = Result<Option<Receipt>, Error>> + Send;
    fn snapshot(&self) -> impl Future<Output = Result<Snapshot, Error>> + Send;
    fn subscribe(&self, after: Option<Cursor>) -> Self::Events;
    fn previews(&self) -> Self::Previews;
}

// Downstream compile check. An owned handle can cross a task boundary.
fn ask<H: SessionHandle>(handle: H, id: CommandId, text: String)
    -> impl Future<Output = Result<Receipt, Error>> + Send + 'static
{
    async move { handle.submit(id, Command::Ask { text }).await }
}

// Prepare once with a fresh ID. Retain this value until admission is known.
#[derive(Clone, Copy)]
struct PendingResume { id: CommandId, turn: TurnId, expected: Revision }
fn prepare_resume(view: &Snapshot, id: CommandId) -> Option<PendingResume> {
    let Status::Held(turn) = view.status else { return None };
    Some(PendingResume { id, turn, expected: view.revision })
}

// Both initial submission and retry use the original typed intent.
fn resume_held<H: SessionHandle>(handle: H, pending: PendingResume)
    -> impl Future<Output = Result<Receipt, Error>> + Send + 'static
{
    async move {
        let PendingResume { id, turn, expected } = pending;
        handle.submit(id, Command::Resume { turn, expected }).await
    }
}
```

The [loop sketch](complete-loop.md#rust-interfaces-and-ownership) uses `async fn` as shorthand. The explicit `+ Send` above is a public guarantee. Keep library consumers generic over `SessionHandle`. It has associated feeds and opaque future types. The runtime can expose one concrete implementation without making every adapter part of the public interface.

### Client behavior

Use the [admission and reconnect contract](session-admission.md) for receipt lookup, duplicate commands, branch revisions and missed events. A receipt lookup reads the caller's own scoped command record without scheduling work. After a lost reply, look up the original ID before interpreting a new snapshot. If resubmission is needed, send the original intent. Never prepare a replacement from the current head with an old command ID.

1. Generate and retain a command ID before submission. Scope idempotency to the authorized caller, session and ID. An identical retry returns the recorded receipt. A different payload conflicts. If the send was interrupted, use the same ID to resolve the outcome.
2. `Receipt` confirms durable admission. A queued follow-up can lack a turn ID until promotion. Consume committed events from the last **processed** cursor. An empty cursor starts at the retained beginning. A stale cursor requires a scoped snapshot and its cursor before catch-up. A head revision guards writes and cannot serve as the display cursor.
3. Preview frames are replaceable. Losing a preview or dropping the last renderer leaves the owner active. A closed feed is never evidence that the model succeeded. Steering applies at a safe request boundary. Stop targets one turn and has a dedicated wake path even when normal submissions are full. A settled stop ends this execution and leaves the turn held. Explicit resume creates a fresh cancellation scope. A finished answer remains terminal.
4. An uncertain attempt produces `ReconciliationRequired` and status `Uncertain`. Check the original attempt before transitioning to `Held`. Resume checks the expected revision and cannot authorize a second billable send by itself. Release A may stop there if provider lookup is unavailable. Keep explicit replacement authorization separate.

Scope evidence lookups to the same handle. A proposed `evidence(id)` returns the permitted relative path, revision digest, line and byte bounds, completeness and a capped excerpt. Recheck access at lookup time. A withdrawn grant withholds the excerpt. A changed file marks the citation stale. Do not substitute current bytes behind an old evidence ID.

`Busy` means no new admission. `Conflict` requires refreshing state or correcting a reused ID. `Denied` requires a policy decision. `Unconfirmed` means the caller must check the original ID. Keep structured failures for the client distinct from truncated model diagnostics. Map errors to stable machine codes at the renderer. Never serialize debug strings or database errors into a public protocol.


### What a caller can configure

Build `OpenOptions` from owned `PathBuf` roots, `New | Existing(SessionId)`, a trusted `Profile`, `Direct | Guest` and explicit limits. Provide constructors for scripted responses and for a configured provider reference. Keep the scripted route usable from an external integration test with only `local` enabled. A trusted embedding application may narrow the catalog and quotas. Model input and project files cannot select a credential, override an endpoint or widen grants. Reopening checks stored workspace identity and profile compatibility before making any work runnable.

| Proposed CLI | Mapping to the library |
|---|---|
| `kaji ask --mode guest "Where does the CLI reject extra arguments?"` | Open new, emit the session ID, subscribe, submit `Ask` and render through the terminal outcome. The selected live profile must already be authorized |
| `kaji session show <id> --json` | Use `Session::inspect` to read the authorized snapshot and recent receipts without recovering jobs |
| `kaji resume <id>` | Open existing, refresh the snapshot, target the resumable turn at its observed revision and wait for the outcome. Show a completed answer without a new request. Report ambiguities explicitly |
| Ctrl-C | Submit `Stop`, wait for a bounded shutdown and print the ID and recovery status. Loss of the client cannot rewind a committed effect |

Make `--json` a renderer switch for all three commands. Send versioned JSON Lines to stdout and human diagnostics to stderr. Each record carries a schema version, kind, session ID, optional turn ID and a scoped payload. Encode IDs and cursors as strings. Durable records include a cursor and revision. Drafts carry the attempt ID and cannot advance the durable cursor. Keep arbitrary file bytes and provider-private continuation data out of JSON. Propose exit 0 for success, 2 for usage, 1 for failure, 3 for unresolved work and 130 for a settled interrupt. Preserve the existing replay exits.

## Private contracts and concurrency

Use concrete structs for the owner, reducer and VM. Inject a clock and scripted IDs in tests. Select replaceable implementations once at activation. A factory can return an `Arc<dyn ModelAdapter>` because the implementation erases its future type at that boundary. This costs one allocation per stream and avoids boxing every decoded delta. The second Rustdoc check exercises that distinction.

```rust
use std::{future::Future, pin::Pin, sync::Arc};

struct Prepared; // immutable attempt-specific request
struct Sink;     // bounded producer for attempt-tagged frames
struct Fault;    // classified failure with send certainty
type Running<'a> = Pin<Box<dyn Future<Output = Result<(), Fault>> + Send + 'a>>;

trait ModelAdapter: Send + Sync {
    fn stream(&self, request: Prepared, sink: Sink) -> Running<'_>;
}
fn run_attempt(adapter: Arc<dyn ModelAdapter>, request: Prepared, sink: Sink)
    -> impl Future<Output = Result<(), Fault>> + Send + 'static
{
    async move { adapter.stream(request, sink).await }
}
```

A task owns the adapter while its stream future borrows it. EOF, a panic or `Ok(())` without a validated terminal frame cannot admit a call. Normalize the task result separately from preview traffic. The driver owns the decision to accept, reject or reconcile.

| Internal operation | Input → output | Invariant |
|---|---|---|
| `reduce` | state + committed fact → updated state and pending decisions | Pure, deterministic. Replaying history cannot start I/O |
| `journal.append` | epoch + expected revision + batch → committed range or conflict | The owner alone requests an append. A single writer thread owns the SQLite connection. Acknowledge after commit |
| `context.project` | branch view + grants + schemas + token budget → prepared request and omission manifest | Check the rendered size, preserve complete exchanges and revalidate the preparation key before reserving a send |
| `model.stream` | prepared attempt + bounded sink → frames and classified completion | Only a reserved attempt may start. No adapter retries or tool access |
| `actions.dispatch` | scoped intent + operation ID + limits → typed receipt and evidence reference | Both routes use identical policy, timeouts, byte accounting and workspace checks |
| `guest.step` | verified image + frame + credit balance + optional receipt → yield, await, return or trap | A suspension contains serializable typed values. Commit the next frame, counters and child intent together |

Keep channels bounded. Reserve a completion slot before spawning each task. Use a separate wake path for stop, a lossy preview channel and a durable cursor for catch-up. Never hold a transaction or a lock guard over an await. Move finite blocking file work off Tokio's executor under a semaphore. Cancellation cannot preempt a blocking syscall. Poll between chunks, bound traversal and discard late results by epoch and operation ID. Run the VM in fuel-limited slices. Finish parsing and lowering on one worker before sending owned IR across threads.

**One action catalog.** Use a closed `Action::{Find, Grep, Read}` enum with typed inputs and results. Generate the model schemas and the `kaji.*` declarations from one immutable descriptor table. Direct mode exposes those three tools. Guest mode exposes `fabric_exec` with the `kaji-rust/1` language profile, whose children lower to those same actions. Hide disabled descriptors from guidance and check grants again on dispatch. Defer the [dynamic registry](components.md) and [TypeScript compatibility profile](rust-code-mode.md). Neither is needed to interpret Rust blocks.

**One recovery example.** A checked program searches, then reads the returned hit. Commit the search receipt, debited credits, next frame and pending read atomically. If the process dies there, reacquire ownership with a fresh epoch, validate the checkpoint and workspace, and dispatch only the pending read. A stale hit invalidates the citation. A lost database acknowledgement requires a lookup by stable ID before another append. A provider request in an uncertain state needs [separate reconciliation](local-recovery.md). Never infer send certainty from missing preview text.

## Cargo feature graph

The two fragments below are **end-state additions** to the existing manifests. Add each dependency with its first consumer. Keep the CLI default empty until [A9](release-a.md#a9--qualify-and-enable-inspect). Cargo feature flags include code. Runtime authorization decides what may run.

**`apps/cli/Cargo.toml` after operator acceptance**

```toml
[features]
default = ["inspect"]
inspect = ["dep:tokio", "kaji-runtime/deepseek", "kaji-runtime/guest"]

[dependencies.tokio]
version = "1"
optional = true
features = ["rt-multi-thread", "signal", "macros"]
```

**`packages/kaji-runtime/Cargo.toml`** — append after the existing `serde` entry in `[dependencies]`.

```toml
serde_json = { version = "1", optional = true }
tokio = { version = "1", optional = true, features = ["rt", "sync", "time", "macros"] }
tokio-util = { version = "0.7", optional = true, default-features = false }
rusqlite = { version = "0.37", optional = true, features = ["bundled"] }
blake3 = { version = "1", optional = true }
rustix = { version = "1", optional = true, features = ["fs"] }
globset = { version = "0.4", optional = true, default-features = false }
syn = { version = "2", optional = true, default-features = false, features = ["full", "parsing", "visit", "printing"] }
proc-macro2 = { version = "1", optional = true, features = ["span-locations"] }
reqwest = { version = "0.13", optional = true, default-features = false, features = ["rustls", "stream"] }
futures-util = { version = "0.3", optional = true, default-features = false, features = ["std"] }

[features]
default = []
local = ["dep:serde_json", "dep:tokio", "dep:tokio-util", "dep:rusqlite", "dep:blake3", "dep:rustix", "dep:globset"]
guest = ["local", "dep:syn", "dep:proc-macro2"]
deepseek = ["local", "dep:reqwest", "dep:futures-util"]
```

### Why these dependencies

| Boundary | Choice | Cost and rejection rule |
|---|---|---|
| CLI and wire records | Keep `std::env::args_os`, Serde and `serde_json`. Define typed errors implementing `Display` and `Error` | Preserve OS paths and replay behavior. Use strict deserializers that detect duplicate keys before building generic JSON values. Revisit Clap when subcommand complexity warrants it |
| Execution | Tokio with bounded channels, supervised tasks and `tokio-util` cancellation tokens | Embedders enable runtime drivers for time and, for HTTPS, I/O. Use the CLI's runtime builder with `enable_all()`. Avoid a second executor or per-call runtimes |
| Journal | `rusqlite` 0.37 bundled, matching the [restart experiment](examples/harness/Cargo.toml). WAL and FULL synchronous mode on supported local disks | Native SQLite build and a dedicated writer. Test locking, crash boundaries and backup/restore. Keep [embedded Turso](turso.md) a candidate behind the same conformance tests. Select one engine per store |
| Workspace | `rustix` scoped opens on Linux, `globset` for bounded path matching, literal grep, BLAKE3 for source identity | Walk relative to a trusted directory handle. Require supported resolution flags and the [workspace policy](core-tools.md#filesystem-boundary). Reject unsafe hard links, mounts and special files. A digest grants no permissions. Fail closed on unsupported platforms |
| Checked code | `syn` 2 and `proc-macro2` with span locations. Keep checking, bytecode and execution in Kaji | Parse a block, report source spans and discard syntax objects after lowering. No `rustc` subprocess, native plugin or general Rust execution. Trim visitor and printing features if the final frontend needs neither |
| HTTPS | `reqwest` 0.13 with defaults off, Rustls and byte streaming, plus `futures-util` for polling | Use an approved HTTPS origin, disable redirects, ambient proxies and automatic retries. Bound partial UTF-8, SSE records, calls and total output. Verify the [provider contract](deepseek-provider.md) before enabling the route |

The HTTPS profile pulls in `aws-lc-rs` through Rustls. Test its native build alongside bundled SQLite on clean CI. Project `unsafe_code = "forbid"` applies to project sources. Review native and transitive code separately. The [toolchain](../../rust-toolchain.toml) tracks stable. Edition 2024 alone does not set a sufficient minimum compiler version. The resolved `globset` declared Rust 1.88. Establish an MSRV only after testing the full locked graph on it.

### What the dependency experiment established

On Linux x86-64 with stable Rust 1.101.0, a disposable copy of `1c3e555` with these additions resolved the following unique packages, including the selected package, build dependencies and procedural macros. Counts exclude dev dependencies. They measure graph size only.

| Selection | Packages | Distinct additions to look for |
|---|---:|---|
| `-p kaji-runtime --no-default-features` | 8 | Serde derive already pulls in `syn` 3 |
| `-p kaji --no-default-features` | 13 | Offline replay, no Tokio, SQLite or HTTPS |
| `-p kaji-runtime --features local` | 46 | Tokio 1.55.0, rusqlite 0.37.0, globset 0.4.22 |
| `-p kaji-runtime --features guest` | 47 | Adds `syn` 2.0.119 and enables span locations on an existing dependency |
| `-p kaji-runtime --features deepseek` | 118 | reqwest 0.13.5, Rustls 0.23.49, aws-lc-rs 1.20.0 |
| `-p kaji` | 122 | Both runtime features and CLI execution features |

To reproduce the resolution, copy the two manifests, lockfile, `src`, `crates`, `examples` and `tests` from the baseline to a scratch directory. Append the two fragments there, then run the commands below in that directory. Substitute each selection above for `-p kaji` on the tree command. The scratch lockfile is experimental. Future resolutions can differ.

```sh
forge metadata --format-version 1 >meta.json
forge check --no-llvm-fallback --workspace --all-features --locked --offline
forge tree --offline --locked -p kaji -e normal,build --prefix none --format '{p}' |
  sed 's/ (\*)$//' | sort -u | wc -l
forge tree --offline --locked -p kaji-runtime --features guest -e features -i syn@2.0.119
```

The scratch build warned about unused dependencies because the baseline had no production callers. Separate smoke tests exercised channels, cancellation, an in-memory query, a scoped Linux open, path matching, hashing and JSON. The [existing guest checker](examples/native-guest/src/lib.rs) accepted the awaited grep/read block and rejected a page size of 42 without enabling `syn/extra-traits`. An HTTPS client built with proxies, redirects and retries disabled. The byte stream consumer type-checked.

These checks establish feature compatibility only. Live inference, durable integrated execution, supported targets and latency remain [release gates](release-a.md). The production manifests and lockfile remain unchanged.
