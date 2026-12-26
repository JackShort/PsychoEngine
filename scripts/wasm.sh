#!/bin/sh
# Build the 100% Pure-Venom freestanding wasm32 WebGPU player (0 host imports, zero wasm-bindgen).
set -eu

ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
cd "$ROOT"

if [ "${_PE_WITH_ENV:-0}" != "1" ]; then
  exec "$ROOT/scripts/with-env" "$0" "$@"
fi

mode="${1:-web}"
case "$mode" in
  -h|--help)
    cat <<'EOF'
Usage: ./scripts/wasm.sh [web|release|dev] [--verification]

Build the freestanding 0-import Pure-Venom wasm32 WebGPU player (`targets/player-web`)
and install `target/client/player_bg.wasm` + `target/client/player.js`.
EOF
    exit 0
    ;;
  web)
    opt_flag="--opt z --pkg-opt world=3,art=3,render=3,pe-math=3,pe-ocean=3 --lto thin"
    sym_flag=""
    expect_zero_names=1
    ;;
  release)
    opt_flag="--opt 3 --lto thin"
    sym_flag=""
    expect_zero_names=1
    ;;
  dev)
    opt_flag="--opt 0"
    sym_flag="--symbols"
    expect_zero_names=0
    ;;
  *)
    echo "Usage: scripts/wasm.sh [web|release|dev] [--verification]" >&2
    exit 2
    ;;
esac

out="$ROOT/target/client"
if [ "${2:-}" = "--verification" ]; then
  out="$ROOT/target/verification"
  sym_flag="--symbols"
  expect_zero_names=0
elif [ -n "${2:-}" ]; then
  echo "Unknown option: $2 (expected --verification)" >&2
  exit 2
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

DB_DIR="${PE_WASM_DB:-$ROOT/target/venom-db-wasm}"
mkdir -p "$out" "$DB_DIR"

# Stage strictly the 100% pure-Venom subset (pkg + 10 core packages + 15 runtime plugins +
# targets/player-web) so ZERO native FFI, ZERO engine, and ZERO author-only plugins ever enter wasm32.
STAGE=$(mktemp -d "${TMPDIR:-/tmp}/pe-player-web-stage.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT INT TERM

mkdir -p "$STAGE/packages" "$STAGE/plugins" "$STAGE/targets"
cat > "$STAGE/workspace.blood" <<'EOF'
Workspace {
    members: ["pkg/*", "packages/*", "plugins/*", "targets/*"]
}
EOF
cp -R "$ROOT/pkg" "$STAGE/pkg"
for p in pe-math pe-codec pe-gpu-abi pe-play pe-plugin pe-walk test-plugin unwrap art world interface render; do
  cp -R "$ROOT/packages/$p" "$STAGE/packages/$p"
done
for pl in ocean atmosphere vfx cloth fluids vegetation audio character-animation vehicles destruction crowds navigation npc ui network; do
  cp -R "$ROOT/plugins/$pl" "$STAGE/plugins/$pl"
done
cp -R "$ROOT/targets/player-web" "$STAGE/targets/player-web"

tmp_wasm="$out/player_bg.wasm.new"
rm -f "$tmp_wasm"

echo "==> [wasm:$mode] Building freestanding Pure-Venom player-web.wasm (--target wasm32-unknown-unknown --emit cdylib $opt_flag --fp-strict)..."
(
  cd "$STAGE"
  # shellcheck disable=SC2086
  "$VENOM_BIN" build player-web \
    --emit cdylib \
    --target wasm32-unknown-unknown \
    $opt_flag \
    $sym_flag \
    --fp-strict \
    --db "$DB_DIR" \
    -o "$tmp_wasm"
)

python3 -B "$ROOT/scripts/release_env.py" game "$tmp_wasm"
mv -f "$tmp_wasm" "$out/player_bg.wasm"
cp "$ROOT/web/player.mjs" "$out/player.js"

# Verify 0 host imports, 0 name sections (for web/release), and print raw + brotli-11 sizes.
node - "$out/player_bg.wasm" "$expect_zero_names" <<'EOF'
const fs = require('node:fs');
const zlib = require('node:zlib');
const wasmPath = process.argv[2];
const expectZeroNames = process.argv[3] === '1';

const raw = fs.readFileSync(wasmPath);
const mod = new WebAssembly.Module(raw);
const imports = WebAssembly.Module.imports(mod);
const nameSections = WebAssembly.Module.customSections(mod, 'name');

if (imports.length !== 0) {
  console.error(`ERROR: expected 0 host imports in ${wasmPath}, got ${imports.length}:`, imports.slice(0, 8));
  process.exit(1);
}
if (expectZeroNames && nameSections.length !== 0) {
  console.error(`ERROR: expected 0 custom 'name' sections in ${wasmPath}, got ${nameSections.length}`);
  process.exit(1);
}

const br = zlib.brotliCompressSync(raw, {
  params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 11 },
});
const fmt = (n) => `${n} B (${(n / 1024).toFixed(2)} KiB / ${(n / 1048576).toFixed(2)} MiB)`;
console.log(`wasm_ok path=${wasmPath} imports=${imports.length} name_sections=${nameSections.length}`);
console.log(`wasm_raw=${fmt(raw.length)}`);
console.log(`wasm_brotli11=${fmt(br.length)}`);
EOF
