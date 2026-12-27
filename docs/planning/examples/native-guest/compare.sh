#!/usr/bin/env bash
# Compile only the reviewed fixture. Never point this at a model-supplied crate.
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_TARGET_DIR="$(cd ../../../.. && pwd)/target/native-guest"
mkdir -p "$CARGO_TARGET_DIR"
export KAJI_TEST_WASM="$CARGO_TARGET_DIR/guest.wasm"
rustc +stable --edition 2024 --target wasm32-unknown-unknown --crate-type cdylib \
  -C opt-level=s -C panic=abort wasm.rs -o "$KAJI_TEST_WASM"
cargo +stable test --locked --offline --all-features
