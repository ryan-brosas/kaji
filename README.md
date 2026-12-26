# Kaji

Kaji aims to combine Pi's interactive coding agent with Fabric's multi-agent coordination in Rust.

This initial workspace provides a CLI and a shared runtime crate. The CLI supports help and version reporting. Agent execution, model providers, and coordination are still planned.

## Design proposal

Read the [runtime design](docs/design.md), [component architecture](docs/components.md), [mobile and web hub](docs/hub.md), [Session continuity](docs/continuity.md), [delivery plan](docs/delivery.md) and [upstream reuse map](docs/upstream.md). These describe proposed behavior.

## Run locally

Use stable Rust with Cargo, rustfmt, and Clippy.

```sh
cargo run --locked -- --help
cargo run --locked -- --version
```

## Development

Keep terminal interactions in [the CLI](src/main.rs) and reusable agent logic in [kaji-runtime](crates/kaji-runtime/src/lib.rs). Local Pi and Kaji state stays outside Git.

Run the same checks as CI from the repository root.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --locked
```
