#!/bin/sh
# tear/check.sh: Pure-Venom Tear verification gate (zero Cargo!).
# Runs Venom `pe-verify` (PBT + exhaustive BFS + 8/8 fail-first mutation gates,
# live 15-WorldPlugin + 22-AuthorPlugin gauntlet) + `pe-examples` + `pe-kits`, and JS/TS Tear models in `tear/web/`.
#
# Usage:
#   ./tear/check.sh
#   WEB_MBT_RUNS=50 ./tear/check.sh
set -eu

ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

if [ "${_PE_WITH_ENV:-0}" != "1" ]; then
  exec "$ROOT/scripts/with-env" "$0" "$@"
fi

DB_DIR="${VENOM_DB:-$ROOT/target/venom-db}"
mkdir -p "$DB_DIR"

echo "==> [tear] Pure-Venom pe-verify suite (PBT + exhaustive BFS + 8/8 verify.breaks + 15-WorldPlugin & 22-AuthorPlugin gauntlet)"
"$ROOT/tear/run.sh" "$@"

echo "==> [tear] Pure-Venom pe-examples + pe-kits verification"
(cd "$ROOT" && "$VENOM_BIN" test --release --db "$DB_DIR" packages/pe-examples packages/pe-kits)

if [ -f "$ROOT/tear/web/package.json" ]; then
  if [ -x "$ROOT/tear/web/node_modules/.bin/tear" ]; then
    echo "==> [tear] JS/TS Tear web models (tear/web)"
    (cd "$ROOT/tear/web" && ./node_modules/.bin/tear test --runs "${WEB_MBT_RUNS:-50}")
  elif command -v tear >/dev/null 2>&1; then
    echo "==> [tear] JS/TS Tear web models (tear/web)"
    (cd "$ROOT/tear/web" && tear test --runs "${WEB_MBT_RUNS:-50}")
  else
    echo "==> [tear] Skipping tear/web (tear CLI not installed in tear/web/node_modules; run npm ci in tear/web to enable)"
  fi
fi
