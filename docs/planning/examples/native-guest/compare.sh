#!/usr/bin/env bash
# Compile only the reviewed fixture. Never point this at a model-supplied crate.
set -euo pipefail
cd "$(dirname "$0")"
export FORGE_NO_LLVM_FALLBACK=1
forge doctor
export CARGO_TARGET_DIR="$(cd ../../../.. && pwd)/target/native-guest"
forge build --no-llvm-fallback --locked --offline --manifest-path wasm/Cargo.toml \
  --target wasm32-unknown-unknown --release
export KAJI_TEST_WASM="$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/kaji_wasm_fixture.wasm"
forge test --no-llvm-fallback --locked --offline --all-features
