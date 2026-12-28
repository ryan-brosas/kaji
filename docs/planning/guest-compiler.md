# A Rust compiler and runtime for Fabric programs

[Port inventory](rust-code-mode.md) · [Host protocol](code-mode.md) · [Core tools](core-tools.md) · [Working example](#run-the-rust-example) · [Rust guest language comparison](native-code-mode.md) · [Rust bytecode](rust-bytecode.md)

**Use Oxc to parse TypeScript, check the supported language against Kaji's tool catalog, then execute verified instructions in a Rust interpreter.** This gives the local harness a place to pause at every tool call, account for work and recover a receipt without rebuilding a JavaScript heap. The tradeoff is substantial language implementation work. Track the programs that fail because of missing language features before expanding the VM.

The target is compatibility with Fabric programs. The first profile intentionally accepts a small language. Advertise its version and examples to the model. Reject unsupported syntax with a precise diagnostic. A successful parse alone says nothing about whether Kaji can safely execute a program.

## Follow one program through the pipeline

```ts
const page = await pi.read({path:"tests/cli.rs", offset:28, limit:3})
return page.lines
```

| Phase | Output for this input | Refusal example |
|---|---|---|
| Parse | Async body containing a const declaration and return | Missing value after `limit:` |
| Bind | `pi` resolves to a host namespace, `page` to local 0 | Return an undeclared local |
| Check | `read(ReadArgs) → Promise<ReadPage>`, await yields `ReadPage`, projecting `lines` yields `string[]` | String limit, unknown tool or missing field |
| Lower | `Read(args, source_offset)` stores page 0, then `Lines(0)` and `Return` | Unsupported expression has no lowering rule |
| Verify | Every local has a producer, all operands are bounded and the tail returns one value | `Lines(9)` after only one read |
| Execute | Host grants one read. The VM returns three lines | Revoked permission, missing receipt or exhausted fuel |

The [executable fixture](examples/rust-guest/src/main.rs) implements these steps for sequential constant reads. Its `Read` instruction fuses submission and completion. The production design below splits them to support suspension.

## Crate choices

Only the five pinned Oxc crates below are direct dependencies of the [experiment](examples/rust-guest/Cargo.toml). Its lockfile is independent of the shipped workspace. The remaining crates are candidates reviewed for their roles. Their versions identify the evaluated API generation. No comparative performance results are assumed.

| Rust crates | Decision | Reason and constraint |
|---|---|---|
| [oxc_allocator](https://docs.rs/oxc_allocator/0.164.0/), [oxc_span](https://docs.rs/oxc_span/0.164.0/), [oxc_ast](https://docs.rs/oxc_ast/0.164.0/) | Use together at 0.164.0 | One arena per compilation and byte spans into the original input. Copy only checked values into owned Rust data |
| [oxc_parser](https://docs.rs/oxc_parser/0.164.0/) and [oxc_semantic](https://docs.rs/oxc_semantic/0.164.0/) | Use together at 0.164.0 | TypeScript grammar, lexical analysis and additional early errors. Kaji owns tool typing and language restrictions. These versions require Rust 1.98 |
| [swc_ecma_parser](https://docs.rs/swc_ecma_parser/48.1.1/) | Alternative parser | Compare malformed input recovery, source offsets, compile time and resident memory on the corpus before considering a switch. Keep one AST family |
| [codespan-reporting](https://docs.rs/codespan-reporting/0.13.1/) | Candidate for CLI rendering | Keep stable codes, spans and related locations in Kaji so the JSON client can consume the same diagnostic |
| [jsonschema](https://docs.rs/jsonschema/0.67.0/) | Evaluate at the host boundary | Compile validators once per trusted descriptor. Disable external retrieval, constrain references and bound validation work. Runtime data still requires validation after static checks |
| [oxc_transformer](https://docs.rs/oxc_transformer/0.164.0/) and [boa_engine](https://docs.rs/boa_engine/0.22.0/) | Alternative Rust JS backend | Evaluate transformation and JS execution if the corpus depends on broad ECMAScript semantics. Keep the Kaji checker and host boundary. Demonstrate metering, job draining and recovery first |
| [wasmparser](https://docs.rs/wasmparser/0.264.0/) and [wasmi](https://docs.rs/wasmi/2.0.6/) | Alternative Wasm backend | Validate and interpret Wasm if a second language justifies a shared bytecode target. Kaji would still need a compiler, value ABI, imports and continuation semantics |

Use `std` collections and a compact instruction enum until profiling warrants an interner or a packed bytecode format. Keep compiler dependencies out of direct tool mode. Measure release binary size, cold worker startup and incremental build time with the same Cargo profile. Check transitive native dependencies and licenses for the selected target before claiming a Rust-only distribution.

## Parser and binder

Follow Fabric's [async wrapper](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/transpile.ts) so a submitted body can use top-level `await` and `return`. Use a virtual source file with a fixed prefix and suffix. Require exactly the expected wrapper and verify its closing span. Reject parser recovery diagnostics, early errors and extra statements outside the body. Ignore checkout configuration, module resolution, JSX and user plugins.

Keep source offsets in UTF-8 bytes. Subtract the prefix length for spans wholly inside the guest. Map synthetic spans to a whole-program diagnostic. Build a line index once and convert to UTF-16 columns only for clients requesting them. Compare emoji, CRLF and multiline diagnostics with Fabric's [stack mapping](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/guest-stack-map.ts).

Traverse by explicit allowlist. Bind names to local IDs or sealed host slots. Reject shadowing of reserved namespaces, duplicate declarations, unsupported computed access and reads before initialization. Reject any AST variant without defined semantics. The fixture also rejects annotations and destructuring. Expand only with tests. Convert arena references to owned IDs, constants and spans before returning a checked module. No arena borrow spans an asynchronous call.

Apply source limits before parsing. Enforce node count, nesting and diagnostic limits while traversing. Parsing itself can consume memory or stack before a traversal budget runs. Put the compiler under independent process limits and a parent deadline.

## Type checker

Start with the intersection of Fabric's [guest declarations](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/guest-types.ts) and the active action descriptors. Intern structural types by stable IDs. Use a worklist of assignability checks with a visited pair set, depth limit and total comparison budget.

- Represent strings, finite numbers, booleans, null, literal values, records, arrays, unions, promises and unknown values. Track missing optional fields separately from explicit null. Define how optional values cross the JSON boundary.
- Convert required properties and closed object schemas into exact tool argument types. Preserve literal enums. Keep numeric bounds and patterns as runtime refinements, checking constants early. Preserve the original validator when translation loses information.
- Check expressions bottom-up with expected types from calls. Resolve `await` before property access. Narrow unions with explicit guards. Join branch-local environments at merge points. Require array and optional-field checks where absence is possible.
- Type a dynamic tool result as `unknown` until checked against a known schema. Disallow unchecked casts, ambient globals and implicit conversions in the first profile. A model-provided type annotation cannot establish host authority.
- Complete checking of the entire module before admitting any tool. For `limit: "3"` report the value span, received string, expected positive integer and action field path. Provide a suggested correction. Recheck edited source from scratch.

A reviewed compatibility test should compare Kaji diagnostics with [Fabric's checker](https://github.com/fabric-runtime/pi-fabric/blob/da33bf1852f9adc29e4a7c9436a2f0303f08d223/src/runtime/type-checker.ts). Classify differences as unsupported language, deliberate stricter policy, upstream-only convenience or a Kaji defect. General TypeScript inference, conditional types, overloads and JavaScript coercion remain major compatibility gaps.

## Lowering and verification

Use an owned typed intermediate representation. Give each expression a result register, type and source span. Preserve source evaluation order and short-circuit behavior. Mark host effects explicitly so optimization can never drop, merge or reorder calls with identical arguments.

```text
block 0
  r0 = record { path: "tests/cli.rs", offset: 28, limit: 3 }
  r1 = submit catalog[0], r0
  suspend r1, resume block 1
block 1 (r2: ReadPage)
  r3 = field r2, lines
  return r3
```

Store a format version, language profile, compiler revision, source digest, catalog digest, type table, constant pool, blocks and instruction-to-span map. Cache by those inputs plus payload schema and options. If payload values participate in constant folding include their identity or disable that optimization. Never cache permission decisions.

Verify decoded artifacts before use. Bound each section before allocating. Check opcode validity, branch targets, reachable returns, register initialization on every incoming edge, operand types, call signatures and continuation result types. Reject control flow entering a resume block without a matching pending call. Require every backward edge to consume fuel. Recheck descriptor identity at dispatch. A verified artifact proves structural consistency only.

## Runtime and host calls

Run a deterministic interpreter in a separate worker. Store a program counter, bounded value arena, registers, execution budget and pending calls. Expose three outcomes to the supervisor, a final value, a suspended request or a typed failure. Keep all workspace and provider authority in the Rust host.

1. Charge the instruction before execution. Charge variable work such as string concatenation, iteration, serialization and array construction by size. Cap live bytes and cumulative allocation separately.
2. On `submit` the host binds the invocation, ordinal and action to a durable operation ID. Validate exact arguments, live grants, deadline and remaining budget. Store the intent before dispatch.
3. Save only serializable continuation data. Bind it to the program digest, ABI, workspace revision and expected receipt. Preserve remaining fuel and deadlines across resume. Never store a raw handle, native stack or credential.
4. Resolve a matching receipt once, validate its payload and reenter at the designated block. A missing receipt for a started write goes to reconciliation. Apply the [agent loop rules](agent-loop.md) even if the guest has already timed out.
5. For parallel calls preserve evaluation order at submission and input order at join. Limit in-flight work. If one promise rejects, observe every admitted sibling until settled or explicitly marked uncertain. Stop accepting new effects on cancellation.
6. Persist the final projection and usage before waking the model. Map runtime faults to source spans. Use the [sandbox boundary](code-mode.md#sandbox-boundaries) for isolation and a host watchdog for a stuck worker.

Test a crash before submission, after intent commit, after a host write, after storing its receipt and just before returning. Replaying a continuation must never duplicate a write. Different compiler or catalog generations require explicit compatibility checks before resume.

## Run the Rust example

From the repository root, use stable Rust 1.98 or later. Fetch the locked dependencies once before running the offline planning suite.

```sh
manifest=docs/planning/examples/rust-guest/Cargo.toml
forge fetch --locked --manifest-path "$manifest"
forge run --no-llvm-fallback --offline --locked --manifest-path "$manifest" --target-dir target/rust-guest
forge test --no-llvm-fallback --offline --locked --manifest-path "$manifest" --target-dir target/rust-guest
```

The program returns `rejects_extra_arguments` at lines 28–30 of the [recorded CLI fixture](../../tests/fixtures/inspect/repo/tests/cli.rs). The input stays fixed as the current CLI evolves. It accepts up to four static `pi.read` calls with literal fields and one `return local.lines`. It uses a fixed catalog, a boolean grant, an in-memory receipt list and one fuel unit per instruction. No JavaScript engine participates.

Six tests cover selecting a page after two reads, a later type error preventing earlier dispatch, malformed or unsupported source, grant checks after compilation, malformed instructions and fuel exhaustion after a receipt. The fixture runs trusted inputs in process. It has no general TypeScript checker, live filesystem, async VM, durable continuation or OS sandbox.

## Next implementation decisions

| Milestone | Evidence required before expanding |
|---|---|
| Checked direct read | Current fixture plus generated descriptor parity, precise spans and stable diagnostics for Unicode and malformed input |
| Search and project | Run the [find, grep and read program](core-tools.md#code-mode-integration) with arrays, destructuring, guards, record construction and cancellation. Compare against direct calls |
| Suspend and resume | Split the fused read into submission and continuation. Exercise restart and duplicate receipt delivery with a local store |
| Mutations | Exercise approval, stale base, cancellation and uncertain results. Require zero duplicate effects under fault injection |
| Broader language | Run captured programs against the pinned upstream reference and Rust execution. Break down failures by unsupported feature and compare cold latency, peak memory, host calls and equivalent final results |

Use the corpus to choose between extending the instruction interpreter and adding a Rust JS backend. Preserve the same checker, operation journal and permission checks in either case. Keep upstream tools confined to reference testing.
