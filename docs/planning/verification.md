# Rust builds and policy verification

[Code mode](code-mode.md) · [Planning index](README.md)

Use [Prism Forge](#prism-forge) for Kaji builds and tests. GDP Wired and Bend 2 remain experiments for checking policy decisions.

## One decision, two checks

A host call can start only when its grant is current, cancellation has not been requested and at least one call remains. Count the next call **before** invoking a handler. With a limit of two, spent values zero and one qualify. Two must fail.

| Experiment | Scope | Observed result |
|---|---|---|
| [GDP Wired admission rule](examples/policy/src/main.rs) | Two Booleans and two natural numbers. Check denial, capacity for one increment and admission of every eligible request | Three step laws proven and checked with an empty assumption list. Changing less-than to less-than-or-equal produced a counterexample |
| [Bend 2 admission rule](examples/policy/admission.bend) | Boolean cases for grant, cancellation and room remaining | Bend 2.0.41 reported all proofs checked with `--verdict` and Lean 4.34.0 |
| [QuickJS bridge](examples/code-mode/src/lib.rs) | Fixed JavaScript, a mock handler, a two-attempt budget and a VM interrupt | Six tests passed on Cargo and Prism Forge on Linux x86-64 |

The Bend experiment takes `room` as input. GDP Wired checks the arithmetic. The two programs have no machine-checked equivalence proof. Neither is linked into the QuickJS fixture or the shipped runtime. The check does not verify that a supplied grant is truthful, that concurrent reservations serialize, or that a handler obeys cancellation.

### Bring a checked rule into the host

1. Specify an independent safety law and a positive acceptance law. A dispatcher that denies everything must fail the latter. Review the requirements separately from the implementation. Keep a deliberately wrong mutation to test the check.
2. Evaluate GDP Wired's Rust emission for the actual admission decision. Pin the prover, input rules and generated artifact. Reproduce it in CI, fail on drift, unproved obligations or unreviewed assumptions, and have production dispatch consume that same implementation. Never silently substitute a permissive handwritten rule.
3. Convert bounded Rust integers to the modeled domain with checked conversions. Reject invalid inputs and test maximum values. Snapshot the live grant and cancellation state, decide and reserve under the same coordinator transaction. Recheck revocation at the effect boundary. An independent attempt counter should limit malformed requests even when a grant is denied.
4. Test the adapter under real concurrency and crashes. Race two calls for the last slot. Interrupt after reservation and before submission. Require one start at most and a recoverable receipt. A step law alone says nothing about that schedule.
5. Extend only when justified. Next candidates are child grant narrowing, no reuse of a stale workspace approval, output bounds and rejection of late task settlements. Keep OS enforcement, network behavior and correctness of user intent outside the proof claim.

Fabric's [verification notes](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/docs/verified-kernels.md) explain the change from hand-written Bend proofs to GDP Wired and the resulting trust assumptions. Its [native Rust proof](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/native-proof/src/main.rs) demonstrates checking, mutation and generated-source comparison. [Jev's Rust laws](https://github.com/fabric-runtime/jev-fabric/tree/b049748ba646da65abfff2269d89555c417f8ced/crates/jev-laws) are another upstream reference. Follow the [reuse policy](upstream.md) before importing source.

### Reproduce from the repository root

```sh
forge run --no-llvm-fallback --locked --manifest-path docs/planning/examples/policy/Cargo.toml --target-dir target/policy
bend docs/planning/examples/policy/admission.bend --verdict
```

The isolated Cargo workspace pins [GDP Wired](https://github.com/monotykamary/gdp-wired/tree/d20fc421f06f7c01ec36cd91836726f3267f150e) 0.75.1 by Git revision. Initial resolution can fetch its Git dependencies. The second command requires [Bend 2.0.41](https://github.com/bendlang/bend/releases/tag/v2.0.41) and [Lean 4.34.0](https://github.com/leanprover/lean4/releases/tag/v4.34.0) on PATH or the matching prebuilt BendTT kernel. Run trusted proof files only. These are development tools. Do not execute model-supplied Bend, compiler plugins or arbitrary Cargo projects in the supervisor.

## Prism Forge

Use [Prism Forge v0.2.4](https://github.com/0xtlt/forge/releases/tag/v0.2.4)
with [Rust 1.101.0](../../rust-toolchain.toml). The [Linux setup](../../README.md#run-locally)
installs a matching code generation plugin. The early QuickJS experiment
showed cache reuse but left the compiler unpinned. The current
[installer](../../tools/setup-forge.sh) verifies the archive before extraction,
checks both installed binaries and runs `forge doctor`.

Forge runs Cargo internally. Keep each manifest and lockfile. Use
`FORGE_NO_LLVM_FALLBACK=1` so a missing or incompatible backend fails
verification. Check the plugin line and any compiler warnings. The
[planning suite](evals.md#run-the-offline-exercises) and the optional
[Wasm comparison](native-code-mode.md#run-the-comparison) also use Forge.
Rustdoc runs the guide examples through `forge test`. Native dependencies,
build scripts and linting can use their own tools. A passing workspace
does not identify the backend for every dependency.

```sh
export FORGE_NO_LLVM_FALLBACK=1
forge doctor
forge test --workspace --locked
forge test --locked --manifest-path docs/planning/examples/code-mode/Cargo.toml
forge doctor
```

[CI](../../.github/workflows/ci.yml) uses a job-local installation and
store. It fetches locked sources before isolating the network. The offline
checks cover the feature matrix, replay dependency list, release artifacts,
six scripted cases and planning fixtures. The manual latency job uses
the same pinned compiler for both revisions. Keep writable stores private
to the same trust domain. Remote cache publication and signing still
require separate approval.

### Linux comparison

At `5476e6f6`, Forge passed the same 848 all-feature tests as the earlier
Cargo run. Both skipped the host-sensitive recovery benchmark and the
reviewed provider recording. The Forge replay and inspect releases
measured 453,520 and 12,464,968 stripped bytes. Both met their existing
limits. All six recorded direct and guest cases passed.

The following single-host observations used `forge build --locked --offline -p kaji`
with a fresh local store, debug symbols and incremental compilation disabled,
and a populated dependency cache. Every run replayed the same member list.

| Build | Wall time | Peak child RSS | Store reuses added |
| --- | ---: | ---: | ---: |
| Empty target and store | 5.806 s | 290,616 KiB | 0 |
| Unchanged | 0.069 s | 43,964 KiB | 0 |
| Comment added to the CLI entry point | 0.187 s | 189,008 KiB | 0 |
| Original source, new target, warm store | 0.193 s | 132,056 KiB | 21 |

These samples demonstrate local cache reuse. They establish no speed
comparison with another compiler or performance threshold for CI.
