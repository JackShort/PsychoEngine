#!/bin/sh
# Build the Venom wasm32 WebGPU player. The optional threaded build imports only shared memory.
set -eu

ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

if [ "${_PE_WITH_ENV:-0}" != "1" ]; then
  exec "$ROOT/scripts/with-env" "$0" "$@"
fi

mode="web"
if [ "$#" -gt 0 ]; then
  case "$1" in
    -h|--help)
      cat <<'EOF'
Usage: ./scripts/wasm.sh [web|release|dev] [--no-lto] [--verification]

Build the freestanding 0-import Pure-Venom wasm32 WebGPU player (`targets/player-web`)
and install player_bg.wasm, player.js and the standalone transfer.wasm in target/client.
Fast local iteration:
  - `./scripts/wasm.sh web --no-lto` (or `PE_WASM_NO_LTO=1`): skips ThinLTO (`--lto off`)
  - `./scripts/wasm.sh dev`: fast unthreaded `-O0` build using in-process `libLLVM` (~2x faster than clang)
Set `PE_WEB_THREADS=1` to package the opt-in threaded client separately into
`target/client-threaded/` with a shared env.memory import. This preserves the default `target/client/` release seed.
Set `PE_LINK_GAME` to link a game in packages, and `PE_CLIENT_OUT` for another folder than `target/client`.
`pe export` does both for such a game by itself and keeps its player in `target/games/<game>/`.
EOF
      exit 0
      ;;
    --*) ;;
    *)
      mode="$1"
      shift
      ;;
  esac
fi

out="${PE_CLIENT_OUT:-$ROOT/target/client}"
no_lto="${PE_WASM_NO_LTO:-0}"
verification=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    -h|--help)
      exec "$0" --help
      ;;
    --verification)
      verification=1
      ;;
    --no-lto)
      no_lto=1
      ;;
    *)
      echo "Unknown option: $1 (expected --no-lto or --verification)" >&2
      exit 2
      ;;
  esac
  shift
done

lto_mode="thin"
if [ "$no_lto" = "1" ]; then
  lto_mode="off"
fi

case "$mode" in
  web)
    opt_flag="--opt z --pkg-opt world=3,art=3,render=3,pe-math=3,pe-sdf=3,pe-ocean=3,pe-ocean-render=3,sound=3,pe-audio=3,pe-codec=3,pe-gpu-abi=3 --lto $lto_mode"
    sym_flag="--strip-blame"
    expect_zero_names=1
    ;;
  release)
    opt_flag="--opt 3 --lto $lto_mode"
    sym_flag="--strip-blame"
    expect_zero_names=1
    ;;
  dev)
    opt_flag="--dev"
    sym_flag="--symbols"
    expect_zero_names=0
    ;;
  *)
    echo "Usage: scripts/wasm.sh [web|release|dev] [--no-lto] [--verification]" >&2
    exit 2
    ;;
esac

if [ "$verification" = "1" ]; then
  out="$ROOT/target/verification"
  sym_flag="--symbols"
  expect_zero_names=0
fi

# Keep the regular player and its release seed intact when packaging the opt-in
# threaded web player variant separately (ER-113). Zero Cargo or wasm-bindgen.
threaded=0
if [ "${PE_WEB_THREADS:-}" = 1 ]; then
  threaded=1
  out="$out-threaded"
fi

if [ ! -x "$VENOM_BIN" ]; then
  echo "error: Venom compiler not found at VENOM_BIN=$VENOM_BIN" >&2
  exit 1
fi
if [ ! -d "$BLOOD_STD_STORE" ]; then
  echo "error: Venom std-store not found at BLOOD_STD_STORE=$BLOOD_STD_STORE" >&2
  exit 1
fi
if ! command -v wasm-ld >/dev/null 2>&1; then
  echo "error: wasm-ld not found on PATH (install Homebrew lld, e.g. brew install lld@22)" >&2
  exit 1
fi

# Never leak a host BLOOD_CPU (e.g. native / x86-64 / apple-m3) into wasm32 builds.
unset BLOOD_CPU

# For unthreaded Wasm dev builds, in-process libLLVM avoids hundreds of clang child spawns
# (~4-5x faster than clang on macOS). Threaded builds stay on clang via wasm_threads.py.
if [ "$mode" = "dev" ] && [ "$threaded" = 0 ] && [ -n "${BLOOD_LIBLLVM:-}" ] && [ -z "${BLOOD_CC:-}" ]; then
  export BLOOD_DEV_CC="${BLOOD_DEV_CC:-libllvm}"
fi

if [ -n "${PE_WASM_DB:-}" ]; then
  DB_DIR="$PE_WASM_DB"
  slot_args=""
else
  if [ "$threaded" = 1 ]; then
    DB_DIR="$BLOOD_CACHE_DIR"
    slot_args="--slot wasm-threaded"
  else
    DB_DIR="$BLOOD_CACHE_DIR/wasm-state"
    slot_args="--slot wasm"
  fi
fi

direct_flag=""
if [ -z "${PE_LINK_GAME:-}" ]; then
  direct_flag="--direct"
fi

echo "==> [wasm:$mode] Building freestanding Pure-Venom player-web.wasm (--target wasm32-unknown-unknown --emit cdylib $opt_flag --fp-strict)..."
# shellcheck disable=SC2086
exec python3 -B "$ROOT/scripts/wasm_stage.py" $direct_flag $slot_args "$DB_DIR" "$out" "$threaded" "$expect_zero_names" \
  "$VENOM_BIN" build player-web --emit cdylib --target wasm32-unknown-unknown \
  --wasm-stack-size 4194304 $opt_flag $sym_flag --fp-strict <<'EOF'
const fs = require('node:fs');
const zlib = require('node:zlib');
const wasmPath = process.argv[2];
const expectZeroNames = process.argv[3] === '1';

const raw = fs.readFileSync(Number(process.argv[4]));
const mod = new WebAssembly.Module(raw);
const imports = WebAssembly.Module.imports(mod);
const nameSections = WebAssembly.Module.customSections(mod, 'name');

const threaded = process.env.PE_WEB_THREADS === '1';
const valid = threaded
  ? imports.length === 1 && imports[0].module === 'env' && imports[0].name === 'memory' && imports[0].kind === 'memory'
  : imports.length === 0;
if (!valid) {
  console.error(`ERROR: expected ${threaded ? 'only shared env.memory' : '0 host imports'} in ${wasmPath}, got ${imports.length}:`, imports.slice(0, 8));
  process.exit(1);
}
if (expectZeroNames && nameSections.length !== 0) {
  console.error(`ERROR: expected 0 custom 'name' sections in ${wasmPath}, got ${nameSections.length}`);
  process.exit(1);
}

const fmt = (n) => `${n} B (${(n / 1024).toFixed(2)} KiB / ${(n / 1048576).toFixed(2)} MiB)`;
console.log(`wasm_ok path=${wasmPath} imports=${imports.length} name_sections=${nameSections.length}`);
console.log(`wasm_raw=${fmt(raw.length)}`);
if (process.env.PE_WASM_MEASURE_BROTLI === '1') {
  const br = zlib.brotliCompressSync(raw, {
    params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 11 },
  });
  console.log(`wasm_brotli11=${fmt(br.length)}`);
}
EOF
