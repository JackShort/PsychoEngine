#!/bin/sh
# Build the native Venom CLI (`target/release/engine`) and freestanding Wasm32 player (`target/client/`).
set -eu

ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

build_wasm="${PE_BUILD_WASM:-1}"
force_wasm="${PE_FORCE_WASM:-0}"
force_cli="${PE_FORCE_CLI:-0}"
build_dev="${PE_BUILD_DEV:-0}"
build_release="${PE_RELEASE_BUILD:-0}"
build_opt="${PE_BUILD_OPT:-}"
build_lto="${PE_BUILD_LTO:-off}"
build_symbols="${PE_CLI_SYMBOLS:-0}"
while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/build.sh [--dev] [--release] [--opt 0|1|2|3|s|z] [--lto off|thin|full] [--symbols] [--force] [--no-wasm] [--force-wasm]

Build the native Pure-Venom CLI (`targets/pe` -> `target/release/engine`)
and freestanding 0-import Wasm32 WebGPU player (`targets/player-web` -> `target/client/`),
then verify `./pe --version` and `./pe doctor`.

Defaults to `--opt 1 --pkg-opt world=3,art=3,pe-math=3 --lto off`
for fast local CLI iteration (`--dev` uses `--dev --lto off`; `--opt 2` / `PE_BUILD_OPT=2`
selects uniform `-O2`; `--release`, `PE_RELEASE_BUILD=1`, `--lto thin`, or `PE_BUILD_LTO=thin`
builds full `--release --fp-strict --lto <mode>`). Both the CLI and `target/client/player_bg.wasm`
are skipped when already up-to-date (`--force` / `PE_FORCE_CLI=1` and `--force-wasm` /
`PE_FORCE_WASM=1` force fresh builds). `--symbols` (or `PE_CLI_SYMBOLS=1`) keeps the names of
functions in the CLI, for profiles of long authoring commands.
EOF
      exit 0
      ;;
    --no-wasm)
      build_wasm=0
      ;;
    --force-wasm)
      force_wasm=1
      ;;
    --force)
      force_cli=1
      ;;
    --dev)
      build_dev=1
      ;;
    --release)
      build_release=1
      ;;
    --symbols)
      build_symbols=1
      ;;
    --opt=*)
      build_opt="${1#--opt=}"
      ;;
    --opt)
      shift
      if [ "$#" -eq 0 ]; then
        echo "Missing argument for --opt (expected 0, 1, 2, 3, s, or z)" >&2
        exit 2
      fi
      build_opt="$1"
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

case "$build_opt" in
  ""|0|1|2|3|s|z) ;;
  *)
    echo "Invalid opt level: $build_opt (expected 0, 1, 2, 3, s, or z)" >&2
    exit 2
    ;;
esac

if [ "${_PE_WITH_ENV:-0}" != "1" ]; then
  exec env \
    PE_BUILD_WASM="$build_wasm" \
    PE_FORCE_WASM="$force_wasm" \
    PE_FORCE_CLI="$force_cli" \
    PE_BUILD_DEV="$build_dev" \
    PE_RELEASE_BUILD="$build_release" \
    PE_BUILD_OPT="$build_opt" \
    PE_BUILD_LTO="$build_lto" \
    PE_CLI_SYMBOLS="$build_symbols" \
    "$ROOT/scripts/with-env" "$0"
fi

if [ ! -x "$VENOM_BIN" ]; then
  echo "error: Venom compiler not found at VENOM_BIN=$VENOM_BIN" >&2
  exit 1
fi
if [ ! -d "$BLOOD_STD_STORE" ]; then
  echo "error: Venom std-store not found at BLOOD_STD_STORE=$BLOOD_STD_STORE" >&2
  exit 1
fi

mkdir -p "$ROOT/target/release"

# The command-line authoring host uses wgpu's WGSL compiler even when
# rendering is disabled. Rebuild ignored host libraries from their pinned inputs in a fresh clone.
python3 -B "$ROOT/scripts/native_libraries.py"
"$ROOT/scripts/wgpu.sh"

exe=""
is_win=0
case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) exe=.exe; is_win=1 ;;
esac

out_bin="$ROOT/target/release/engine$exe"
raw_bin="$ROOT/target/release/engine.raw$exe"
tmp_bin="$ROOT/target/release/engine.new$exe"
stamp_file="$ROOT/target/release/engine.stamp.json"

# Choose optimization profile:
# - Explicit --opt / PE_BUILD_OPT: --opt <level>
# - --dev: true EmitPurpose.Dev (`--dev --fp-strict --lto off`, -O0)
# - --release, PE_RELEASE_BUILD=1, or non-off LTO (thin/full): full --release (-O3)
# - Default local (--lto off): --opt 1 with hot packages at -O3
if [ -n "$build_opt" ]; then
  opt_desc="--opt $build_opt --fp-strict --lto $build_lto"
  profile_key="opt=$build_opt:lto=$build_lto"
elif [ "$build_dev" = "1" ]; then
  build_lto="off"
  opt_desc="--dev --fp-strict --lto off"
  profile_key="dev:lto=off"
elif [ "$build_release" = "1" ] || [ "$build_lto" != "off" ]; then
  opt_desc="--release --fp-strict --lto $build_lto"
  profile_key="release:lto=$build_lto"
else
  opt_desc="--opt 1 --pkg-opt world=3,art=3,pe-math=3 --fp-strict --lto off"
  profile_key="local:opt=1:hot=world,art,pe-math:lto=off"
fi
if [ "$build_symbols" = "1" ]; then
  opt_desc="$opt_desc --symbols"
  profile_key="$profile_key:symbols"
fi

# The engine carries the digests of both players' sources, and each player its own, so the engine
# can refuse a player that would draw with other shaders and rules than its own.
player_sources=$(python3 -B "$ROOT/scripts/player_sources.py")

cli_digest=$(python3 -B - "$ROOT" "$profile_key" "$player_sources" <<'PY'
import hashlib, os, sys
from pathlib import Path

root = Path(sys.argv[1])
profile_key = sys.argv[2]
player_sources_text = sys.argv[3]
sys.path.insert(0, str(root / "scripts"))
import native_libraries, player_sources

state = hashlib.sha256()
state.update(b"pe-cli-stamp-v1\n")
state.update(f"profile:{profile_key}\n".encode())
state.update(f"build_version:{os.environ.get('PSYCHOENGINE_BUILD_VERSION', '').strip()}\n".encode())
state.update(f"player_sources:{player_sources_text}\n".encode())
state.update(f"std_store:{os.environ.get('BLOOD_STD_STORE', '')}\n".encode())
for rel in ("workspace.blood", "scripts/venom.pin", "scripts/build.sh"):
    p = root / rel
    if p.is_file():
        state.update(f"file:{rel}:{hashlib.sha256(p.read_bytes()).hexdigest()}\n".encode())
host_plat = native_libraries.here()
for lib_path in (
    root / "ffi/wgpu/lib/libpe_wgpu.a",
    root / "ffi/wgpu/lib/pe_wgpu.lib",
    root / "ffi/codecs/vendor" / host_plat / "lib/libmeshoptimizer.a",
    root / "ffi/codecs/vendor" / host_plat / "lib/meshoptimizer.lib",
    root / "ffi/codecs/vendor" / host_plat / "lib/libufbx.a",
    root / "ffi/codecs/vendor" / host_plat / "lib/ufbx.lib",
    root / "ffi/codecs/vendor" / host_plat / "lib/libminiaudio.a",
    root / "ffi/codecs/vendor" / host_plat / "lib/miniaudio.lib",
):
    if lib_path.is_file():
        st = lib_path.stat()
        state.update(f"lib:{lib_path.relative_to(root).as_posix()}:{st.st_size}:{st.st_mtime_ns}\n".encode())
for pkg_dir in player_sources.linked(root, "pe"):
    for folder, files in player_sources.walk(pkg_dir):
        for fname in files:
            if fname.endswith("_tests.blood"):
                continue
            if Path(fname).suffix in player_sources.KINDS or fname == "package.blood":
                p = folder / fname
                rel = p.relative_to(root).as_posix()
                raw = p.read_bytes().replace(b"\r\n", b"\n")
                state.update(f"src:{rel}:{hashlib.sha256(raw).hexdigest()}\n".encode())
print(state.hexdigest())
PY
)

need_cli=1
if [ "$force_cli" != "1" ] && [ -f "$out_bin" ] && [ -f "$stamp_file" ]; then
  if python3 -B - "$ROOT" "$out_bin" "$stamp_file" "$cli_digest" <<'PY'
import hashlib, json, sys
from pathlib import Path

root = Path(sys.argv[1])
out_bin = Path(sys.argv[2])
stamp_file = Path(sys.argv[3])
expected_digest = sys.argv[4]
sys.path.insert(0, str(root / "scripts"))
import player_sources

try:
    meta = json.loads(stamp_file.read_text(encoding="utf-8"))
    st = out_bin.stat()
except (OSError, ValueError):
    sys.exit(1)
if not isinstance(meta, dict):
    sys.exit(1)
if meta.get("inputDigest") != expected_digest:
    sys.exit(1)
if meta.get("size") != st.st_size or meta.get("mtimeNs") != st.st_mtime_ns:
    sys.exit(1)
if player_sources.compare(out_bin) != "same":
    sys.exit(1)
if hashlib.sha256(out_bin.read_bytes()).hexdigest() != meta.get("binarySha256"):
    sys.exit(1)
sys.exit(0)
PY
  then
    need_cli=0
    echo "==> [build] Reusing up-to-date target/release/engine$exe (pass --force or PE_FORCE_CLI=1 to rebuild)"
  fi
fi

need_wasm=0
if [ "$build_wasm" -eq 1 ]; then
  need_wasm=1
  # Use the same variant as wasm.sh, even if only one was built locally.
  web_target=target/client
  if [ "${PE_WEB_THREADS:-}" = 1 ]; then web_target=target/client-threaded; fi
  if [ "$force_wasm" != "1" ] && [ -z "${PE_LINK_GAME:-}" ]; then
    if python3 -B - "$ROOT" "$web_target" <<'PY'
import sys
from pathlib import Path
root = Path(sys.argv[1])
sys.path.insert(0, str(root / "scripts"))
import player_sources
target = root / sys.argv[2]
binary = target / "player_bg.wasm"
adapter = target / "player.js"
video = target / "video.mjs"
decoder = target / "transfer.wasm"
recorder = target / ("psychoengine-recorder.exe" if sys.platform == "win32" else "psychoengine-recorder")
if not (binary.is_file() and adapter.is_file() and video.is_file() and decoder.is_file() and recorder.is_file()):
    sys.exit(1)
built = binary.stat().st_mtime_ns
others = [root / "scripts" / n for n in ("venom.pin", "wasm.sh", "wasm_stage.py", "wasm_profile.py", "transfer.py")]
if target.name == "client-threaded":
    others.append(root / "scripts/wasm_threads.py")
others += [root / "web/transfer.mjs", *(root / "tools/transfer").rglob("*.blood"), *(root / "targets/player-recorder").rglob("*.blood")]
if any(p.is_file() and p.stat().st_mtime_ns > built for p in others):
    sys.exit(1)
from wasm_stage import player_adapter
try:
    expected = player_adapter(root, binary, target.name == "client-threaded")
except (ValueError, IndexError):
    sys.exit(1)
if adapter.read_bytes() != expected:
    sys.exit(1)
if video.read_bytes() != (root / "web/video.mjs").read_bytes():
    sys.exit(1)
sys.exit(0 if player_sources.compare(binary) == "same" else 1)
PY
    then
      need_wasm=0
      echo "==> [build] Reusing up-to-date $web_target/player_bg.wasm (pass --force-wasm or PE_FORCE_WASM=1 to rebuild)"
    fi
  fi
fi

build_cli_now() {
  echo "==> [build] Building Pure-Venom CLI (targets/pe -> target/release/engine$exe, $opt_desc)..."
  # Per-entry slot (`--slot pe`) avoids cross-entry check thrashing against player/test.
  # Never unlink or mutate `$raw_bin` in-place so Venom's `build_product_hit` fires in ~0.10 s.
  (
    cd "$ROOT"
    if [ -n "${VENOM_DB:-}" ]; then
      mkdir -p "$VENOM_DB"
      # shellcheck disable=SC2086
      "$VENOM_BIN" build pe.main $opt_desc --db "$VENOM_DB" -o "$raw_bin"
    else
      # shellcheck disable=SC2086
      "$VENOM_BIN" build pe.main $opt_desc --slot pe -o "$raw_bin"
    fi
  )
  rm -f "$raw_bin.publish.lock" "$tmp_bin" "$tmp_bin.publish.lock" "$out_bin.publish.lock"
  if [ "$(uname -s)" = Darwin ] && /bin/cp -c -p "$raw_bin" "$tmp_bin" 2>/dev/null; then
    :
  else
    cp -p "$raw_bin" "$tmp_bin"
  fi
  python3 -B "$ROOT/scripts/player_sources.py" mark "$tmp_bin" "$player_sources"
  python3 -B "$ROOT/scripts/release_env.py" host "$tmp_bin"
  mv -f "$tmp_bin" "$out_bin"
  chmod 755 "$out_bin"
  rm -f "$raw_bin.publish.lock" "$tmp_bin.publish.lock" "$out_bin.publish.lock"
  python3 -B - "$out_bin" "$stamp_file" "$cli_digest" "$profile_key" <<'PY'
import hashlib, json, os, sys
from pathlib import Path

out_bin = Path(sys.argv[1])
stamp_file = Path(sys.argv[2])
input_digest = sys.argv[3]
profile_key = sys.argv[4]
st = out_bin.stat()
payload = json.dumps({
    "inputDigest": input_digest,
    "profile": profile_key,
    "size": st.st_size,
    "mtimeNs": st.st_mtime_ns,
    "binarySha256": hashlib.sha256(out_bin.read_bytes()).hexdigest(),
}, indent=2, sort_keys=True) + "\n"
tmp = stamp_file.with_name(stamp_file.name + ".tmp")
tmp.write_text(payload, encoding="utf-8")
os.replace(tmp, stamp_file)
PY
}

# When BOTH CLI (`--slot pe`) and Wasm (`--slot wasm`) need rebuilding on POSIX with
# isolated slots (no explicit VENOM_DB/PE_WASM_DB/PE_LINK_GAME), run them concurrently
# via Blood's built-in jobserver (`BLOOD_JOBSERVER=1`).
if [ "$need_cli" -eq 1 ] && [ "$need_wasm" -eq 1 ] && [ "$is_win" -eq 0 ] \
   && [ -z "${VENOM_DB:-}" ] && [ -z "${PE_WASM_DB:-}" ] && [ -z "${PE_LINK_GAME:-}" ] \
   && [ "${PE_BUILD_PARALLEL:-1}" != "0" ]; then
  echo "==> [build] Running Pure-Venom CLI (--slot pe) and Wasm32 player (--slot wasm) concurrently..."
  export BLOOD_JOBSERVER="${BLOOD_JOBSERVER:-1}"
  wasm_rc=0
  cli_rc=0
  "$ROOT/scripts/wasm.sh" web &
  wasm_pid=$!
  # Testing the function with || disables errexit inside it. A failed compiler
  # or source-mark check must stop before the CLI and its stamp are published.
  build_cli_now &
  cli_pid=$!
  wait "$cli_pid" || cli_rc=$?
  wait "$wasm_pid" || wasm_rc=$?
  if [ "$cli_rc" -ne 0 ]; then exit "$cli_rc"; fi
  if [ "$wasm_rc" -ne 0 ]; then exit "$wasm_rc"; fi
else
  if [ "$need_cli" -eq 1 ]; then
    build_cli_now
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

# Lightweight daily cache size guard (<1 ms when already checked recently).
python3 -B "$ROOT/scripts/release_env.py" prune-cache --auto >/dev/null 2>&1 || true
