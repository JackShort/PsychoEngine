#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
out=$1
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/transfer-build"
export CARGO_PROFILE_WEB_STRIP=symbols
scripts/with-env python3 -B scripts/release_env.py cargo build --locked -p pe-transfer --target wasm32-unknown-unknown --profile web
bin="$CARGO_TARGET_DIR/wasm32-unknown-unknown/web/pe_transfer.wasm"
scripts/with-env python3 -B scripts/release_env.py game "$bin"
mkdir -p "$out"
cp "$bin" "$out/transfer.wasm"
