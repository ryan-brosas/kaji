# Kaji

Kaji aims to combine [Pi](https://pi.dev)'s interactive coding agent with [Fabric](https://github.com/fabric-runtime/pi-fabric)'s multi-agent coordination in Rust.

The CLI replays a read-only program through a scripted provider offline. Live model providers and multi-agent coordination are still planned.

## Design proposal

Start with the [Kaji planning index](docs/planning/README.md) for the architecture, delivery milestones, open decisions and design experiments.

## Run locally

Use stable Rust with Cargo, rustfmt, and Clippy.

```sh
cargo run --locked -- --help
cargo run --locked -- --version
cargo run --locked -- run examples/members.json Cargo.toml
```

The example finds lines containing `members =` and takes the first match.
It prints `members = ["crates/kaji-runtime"]`. To count matches instead, replace
the second step in the example with `{"op":"count"}`.

## How it works

- **src/main.rs** builds `kaji`. The host selects the program and input files.
  Both must be UTF-8. The CLI limits the program to 64 KiB.
- **kaji_runtime::agent** owns the conversation. Implement `Provider::next` to request
  a program or finish with an answer. Each provider call costs one turn.
  Errors end the run. The replay provider takes two turns.
- **kaji_runtime::fabric** executes 1–32 steps on up to 1 MiB of supplied text.
  Each program starts with the original input. Only its final result (up to
  8 KiB) enters history alongside the call. A program has no filesystem,
  network or shell operations.

Steps operate on lines in order. `contains` matches a case-sensitive literal
`text`, `take` keeps the first N `lines`, and `count` replaces the current
lines with one decimal number. An empty selection counts as zero.

## Development

Keep terminal interactions in [the CLI](src/main.rs) and reusable agent logic in [kaji-runtime](crates/kaji-runtime/src/lib.rs). Local Pi and Kaji state stays outside Git.

Run the same checks as CI from the repository root.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
```
