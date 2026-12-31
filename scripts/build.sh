#!/bin/sh
# Build the native Venom CLI (`target/release/engine`) and freestanding Wasm32 player (`target/client/`).
set -eu

ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

build_wasm=1
force_wasm="${PE_FORCE_WASM:-0}"
build_lto="${PE_BUILD_LTO:-off}"
while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/build.sh [--no-wasm] [--force-wasm] [--lto off|thin|full]

Build the native release Venom CLI (`targets/pe` -> `target/release/engine`)
and freestanding 0-import Wasm32 WebGPU player (`targets/player-web` -> `target/client/`),
then verify `./pe --version` and `./pe doctor`.

Defaults to `--lto off` for fast local CLI iteration (pass `--lto thin` or
`PE_BUILD_LTO=thin` for ThinLTO release builds) and skips rebuilding
`target/client/player_bg.wasm` when its sources are unchanged (`--force-wasm`
or `PE_FORCE_WASM=1` forces a fresh Wasm rebuild).
EOF
      exit 0
      ;;
    --no-wasm)
      build_wasm=0
      ;;
    --force-wasm)
      force_wasm=1
      ;;
    --lto=*)
      build_lto="${1#--lto=}"
      ;;
    --lto)
      shift
      if [ "$#" -eq 0 ]; then
        echo "Missing argument for --lto (expected off, thin, or full)" >&2
        exit 2
      fi
      build_lto="$1"
      ;;
    *)
      echo "Unknown option: $1 (try --help)" >&2
      exit 2
      ;;
  esac
  shift
done

case "$build_lto" in
  off|thin|full) ;;
  *)
    echo "Invalid LTO mode: $build_lto (expected off, thin, or full)" >&2
    exit 2
    ;;
esac

if [ "${_PE_WITH_ENV:-0}" != "1" ]; then
  exec env PE_BUILD_LTO="$build_lto" PE_FORCE_WASM="$force_wasm" \
    "$ROOT/scripts/with-env" "$0" $( [ "$build_wasm" -eq 0 ] && printf '%s' "--no-wasm" )
fi

if [ ! -x "$VENOM_BIN" ]; then
  echo "error: Venom compiler not found at VENOM_BIN=$VENOM_BIN" >&2
  exit 1
fi
if [ ! -d "$BLOOD_STD_STORE" ]; then
  echo "error: Venom std-store not found at BLOOD_STD_STORE=$BLOOD_STD_STORE" >&2
  exit 1
fi

DB_DIR="${VENOM_DB:-$ROOT/target/venom-db}"
mkdir -p "$ROOT/target/release" "$DB_DIR"

# The command-line authoring host uses wgpu's WGSL compiler even when
# rendering is disabled. Cargo checks the small native binding incrementally.
# Rebuild ignored host libraries from their pinned inputs in a fresh clone.
python3 -B "$ROOT/scripts/native_libraries.py"
"$ROOT/scripts/wgpu.sh"

exe=""
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) exe=.exe ;;
esac

out_bin="$ROOT/target/release/engine$exe"
tmp_bin="$ROOT/target/release/engine.new$exe"
rm -f "$tmp_bin"

# The engine carries the digests of both players' sources, and each player its own, so the engine
# can refuse a player that would draw with other shaders and rules than its own.
player_sources=$(python3 -B "$ROOT/scripts/player_sources.py")

echo "==> [build] Building Pure-Venom CLI (targets/pe -> target/release/engine$exe, --release --fp-strict --lto $build_lto)..."
(
  cd "$ROOT"
  "$VENOM_BIN" build pe.main \
    --release \
    --fp-strict \
    --lto "$build_lto" \
    --db "$DB_DIR" \
    -o "$tmp_bin"
)

python3 -B "$ROOT/scripts/player_sources.py" mark "$tmp_bin" "$player_sources"
python3 -B "$ROOT/scripts/release_env.py" host "$tmp_bin"
mv -f "$tmp_bin" "$out_bin"
chmod 755 "$out_bin"

if [ "$build_wasm" -eq 1 ]; then
  need_wasm=1
  if [ "$force_wasm" != "1" ] && [ -z "${PE_LINK_GAME:-}" ]; then
    if python3 -B - "$ROOT" <<'PY'
import sys
from pathlib import Path
root = Path(sys.argv[1])
sys.path.insert(0, str(root / "scripts"))
import player_sources
target = root / "target/client"
binary = target / "player_bg.wasm"
adapter = target / "player.js"
video = target / "video.mjs"
decoder = target / "transfer.wasm"
recorder = target / ("psychoengine-recorder.exe" if sys.platform == "win32" else "psychoengine-recorder")
if not (binary.is_file() and adapter.is_file() and video.is_file() and decoder.is_file() and recorder.is_file()):
    sys.exit(1)
built = binary.stat().st_mtime_ns
others = [root / "scripts" / n for n in ("venom.pin", "wasm.sh", "wasm_stage.py", "transfer.py")]
others += [root / "web/transfer.mjs", *(root / "tools/transfer").rglob("*.blood"), *(root / "targets/player-recorder").rglob("*.blood")]
if any(p.is_file() and p.stat().st_mtime_ns > built for p in others):
    sys.exit(1)
if adapter.read_bytes() != (root / "web/player.mjs").read_bytes():
    sys.exit(1)
if video.read_bytes() != (root / "web/video.mjs").read_bytes():
    sys.exit(1)
sys.exit(0 if player_sources.compare(binary) == "same" else 1)
PY
    then
      need_wasm=0
      echo "==> [build] Reusing up-to-date target/client/player_bg.wasm (pass --force-wasm or PE_FORCE_WASM=1 to rebuild)"
    fi
  fi
  if [ "$need_wasm" -eq 1 ]; then
    "$ROOT/scripts/wasm.sh" web
  fi
fi

echo "==> [build] Verifying ./pe --version and ./pe doctor..."
"$ROOT/pe" --version
doctor_json=$("$ROOT/pe" doctor)
printf '%s\n' "$doctor_json"
python3 -B -c '
import json, sys
doc = json.loads(sys.argv[1])
if not doc.get("ready"):
    sys.exit("pe doctor reported ready=false: " + json.dumps(doc))
' "$doctor_json"

for threads in "" "-threaded"; do
  client="$ROOT/target/client$threads/player_bg.wasm"
  case "$(python3 -B "$ROOT/scripts/player_sources.py" compare "$client")" in
    other|none)
      echo "==> [build] The browser player is outdated: ${client#"$ROOT"/} was built from other sources than this engine."
      echo "            Web builds are refused until you run ${threads:+PE_WEB_THREADS=1 }./scripts/wasm.sh web"
      ;;
  esac
done

for player in "$ROOT/target/native/psychoengine-player$exe" "$ROOT/target/native/authoring/psychoengine-player$exe"; do
  case "$(python3 -B "$ROOT/scripts/player_sources.py" compare "$player")" in
    other|none)
      echo "==> [build] The native player is outdated: ${player#"$ROOT"/} was built from other sources than this engine."
      echo "            Native previews are refused until you run ./scripts/native.sh"
      break
      ;;
  esac
done
