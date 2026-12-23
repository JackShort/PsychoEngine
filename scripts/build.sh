#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/build.sh

Build the native release CLI and WebGPU player (including all compiled workspace plugins).
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $1 (try --help)" >&2
      exit 2
      ;;
  esac
  shift
done

scripts/with-env python3 -B scripts/release_env.py cargo build --locked --release -p pe
scripts/with-env python3 -B scripts/release_env.py host target/release/engine
scripts/with-env scripts/wasm.sh web
./engine --version
