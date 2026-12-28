#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
mode="${1:-web}"
case "$mode" in
  web|release) profile="$mode" ;;
  dev) profile=debug ;;
  *) echo "Usage: scripts/wasm.sh [web|release|dev]" >&2 ; exit 2 ;;
esac
out=target/client
extras=""
# wasm-bindgen adds function names back even with the Rust release profile's strip flag.
# Keep symbols for local diagnostics and verification, omit only this custom section in games.
symbols="--remove-name-section"
if [ "$mode" = dev ]; then symbols=""; fi
if [ "${2:-}" = "--verification" ]; then
  out=target/verification
  extras="--features verification"
  symbols=""
fi
tool=cargo
# Read the output from the same directory that Cargo writes, even when the
# caller isolates intermediates from the installation under target/client.
target="${CARGO_TARGET_DIR:-target}"
# Keep the regular player and its release seed intact. The caller supplies a
# nightly with rust-src. Never opt into RUSTC_BOOTSTRAP from a build script.
if [ "${PE_WEB_THREADS:-}" = 1 ]; then
  tool=cargo-web-threads
  out="$out-threaded"
  target="$target/web-threaded"
fi
# The decoder must be independent of the game and its shared memory.
sh scripts/transfer.sh "$out"
export CARGO_TARGET_DIR="$target"
scripts/with-env python3 -B scripts/release_env.py "$tool" build --locked -p player --target wasm32-unknown-unknown --profile "$mode" $extras
mkdir -p "$out"
scripts/with-env wasm-bindgen --target web --no-typescript $symbols --out-dir "$out" --out-name player "$target/wasm32-unknown-unknown/$profile/player.wasm"
scripts/with-env python3 -B scripts/release_env.py game "$out/player_bg.wasm"
wc -c "$out/player_bg.wasm"
