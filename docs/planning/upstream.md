# Reuse map

These are inspected references, isolated experiments and proposed imports. Prefer a maintained dependency or protocol when it preserves upstream fixes. Copy a small self-contained module with its tests when importing the parent would pull in a second host. For TypeScript coupled to its host, port the behavior and fixtures into Rust. Keep upstream-specific code behind a Kaji component.

The [context reuse map](context.md#reuse-from-pi-and-fabric) identifies Pi and Fabric source paths, test fixtures and the proposed Rust equivalents for compaction and recall.

See the [code mode reuse map](code-mode.md#reuse-map) for guest and MCP fixtures and [policy verification](verification.md) for GDP Wired, Bend and Forge.

The [provider reuse map](providers.md#reuse-map) identifies Pi AI, the Pi agent loop, DSH adapters, credential handling and account scheduling fixtures.

See [Herdr Core and Git worktrees](workspaces.md#where-herdr-fits) for the optional terminal protocol adapter and separate Herdr Rust worktree implementation. Both roots use Apache-2.0. Check applicable notices and mark modified files before distributing adapted source.

## First imports to evaluate

| Pinned source | Concrete choice | What would disqualify it |
|---|---|---|
| [Jev 0.11.6 process supervisor](https://github.com/fabric-runtime/jev-fabric/tree/b049748ba646da65abfff2269d89555c417f8ced/crates/jev-fabric/src/proc) and [pure policy](https://github.com/fabric-runtime/jev-fabric/tree/b049748ba646da65abfff2269d89555c417f8ced/crates/jev-core/src) | Try a pinned Rust dependency without default HTTP features. Adapt process-tree cancellation, output caps and monitoring. Keep model selection in Kaji. Offer an upstream extraction of a smaller process crate if needed | Global signal handling conflicts with the TUI, unbounded buffering, missing child cleanup, or mandatory job store. Measure with concurrent jobs before adoption |
| [Pi remote daemon](https://github.com/earendil-works/pi/tree/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/env/daemon) and [v1 protocol](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/env/docs/protocol.md) | Run the upstream Rust binary unchanged over local stdio first. Implement a Rust client for a negotiated subset, then test over SSH. Consider upstreaming the client. The daemon is unpublished and includes more than Kaji needs | Unenforceable scope, inability to restrict extra operations, incompatible cancellation or deployment. Require OS isolation for untrusted jobs. The daemon does not supply a durable team scheduler |
| [Fabric native helper](https://github.com/fabric-runtime/pi-fabric/tree/da33bf1852f9adc29e4a7c9436a2f0303f08d223/native/src) | Compare TTY forwarding and process tree behavior against Jev. Reuse the helper as a binary if PTY gaps remain. Avoid maintaining two process supervisors | Requires duplicate terminal ownership or importing platform-specific unsafe code into the existing unsafe-forbidden workspace |
| [Pi Fovea](https://github.com/fabric-runtime/pi-fovea/tree/9609428c7b20c67e4620a8a9f901ad61c2d55c11) and [Pi Contour](https://github.com/fabric-runtime/pi-contour/tree/7582f17e76d9554c048a9926d96ea8758e514380) | Optional CLI adapters first. Fovea supplies budgeted maps and navigation. Contour supplies evidence tied to a patch snapshot. Run in the selected workspace | A CLI that silently reads the controller checkout, leaks paths or cannot pin output to an input revision. Basic coding must work without either installation |

Feasibility evidence from this planning pass: `cargo +stable check -p jev-fabric --locked --no-default-features` passed in a separate Linux checkout. Its workspace still resolved the proof crate's Git dependencies. This proves compilation only. Compare the dependency graph as a downstream consumer before committing. No remote infrastructure was provisioned.

## Implement equivalent behavior in Rust

| Reference | Bring across | Leave upstream |
|---|---|---|
| [Pi agent loop](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/src/agent-loop.ts), [tests](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/agent/test/agent-loop.test.ts), [sessions](https://github.com/earendil-works/pi/blob/8af3093bee633776a233e26de5fb3bfd3311e3e6/packages/coding-agent/src/core/session-manager.ts) | Translate steering, follow-up, truncation, tool result and branch cases into neutral event fixtures. Compare event order and effects with a scripted model | Node resource loading, TypeScript SDK compatibility and provider-specific transcript types |
| [Fabric supervisor](https://github.com/fabric-runtime/pi-fabric/tree/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/components), [lifecycle](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/components.md), [laws](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/component-laws.test.ts) | Extract test cases for staged activation, late completion, disposal and retained bindings. Use Rust ownership and explicit async shutdown | JavaScript lifecycle plumbing. Ported tests do not confer formal proof |
| [Fabric programs and host](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/architecture.md), [agents and hosted runners](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/agents.md), [mesh](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/skillsets/typescript/fabric-exec/references/mesh.md) | Keep representative guest programs as compatibility fixtures. Port typed host operations, status semantics, cursor delivery and locator-before-start recovery | Pi extension bootstrap and assumptions about sharing a local filesystem across hosts |
| [DSH fork architecture](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/docs/architecture.md), [tool pipeline](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/docs/tool-execution-pipeline.md), [E2B](https://github.com/ryan-brosas/deepseek-harness/tree/31156978c1a7188c458fe4d560c7699e07af1edf/packages/e2b), [subagents](https://github.com/ryan-brosas/deepseek-harness/tree/31156978c1a7188c458fe4d560c7699e07af1edf/packages/subagent) | Profiles, reversible effects, deny-only guards, separable runner adapters and paired filesystem/process bindings | Cordis proxy machinery, automatic package installation and a mandatory web server |
| [Ryan's Fabric fork](https://github.com/ryan-brosas/pi-fabric/tree/be1805f3f850f3decea51cbb9a5ad012bc233131/src) | Review `core/hashline.ts`, `compaction/fold.ts`, `agents/coding-pipeline.ts` and `agents/os-sandbox.ts` separately. Test stale edits, reversible folds and trustworthy verification. Bind edits to a full file revision in addition to a short line anchor | Treat these as fork choices. Defer factory scheduling until a single team reliably recovers |

[OpenCode agents](https://opencode.ai/docs/agents/) and [Claude Code agent teams](https://code.claude.com/docs/en/agent-teams) are interaction references. Adopt the user-visible distinction between a reporting child and a collaborating peer. Design Kaji's own API, UI and storage.

## Release A reuse ledger

The links in the preceding tables pin the inspected sources. This ledger assigns a disposition and a comparison to each family. No upstream patch set or vendored application source is introduced by this plan. The [production manifests](../../Cargo.toml) and [runtime manifest](../../packages/kaji-runtime/Cargo.toml) govern what is actually included. Check the exact selected revision again before any import.

| Method and evidence | Local owner and transfer | Constraint and comparison |
|---|---|---|
| Direct reuse candidate · Pi environment daemon at the pin above, MIT | Later worker adapter could run the unchanged binary over a scoped stdio channel | Deferred beyond A. Compare cancellation and file scope with the [protocol exercise](daemon.md#try-the-protocol). Decline if extra operations cannot be isolated |
| Rust port · Pi loop and Fabric components, MIT | Driver and composition. Translate stream, steering, activation and cleanup semantics into Rust tests | No second supervisor. Compare [turn order](agent-loop.md#run-the-scheduling-tests) and [activation](components.md#run-the-small-ownership-experiment). Check [Fabric notices](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/THIRD_PARTY_NOTICES.md) before copying any worker artifact |
| Rust port · [DSH SSE cases](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/packages/llm/llm-deepseek/tests/sse.spec.ts) and [settings route tests](https://github.com/monotykamary/dsh-multiprovider/blob/6ef17bf537da23ddd5054c1505e0e00341da5e43/tests/routes.spec.ts), MIT | Model module. Port the SSE truncation and terminal cases and the route error redaction test. Keep [account affinity](https://github.com/monotykamary/dsh-multiprovider/blob/6ef17bf537da23ddd5054c1505e0e00341da5e43/tests/service.spec.ts) separate | Compare [stream cases](read-path.md#stream-boundary). Defer multi-account selection and reject ambient account fallback |
| Architectural inspiration · [Cordis core](https://github.com/cordiverse/cordis/tree/56b3d4f725681cf4556c1a8695a709cc3b6eed74/packages/core), MIT | Composition. Map scope disposal and service requirements to typed Rust fields | [DSH vendor index](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/vendor/README.md) names 4.0.0-rc.7 while its [package](https://github.com/ryan-brosas/deepseek-harness/blob/31156978c1a7188c458fe4d560c7699e07af1edf/vendor/cordis/package.json) reports 4.0.1. Resolve the exact diff first. Include and loader plugins have their own provenance |
| Deferred · [DSH Fabric host](https://github.com/monotykamary/dsh-fabric/tree/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/packages/host), MIT | Compatibility team. Compare cancellation and teardown in [the bridge fixture](examples/code-mode/src/lib.rs) | [Inherited notices](https://github.com/monotykamary/dsh-fabric/blob/aeb2f6f1a6b27be9fb82b85ddd44d6fc69faf9a1/THIRD_PARTY_NOTICES.md) trace earlier Pi Fabric and pi-codemode influence. Do not attribute the entire bridge to the fork |
| Compatibility adapter · [OpenCode protocol](https://github.com/anomalyco/opencode/blob/781a52dfe1eb556a08b02a989c8b2ef2ac5abb1c/packages/protocol/src/groups/session.ts), MIT, [Herdr Core](https://github.com/herdrdev/herdr-core/blob/d8bfa75a6a2544c1f15f5fa3525c69c117a8f600/crates/herdr-core/src/client.rs), Apache-2.0 | Later actor and terminal adapters. Bind vendor sessions to a Kaji operation and restrict input to the lease holder | Compare queued versus settled in [client qualification](external-agents.md#qualification-order). Keep account-wide terminal controls on isolated trusted hosts. Review [Herdr app](https://github.com/herdrdev/herdr/tree/fc0f99a5c54e40e60270c4f91c20ebaef03bb924) separately |
| Architectural inspiration · Claude Code teams and [Codex app server](https://developers.openai.com/codex/app-server/) | Team UX and optional protocol adapters. Use documented interfaces and independently authored fixtures | No assumed rights to copy vendor code or credentials. Exercise [mixed clients](external-agents.md#run-the-team-exercise) before claiming support |
| Dependency adoption candidate · Jev, MIT | B's process owner can evaluate its bounded supervisor with the features above | Compare descendant cleanup, native build graph and cancellation with a minimal local implementation. Do not import process, proof or HTTP features into A |
| Rejected for A · Rune, Wasm and QuickJS as primary guest | Compiler. Use the checked [Rust subset](guest-release-a.md) with inspectable suspension and child identities | [Rune and Wasmi comparison](native-code-mode.md#run-the-comparison) covers fixture behavior only. [Wasmtime 52.0.1](https://docs.rs/wasmtime/52.0.1/wasmtime/struct.Config.html#method.consume_fuel) offers fuel and epoch interruption. These do not define durable host-call settlement. No Wasmtime run was measured |

### Cargo and development tools

For the [disposable dependency resolution](rust-architecture.md#what-the-dependency-experiment-established), the package metadata reported the following license choices. Check each lockfile and bundled source again on the shipping target. The root crate's declaration cannot cover all native code.

| Candidate | Reason and boundary | License evidence to retain |
|---|---|---|
| Serde, serde_json, syn, proc-macro2 | Keep Serde for records. Guest enables the syn 2 parser. Guest and DeepSeek both use span locations | MIT or Apache-2.0. Inventory both resolved syn majors |
| Tokio and tokio-util | One executor with bounded channels and cancellation | MIT. Preserve notices for selected sources |
| rusqlite and libsqlite3-sys | A3 reference writer | MIT wrappers. Verify bundled SQLite provenance and compile options separately. Reconsider [Turso](turso.md) only after parity |
| rustix, globset and BLAKE3 | Scoped Linux reads, path matching and revision identity | MIT is an available choice for the first two. BLAKE3 offers CC0-1.0 or Apache options. Include native objects in the review |
| reqwest, futures-util and Rustls | Approved streaming client. No HTTP server in A | First two offer MIT or Apache-2.0. Rustls also offers ISC. Resolved aws-lc-rs reports `ISC AND (Apache-2.0 OR ISC)`. Inspect the native dependency's notices separately |
| Axum | Optional [worker gateway](guest-gateway.md) after local recovery and enrollment | Review the exact lock and transport stack when promoting the gateway. No dependency in the local provider adapter |

Run `forge metadata --locked --offline --format-version 1` and the [package-specific trees](rust-architecture.md#what-the-dependency-experiment-established). Join resolved name, version and source against the selected build graph. Inspect crate archives, native sources, generated files and notices separately. The planning snapshot has no repository license file or declared Cargo license for either Kaji package. Keep both private. Record an owner-approved redistribution policy before distributing a binary or publishing packages. The planning work grants no license on behalf of the owner.

[GDP Wired at the fixture pin](https://github.com/monotykamary/gdp-wired/blob/d20fc421f06f7c01ec36cd91836726f3267f150e/LICENSE) carries an MIT license. Keep its three admission laws and deliberately wrong mutation in the [policy experiment](verification.md#reproduce-from-the-repository-root). Bend 2 remains a second specification. Its redistribution terms must be checked before bundling. The Forge archive inspected for the [build comparison](verification.md#prism-forge) includes MIT and Apache license files. The Linux [installer](../../tools/setup-forge.sh) checks the archive, CLI and compiler plugin against pinned SHA-256 values. Review all three when changing versions.

### Selected Linux builds

The [CI release builds](../../.github/workflows/ci.yml) pipe Cargo's JSON
messages to the [release ledger](../../.github/release_ledger.py) using
Python 3.11 or later. Each row joins a compiled package ID to Cargo metadata
and one lock entry by name, version and source. Features are the union across
that package's artifacts, including build tools. The log lists declared
licenses, locked checksums and build-script link requests. `readelf -d`
reports shared libraries separately. A build input need not ship in the binary.

At `bcf7b95` with Rust and Cargo 1.101.0 on `x86_64-unknown-linux-gnu`,
the lock contained 195 packages. For each profile the compiled set matched
`forge tree --locked --offline -p kaji --target x86_64-unknown-linux-gnu -e normal,build`
with the same features. Fresh and cached builds produced identical rows.
Separately, SHA-256 of every selected registry archive matched the lock.

| Build | Packages including two private crates | Registry archives | Static library requests |
|---|---|---|---|
| Replay | 13 including syn 3.0.10 | 11 | None from Cargo build scripts |
| `--features inspect` | 125 including syn 2.0.119 and 3.0.10 | 123 | aws-lc-sys 0.48.0, blake3 1.8.9 and libsqlite3-sys 0.35.0 |

Both binaries needed libgcc_s, libc and the Linux loader. Inspect also
needed libm. Inspect compiled openssl-probe, with no libssl entry in
`DT_NEEDED`. Neither build compiled ring.

In the bundled SQLite archive, `sqlite3_libversion` reported 3.50.2 and
`sqlite3_compileoption_get` listed `THREADSAFE=1`, `DEFAULT_FOREIGN_KEYS`
and `ENABLE_FTS5`.
The SQLite amalgamation SHA-256 was
`c9a0b6829b81d5f1b78392181f09744c818117a725667411d517b98149fcd3be`.
Review the SQLite source separately from the wrapper's MIT declaration.
Include the nested AWS-LC and third-party Fiat licenses and BLAKE3 assembly
in the notice review. Redistribution and exact-artifact qualification
remain open. CI records checksum declarations. Archive and native-source
inspection remain separate steps.

## Keeping upstream useful

1. For each adopted unit, record URL, full commit, source paths, license, local owner, import method, patches and a repeatable comparison command in a tracked manifest. Link the tests that justify the choice.
2. The inspected Pi, Pi Fabric, Ryan's Fabric and DSH forks, Jev, Fovea and Contour roots each carry MIT licenses. Preserve applicable copyright and permission notices with copied or substantially adapted code and distributions. Check nested licenses, generated assets, test data and dependencies separately. DSH's `THIRD_PARTY_NOTICES.md` and `vendor/README.md` illustrate why the root license alone is insufficient.
3. Keep an unmodified import distinct from the adapter and Kaji-specific changes. If a shared fix is appropriate, prepare a minimal upstream test and patch independently. Submit externally only with project-owner approval. Track accepted changes so a later update can remove local patches.
4. Review updates in focused branches. Compare normalized behavior, dependency and license changes, performance and recovery fixtures. Pin the last passing revision until differences are explained. Keep Kaji-specific grants, UI and product defaults in Kaji.
