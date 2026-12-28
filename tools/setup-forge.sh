#!/usr/bin/env bash
# Install the CLI and its matching codegen plugin from the same verified archive.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 077
export FORGE_HOME="${FORGE_HOME:-$HOME/.forge}"
export PATH="$FORGE_HOME/bin:$PATH"

if [[ $(uname -sm) != "Linux x86_64" ]]; then
  echo "This installer requires Linux x86-64 with glibc." >&2
  exit 1
fi

rustup toolchain install --no-self-update
rustc -vV
if [[ ! -e "$FORGE_HOME/bin/forge" ]]; then
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  archive=forge-v0.2.4-x86_64-unknown-linux-gnu.tar.gz
  curl --fail --silent --show-error --location --proto '=https' --retry 3 \
    "https://github.com/0xtlt/forge/releases/download/v0.2.4/$archive" -o "$tmp/$archive"
  (
    cd "$tmp"
    echo "6b0e6654b2be9ce35cd112b078bda54972a7f4a0f5c24d34181b5aef10d503fd  $archive" | sha256sum -c -
    tar -xzf "$archive" ./bin/forge ./backend/librustc_codegen_forge.so
  )
  "$tmp/bin/forge" setup --no-download --backend "$tmp/backend/librustc_codegen_forge.so"
fi

# Validate existing installations too. Never replace an unrelated Forge.
(
  cd "$FORGE_HOME"
  sha256sum -c - <<'SUMS'
f982c54762543413cf9784b7291b111abfc2ea1e39a75e544b3251046317f450  bin/forge
8d08c4d2145bab071b6fc72d8cb377b1aa87792a4f81ae3c1101e8981c6f39d1  backend/librustc_codegen_forge.so
SUMS
)
forge --version
forge doctor
