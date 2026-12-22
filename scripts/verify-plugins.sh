#!/bin/sh
# Local verification and staging only. Receipts stay in the selected directory.
set -eu
test "$#" -eq 1 || { echo "Usage: $0 NEW_OUTPUT_DIR" >&2; exit 2; }
case "$1" in /*) out="$1";; *) out="$PWD/$1";; esac
cd "$(dirname "$0")/.."
export ENGINE_HOME="${ENGINE_HOME:-$PWD}"
binary="${ENGINE_BINARY:-$ENGINE_HOME/target/release/engine}"
if [ -f "$binary.exe" ]; then binary="$binary.exe"; fi
if [ ! -x "$binary" ] || [ ! -f "$ENGINE_HOME/target/client/player_bg.wasm" ]; then
  echo "Build the CLI and WebGPU player first or select the reviewed kit." >&2
  exit 1
fi
python3 -B scripts/check-privacy.py --plugins
mkdir "$out"
digest() { shasum -a 256 "$1" | cut -c 1-64; }
host="${ENGINE_DIGEST:-$(digest "$binary")}"
player="${PLAYER_DIGEST:-$(digest "$ENGINE_HOME/target/client/player_bg.wasm")}"
set -- --require-examples --check --targets --engine "$binary" --engine-sha256 "$host" --player-sha256 "$player" --output "$out/staged"
if [ -n "${BASE_INDEX:-}" ]; then set -- "$@" --base-index "$BASE_INDEX"; fi
if [ -n "${CHANGED_FILES:-}" ]; then set -- "$@" --changed-file "$CHANGED_FILES"; fi
python3 -B tools/catalog.py "$@" > "$out/package-report.json"
python3 -B scripts/check-privacy.py --artifacts "$out/staged"
if python3 -c "import sys,json; sys.exit('capacitor' not in json.load(open(sys.argv[1]))['tested'])" "$out/package-report.json"; then
  python3 -B tools/compile_guest.py --engine "$binary" > "$out/c-guest.json"
fi
cat "$out/package-report.json"
