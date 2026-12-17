#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
scripts/with-env python3 -B scripts/release_env.py cargo build --locked --release -p engine
python3 -B scripts/release_env.py host target/release/engine
scripts/with-env scripts/wasm.sh web
./engine --version
