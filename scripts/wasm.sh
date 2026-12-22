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
scripts/with-env python3 -B scripts/release_env.py cargo build --locked -p player --target wasm32-unknown-unknown --profile "$mode" $extras
mkdir -p "$out"
scripts/with-env wasm-bindgen --target web --no-typescript $symbols --out-dir "$out" --out-name player "target/wasm32-unknown-unknown/$profile/player.wasm"
scripts/with-env python3 -B scripts/release_env.py verify "$out/player_bg.wasm"
wc -c "$out/player_bg.wasm"
