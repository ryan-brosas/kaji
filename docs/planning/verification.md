# Policy verification and Rust build experiments

Proposal · [Code mode](code-mode.md) · [Planning index](README.md)

Use GDP Wired to check small policy decisions. Use Bend 2 for an independent specification where the additional review is worth the cost. Evaluate Prism Forge as a developer build option alongside stable Cargo. None of the three tools is required to build the current Kaji CLI.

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
cargo run --locked --manifest-path docs/planning/examples/policy/Cargo.toml --target-dir target/policy
bend docs/planning/examples/policy/admission.bend --verdict
```

The isolated Cargo workspace pins [GDP Wired](https://github.com/monotykamary/gdp-wired/tree/d20fc421f06f7c01ec36cd91836726f3267f150e) 0.75.1 by Git revision. Initial resolution can fetch its Git dependencies. The second command requires [Bend 2.0.41](https://github.com/bendlang/bend/releases/tag/v2.0.41) and [Lean 4.34.0](https://github.com/leanprover/lean4/releases/tag/v4.34.0) on PATH or the matching prebuilt BendTT kernel. Run trusted proof files only. These are development tools. Do not execute model-supplied Bend, compiler plugins or arbitrary Cargo projects in the supervisor.

## Prism Forge

[Prism Forge](https://forge.prismsdk.dev/) provides a Rust codegen backend and build cache. Test it first on local development and repeatable worker builds. Keep a normal Cargo lane for portability, linting and release comparison. The proof checks above are independent of compiler choice.

The planning experiment used [Forge v0.2.4](https://github.com/0xtlt/forge/releases/tag/v0.2.4), Rust 1.101.0 and Linux x86-64. The prebuilt Forge archive matched the release digest. The root CLI tests passed. The QuickJS fixture also passed on both toolchains, including a native C dependency. A second build of the initial five-test fixture into a fresh target directory raised the isolated store's reuse count from zero to 30. The later six-test fixture passed on both toolchains. This is compatibility and cache evidence only. It does not measure a speedup or establish that every dependency used the Forge backend.

```sh
forge doctor
CARGO_TARGET_DIR=target/forge forge test --workspace --locked
CARGO_TARGET_DIR=target/forge forge test --locked --manifest-path docs/planning/examples/code-mode/Cargo.toml
CARGO_TARGET_DIR=target/forge-restored forge test --locked --manifest-path docs/planning/examples/code-mode/Cargo.toml
forge doctor
```

The temporary installation warned about an unpinned default toolchain and missing plugin marker. Before adopting Forge in CI, pair a supported compiler and plugin explicitly, inspect fallback reports, verify release archives and compare the same locked sources under both builders. Measure clean, unchanged, one-file edit and empty-target warm-cache builds separately. Report wall time, peak memory, cache reuse and test parity. Do not share writable caches across trust boundaries. Start with local caching. Remote cache publishing and release signing require separate authorization.

**Adoption criterion.** Keep Forge optional until it improves measured iteration times without changing behavior on supported targets. Keep GDP Wired focused on rules that production actually uses. Retain a second Bend specification only for decisions with enough independent review value to justify maintaining two representations.
