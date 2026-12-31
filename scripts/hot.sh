#!/bin/sh
# Hot-reload dev host & live patch runner for PsychoEngine desktop player (`targets/player-desktop`).
# Uses isolated `--slot hot` (BLOOD_DEV_CC=libllvm, --dev --hot-swap --fp-strict --lto off) so
# stock `player`, `main`, and `test` build slots remain untouched.
set -eu

ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
if [ "${_PE_WITH_ENV:-0}" != "1" ]; then
  exec "$ROOT/scripts/with-env" "$0" "$@"
fi
cd "$ROOT"

# Ensure native FFI libraries (SDL3/Dawn) exist when building the stock desktop player host.
need_native_libs=0
case "${1:-watch}" in
  build|watch) need_native_libs=1 ;;
  -h|--help|patch|rollback|slots|status) need_native_libs=0 ;;
  *) need_native_libs=1 ;;
esac
for arg in "$@"; do
  case "$arg" in
    -h|--help|--no-build|--workspace|--workspace=*) need_native_libs=0 ;;
  esac
done

if [ "$need_native_libs" -eq 1 ]; then
  python3 -B "$ROOT/scripts/native_libraries.py"
  "$ROOT/scripts/wgpu.sh"
fi

exec python3 -B "$ROOT/scripts/hot_reload.py" "$@"
