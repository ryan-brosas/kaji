# Rust as the language agents write

[Harness](harness.md) · [Fabric port](rust-code-mode.md) · [Core tools](core-tools.md) · [Run the comparison](#run-the-comparison) · [Async Rust interpreter](syn-interpreter.md) · [Loops and parallel reads](kaji-rust-1.md) · [Rust bytecode](rust-bytecode.md)

**Recommendation. Start with a small Rust expression language parsed by `syn` for interactive turns. Keep real Rust compiled to Wasm as the candidate for reusable programs that need the full language.** Use Rune as a comparison for embedding a mature scripting VM. Rune has Rust-like syntax and dynamic values. It cannot satisfy a requirement that the same guest source compile as Rust.

This is a proposed language choice for Kaji. The existing [Oxc prototype](guest-compiler.md) accepts TypeScript while running entirely in Rust. Keep it as the Fabric compatibility reference. Make the selected language explicit in the tool descriptor, saved program and session record. Never silently reinterpret rejected source under a more permissive backend.

## The agent contract

Give the model a short Rust block, predeclared types and only the tool signatures allowed for this turn. The [actual guest file](examples/native-guest/guest.rs) contains this entire program.

```rust
{
    let line = kaji.grep("fn rejects_extra_arguments")?;
    let page = kaji.read(line, 3)?;
    Ok(page)
}
```

The host scopes this exercise to `tests/cli.rs`. Grep returns the first matching one-based line. Read returns an opaque page handle. Only the host can resolve it into evidence. The same block can be parsed into a checked plan or included in a trusted adapter and compiled by `rustc`. Both calls look synchronous. The interpreter can suspend internally while a tool runs. Supporting arbitrary Rust futures is a separate design decision.

For production, expose the [tool contracts](core-tools.md) with typed values such as `PathRef`, `LineNumber`, `FileRevision` and `PageRef`. Bind a match to a source revision so a later read cannot silently switch snapshots. For the above shortcut, the host must have bound exactly one file. A multi-file search returns hits with their own path and revision. A handle is valid only within its invocation and grants no additional permission.

### What counts as Rust

| Question | `syn` and Kaji interpreter | Rune | Rust to Wasm |
|---|---|---|---|
| What does the model write? | Valid Rust syntax within an advertised subset | A separate scripting language with Rust-like constructs | Ordinary Rust targeting a fixed SDK and Wasm target |
| Who checks types? | Kaji implements binding, type rules and allowed effects. `syn` parses syntax | Rune compiles scripts and checks many values dynamically. Add preflight validation for tool contracts | `rustc` checks Rust types, ownership and borrowing. The host still validates data and authority |
| What executes? | Verified Kaji instructions in a Rust worker | Rune bytecode and registered Rust functions | Validated Wasm in an engine such as Wasmi |
| What must ship? | Parser and small interpreter | Rune compiler, VM and selected modules | Runtime for precompiled modules. Compiling new Rust source also needs a pinned compiler, target libraries and linker |
| Where can execution pause? | At explicit host calls with serializable live registers | VM execution can yield. Portable persistence requires additional design | At imports or explicit SDK state transitions. A live Wasm stack is engine-specific |
| Main cost | Maintaining language semantics and diagnostics | Dynamic failures can occur after earlier effects | Compile latency, toolchain distribution, compile-time isolation and ABI design |
| Best fit | Short generated tool compositions | Optional scripts if Rust source compatibility is relaxed | Reviewed reusable computations and richer Rust programs |

A Rust-only implementation requirement also needs a build policy. The standard Rust-to-Wasm toolchain can use LLVM and LLD. A Rust runtime executing a Wasm module does not imply a compiler built entirely from Rust dependencies. If the shipped harness must have no external compiler, limit that route to precompiled modules or keep it disabled.

## Path A • checked Rust blocks with syn

Start with [syn 2.0.119](https://docs.rs/syn/2.0.119/syn/) using `full` and `parsing`. Read a `syn::Block` directly, visit only supported statements and expressions, and lower into owned values before creating any host work. `syn` has no borrow checker, evaluator or sandbox.

1. **Parse with limits.** Bound bytes before parsing and constrain the compiler process. Count nodes and nesting after parsing. Preserve source locations using [proc-macro2 spans](https://docs.rs/proc-macro2/latest/proc_macro2/struct.Span.html) with `span-locations` if diagnostics require them. Never expand macros or resolve external modules.
2. **Bind.** Reserve `kaji` and constructors. Assign each immutable local a slot. Reject unsupported patterns, shadowing, attributes, items, raw pointers, closures, imports, generics and unrecognized syntax. Check path qualification and method receiver identity.
3. **Check.** Derive method signatures from the authorized catalog. Infer types from literal arguments and previously defined slots. Require `?` on a fallible tool call and a compatible final `Ok`. Model errors as a tagged result with the original call ID. Validate the whole block before execution.
4. **Lower and verify.** Convert the example to `Grep(query) → Line[0]`, `Read(Line[0], 3) → Page[1]` and `Return(Page[1])`. Check slot types and bounds independently if loading cached plans. Preserve the source span for each operation.
5. **Run.** Reuse the [guest runtime protocol](guest-compiler.md#runtime-and-host-calls) for suspension, live authorization, budgets and receipts. Store phase, program digest, pending operation and live typed values. Never replay an earlier write to reconstruct a local.

Add bounded iteration over returned collections, record construction, option matching and filtering only after real tasks need them. Specify integer overflow, indexing, short-circuit evaluation and ownership for every addition. Restrict data to owned values and opaque IDs first. Use a trusted SDK reference build to check accepted examples against `rustc`. Parsing valid tokens alone cannot guarantee valid Rust semantics.

A useful rejection should tell the model what to change. For `kaji.read(page, 3)?`, identify argument one, the actual `PageRef`, expected `LineNumber` and the preceding grep binding. Offer no automatic fallback to compilation or shell execution.

## Path B • Rune

[Rune 0.14.2](https://docs.rs/rune/0.14.2/rune/) supplies an embeddable compiler, bytecode VM, values, modules and async facilities. The [equivalent script](examples/native-guest/guest.rn) uses two registered functions. The fixture starts with `Context::new()`, installs a small module, compiles an in-memory source and calls `main` under [an instruction budget](https://docs.rs/rune/0.14.2/rune/runtime/budget/index.html).

This saves language implementation work for loops, collections and functions. The cost is a different guest language. In particular, a later dynamic argument error can arise after a previous host effect. Keep mutations gated behind checked plans or require a separate restricted preflight pass. Every callback must independently limit input, cost and lifetime. The VM's instruction budget cannot meter arbitrary Rust work inside a native function.

For interactive execution supervise the VM and its pending host calls. A yielded VM can stay alive inside a worker. A durable restart needs an explicit checkpoint format or a safe stopping boundary. Reinstantiating and rerunning the entire script after an unknown write is unacceptable. Choose Rune only if the value of scripting features outweighs losing the same-source Rust guarantee.

## Path C • compile Rust to Wasm

Use a pinned [wasm32-unknown-unknown target](https://doc.rust-lang.org/rustc/platform-support/wasm32-unknown-unknown.html) and [Wasmi 2.0.6](https://docs.rs/wasmi/2.0.6/wasmi/). The [trusted adapter](examples/native-guest/wasm.rs) includes the same Rust block as path A inside a function that returns `Result<u32, ()>`. The adapter owns the Wasm imports and export. The guest uses a safe SDK. Only an interned query ID, line number, limit and page handle cross the example ABI.

1. **Compile separately.** For reviewed saved programs, compile once and bind the artifact to source, SDK, target, compiler version and flags. For untrusted submissions, require an isolated build worker with no workspace, credentials or network, a fixed sysroot and a bounded virtual input. Control the wrapper, flags and dependencies. Disable build scripts, external modules and procedural macros. Compile-time file access and resource exhaustion require isolation even when execution will happen in Wasm.
2. **Admit a module.** Validate binary structure and enforce an explicit import and export contract. Set limits on module size, memories, tables and functions. Reject unexpected start functions before instantiation. Use the checked Wasmi loader with its `validate` feature. Do not link WASI or ambient host services.
3. **Run separately.** Give each invocation a fresh store, fuel, memory ceiling and watchdog. Route imports through the same Rust dispatcher. Charge native operations separately. Treat guest integers as untrusted. For variable data, bound ranges, copy bytes before yielding and validate all result handles against the current invocation.
4. **Handle suspension.** For saved programs needing durable effects, prefer an explicit `step(state, receipt) → request | done` ABI. The guest returns a versioned state value before a host action. Persist it with the intent and resume only with the matching receipt. Arbitrary synchronous imports in the example do not supply durable continuation semantics.

Caching makes this route attractive when a program is run many times. A cache hit still requires current policy checks. If arbitrary Rust syntax, traits, generics and compiler diagnostics become mandatory for every generated block, choose this path with an isolated compiler and measure cold latency before enabling it by default.

## Run the comparison

From the repository root, fetch the locked dependencies once. The default executable uses `syn` and its dependencies. The test suite also builds bundled SQLite and AWS-LC with a native toolchain and opens temporary loopback ports for the [worker transport exercise](guest-transport.md#run-the-experiment).

```sh
manifest=docs/planning/examples/native-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge run --no-llvm-fallback --locked --offline --manifest-path "$manifest" --target-dir target/native-guest
forge test --no-llvm-fallback --locked --offline --manifest-path "$manifest" --target-dir target/native-guest
```

For the full comparison install the Wasm standard library for the [pinned toolchain](verification.md#prism-forge) from the repository root, then run the [comparison script](examples/native-guest/compare.sh). Forge builds the [Wasm adapter](examples/native-guest/wasm/Cargo.toml) separately so the host tests keep their native target.

```sh
rustup target add wasm32-unknown-unknown
bash docs/planning/examples/native-guest/compare.sh
```

The [Rust host and tests](examples/native-guest/src/main.rs) exercise three default tests and two optional backends. The ordinary planning suite also runs the [eight async interpreter tests](syn-interpreter.md#run-the-tests). The Wasm and Rune cases require the optional features and the freshly built Wasm artifact. The fixture is for trusted examples only. Never compile arbitrary model text with this script.

| Observed check | Result |
|---|---|
| `syn` checks the block and executes a typed plan | Passed |
| Invalid later call, unsupported expression or wrong binding prevents earlier effects | Passed for the tested `syn` cases |
| Permission withdrawn between grep and read | Read denied in the host test |
| Same `guest.rs` compiled by Rust and invoked through Wasmi | Passed |
| Equivalent Rune script with registered host calls | Passed |

All three positive cases checked the ordered calls `grep, read`, page handle and a three-line page containing the [CLI regression test](../../apps/cli/tests/cli.rs). The file is embedded at build time. The example only recognizes one query, one file and the two-operation shape. It does not benchmark throughput, compare general error behavior, isolate hostile code or demonstrate persistent recovery.

## Decision gates for the harness

1. Compare the Rust block with direct calls and the [Fabric-compatible profile](guest-compiler.md) on identical workspaces. Extend the task set to include find, bounded filtering, changed revisions, denied edits and interrupted tests. Preserve the same catalog, permission decisions and evidence budget.
2. Give each backend the same model, task descriptions and retry limits. Provide language-specific signatures. Record first-pass validity, completed tasks, repair turns, prompt tokens, excess host calls and diagnostic quality. Count unsupported syntax as a failure for that profile.
3. Separate clean build time, cold guest compilation, warm plan lookup, time to first host call and end-to-end latency. Report repeated measurements, toolchain size and peak memory. VM instruction budgets are backend-specific and cannot be compared as equivalent units.
4. Require zero unexpected writes, duplicate effects or unauthorized calls. Kill the worker after every admitted operation and verify recovery. A faster backend that loses the operation record fails this gate.
5. Keep one advertised default language per session. If short Rust blocks cover the corpus, continue the `syn` path. If missing Rust semantics dominate failures, prioritize Wasm. Reconsider Rune only with an explicit decision to support a separate scripting language. Keep the TypeScript frontend available as a compatibility experiment without making it a prerequisite for Rust guests.
