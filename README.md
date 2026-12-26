# Kaji Harness

A Rust experiment combining a [Pi](https://pi.dev)-style agent loop with
[Fabric](https://github.com/fabric-runtime/pi-fabric)-style program execution.
The first example replays a single tool call offline. It uses a scripted provider
and a small JSON program. Live model providers, TypeScript execution, MCP,
and multi-agent orchestration are future work.

## Try it

With [rustup](https://rustup.rs/) installed, run from the repository root.

```sh
cargo run --locked -- run examples/members.json Cargo.toml
```

The example finds lines containing `members =` and takes the first match.
It prints `members = ["crates/*"]`. To count matches instead, replace
the second step in the example with `{"op":"count"}`.

## How it works

- **crates/cli** builds `kaji`. The host selects the program and input files.
  Both must be UTF-8. The CLI limits the program to 64 KiB.
- **crates/agent** owns the conversation. Implement `Provider::next` to request
  a program or finish with an answer. Each provider call costs one turn.
  Errors end the run. The replay provider takes two turns.
- **crates/fabric** executes 1–32 steps on up to 1 MiB of supplied text.
  Each program starts with the original input. Only its final result (up to
  8 KiB) enters history alongside the call. A program has no filesystem,
  network or shell operations.

Steps operate on lines in order. `contains` matches a case-sensitive literal
`text`, `take` keeps the first N `lines`, and `count` replaces the current
lines with one decimal number. An empty selection counts as zero.

## Development

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

The GitHub Actions workflow runs the same checks on pushes and pull requests.
