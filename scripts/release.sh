#!/bin/sh
# Maintainer's Venom release entry point. No hosted builder or Cargo toolchain is involved.
# Usage: ./scripts/release.sh [engine] [VERSION | --bump patch|minor|major] [flags...]
#        ./scripts/release.sh --check-env
set -eu
ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

if [ "${1:-}" = "--check-env" ]; then
  exec "$ROOT/scripts/with-env" sh -c '
    printf "VENOM_BIN=%s\nBLOOD_STD_STORE=%s\n" "$VENOM_BIN" "$BLOOD_STD_STORE"
    [ -x "$VENOM_BIN" ] || { echo "missing VENOM_BIN" >&2; exit 1; }
    [ -d "$BLOOD_STD_STORE" ] || { echo "missing BLOOD_STD_STORE" >&2; exit 1; }
    "$VENOM_BIN" --version
    command -v wasm-ld >/dev/null && wasm-ld --version
  '
fi

exec "$ROOT/scripts/with-env" python3 -B "$ROOT/scripts/release/driver.py" "$@"
