# Porting Pi Fabric code mode to Rust

[Core tools](core-tools.md) · [Execution protocol](code-mode.md) · [Harness](harness.md) · [Upstream process](upstream.md) · [Compiler and guest runtime](guest-compiler.md) · [Rust guest language comparison](native-code-mode.md)

**Decision for the standalone harness. Implement the entire code-mode path in Rust.** This covers program intake, declarations, semantic checks, compilation, guest execution, host calls, permissions, progress, results and recovery. A clean installation should run the acceptance suite without Pi, Fabric, Node, Bun, a TypeScript installation, CPython or a linked QuickJS engine. A requested Bash tool still requires its declared external shell. Audit the dependency graph of the code-mode build separately from optional system integrations.

Release A exposes only the [checked Rust subset](guest-release-a.md) through `fabric_exec`. Follow the [native guest plan](native-code-mode.md) for backend choices. The TypeScript pipeline below covers a separate, deferred Fabric compatibility profile. The compatibility milestones apply only if that profile is selected later.

Keep familiar `fabric_exec` programs as the compatibility target. A Rust implementation can accept TypeScript source. Requiring the model to write Rust and compiling arbitrary programs with Cargo would introduce a separate language and execution contract. The first release should publish an explicit supported language profile, with a plan to expand it against real upstream programs. Full implementation ownership and full upstream language parity are separate milestones.

## Port inventory

See the [Fabric compatibility ledger](fabric-compatibility.md) for the pinned upstream behaviors, current Rust coverage and missing comparisons. The table below describes the target.

| Fabric responsibility | Rust implementation | Proof |
|---|---|---|
| [Program arguments](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/fabric-exec-arguments.ts), payload keys and repeat guard | Parse bounded code, typed named payloads and requested limits. Normalize once. Apply the turn's repeat and cost guards | Oversized inputs fail before checking. A payload change affects the repeat decision |
| [Dynamic guest types](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/dynamic-guest-types.ts) and core overrides | Build a Rust type graph from authorized descriptors. Emit declarations, discovery summaries, route tables and runtime validators from it | Removing a tool removes its declaration and dispatch route together |
| [TypeScript kernel](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/typescript-kernel.ts), checker, repair and source mapping | Rust parser, binder, semantic checker, typed intermediate representation and diagnostics with original spans | Invalid programs cause zero effects. Suggested repairs require a new complete check |
| [Kernel interface](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/kernel.ts), runtime and promises | Rust execution worker with bounded values, instruction accounting, explicit suspension and ordered joins | Timeout, abort, partial output, rejected calls and completion have distinct results |
| [Action registry](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/core/action-registry.ts), Pi provider, MCP and discovery | One host dispatcher for direct calls, generated guest methods and dynamic calls. Adapt [six local tools](core-tools.md) first | Same policy, call evidence and errors through each route |
| [Execution journal](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/exec-journal.ts), durable runs and partial updates | Store invocation identity, effect receipts, safe checkpoints, cancellation, output budgets and progress cursors in the session system | Crash before and after an effect. Recover without repeating a write |
| Other kernels and host surfaces | Inventory Python programs, native code mode, background jobs, images, saved programs, extension aliases and optional actor APIs. Map each to Rust services or explicitly report unavailable | Maintain a versioned compatibility matrix. Do not claim complete Fabric parity while required cases remain unsupported |

Fabric supports multiple backends. Reproduce their observable behavior where relevant to the harness. The production build should have no implicit fallback to an upstream process. For Python compatibility, evaluate the [Monty bridge behavior](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/monty-bridge.ts) and a Rust interpreter in a separate kernel. Mark CPython-specific behavior unsupported until equivalent behavior is tested.

## Compiler and execution path

1. **Parse.** Evaluate a Rust parser such as Oxc or SWC on a virtual async function body. Keep a source map back to the exact submitted bytes. Ignore checkout configuration and plugins. Limit source bytes, AST nodes, nesting and diagnostics.
2. **Bind.** Resolve lexical names, `payloads`, permitted helpers and the catalog snapshot. No implicit imports, filesystem resolution or ambient project globals. Cache only by source, compiler version, options, payload types and authorized catalog digest. Reauthorize every runtime call.
3. **Check.** Implement structural records, arrays, scalar literals, optional fields, narrowing, typed calls, async return types and bounded collection operations first. Treat opaque MCP results as unknown until validated. Reject unsupported syntax and unsound escapes with a span and suggested alternative. Type erasure alone cannot detect a misspelled argument.
4. **Lower.** Generate a small typed instruction set for constants, record access, branches, iteration, call submission, suspension, join and return. Verify operand types, branch targets, stack limits and action references before execution. Keep program data separate from executable instructions.
5. **Run.** Use a Rust interpreter in an isolated process. Charge instructions, allocation, recursion, outstanding calls and emitted bytes. Account for work inside built-ins too. Use an independent host watchdog and a monotonic deadline. Limit the first profile to explicitly defined semantics. Evaluate a Rust JavaScript engine such as Boa against the same corpus if broader JS compatibility becomes necessary.
6. **Suspend and settle.** The VM yields a typed operation to the host and retains a continuation. The host maps a compiler slot to a pinned descriptor, validates the actual arguments and checkpoints the intent. Resume only with a matching receipt. A promise join preserves input order. A rejected promise cannot cancel accepted effects retroactively.
7. **Finish.** Persist the final projected value, logs, emitted artifacts, usage and termination reason. Keep diagnostic locations in submitted-source coordinates. Resume the [agent loop](agent-loop.md) only after accounting for all admitted effects.

### Example lowering

```ts
const page = await pi.read({ path: "tests/cli.rs", offset: 28, limit: 3 })
return page.lines
```

```text
build_record    path="tests/cli.rs" offset=28 limit=3
submit          action_slot=0 invocation=next
suspend         waiting_for=invocation
check_result    schema=ReadPage
get_field       lines
return
```

The worker cannot choose an operation ID or mint a grant. The host allocates the ID, records the invocation ordinal and pins the program digest. A checkpoint after submission needs a link to that record. On restart consume an existing receipt or reconcile the outstanding operation. If continuation state cannot be restored safely, terminate with partial evidence. A previously accepted mutation must never be executed again merely to reconstruct VM state.

## Migration and acceptance

- **Reference corpus.** Pin upstream revisions and capture normalized calls, guest values, diagnostics, effects and termination from [checker tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/type-checker.test.ts), [runtime tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/quickjs-runtime.test.ts) and [provider tests](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/tests/pi-tools-provider.test.ts). Follow upstream licensing and attribution rules. Use synthetic workspaces and stub external effects.
- **First vertical slice.** Compile the read program above through Rust, then run the find, grep and read composition. Compare with direct Rust calls. Publish unsupported constructs and diagnostic differences.
- **Effects.** Add approval, exact edit and create, Bash supervision, interruption and receipt recovery. Exercise every stop boundary and compare workspace bytes as well as guest results.
- **Expansion.** Add dynamic schemas, MCP, parallel calls, progress, saved programs and additional kernels. Track each upstream case as matching, intentionally changed, unsupported or untested. Include Pi's additional `ls` and PowerShell surfaces in the inventory.
- **Distribution.** Build and run offline on a clean target with only declared system facilities. Inspect linked dependencies and launched processes. Measure cold start, warm check time, peak memory, diagnostic quality, successful tasks and duplicate effects. Keep the upstream and QuickJS reference fixtures outside the shipped dependency graph.

The existing [QuickJS test bridge](examples/code-mode/src/lib.rs) proves a Rust host can serve guest calls. It still embeds a C engine and executes fixed JavaScript. The [Rust prototype](guest-compiler.md#run-the-rust-example) now checks and executes a narrow read-only profile. Production coverage and isolation remain planned work. Full TypeScript semantics are a substantial compiler project. Use the compatibility matrix to decide which additional constructs justify that cost.
