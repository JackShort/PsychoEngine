#!/usr/bin/env bash
# Builds 100% Pure-Venom freestanding `wasm32-unknown-unknown` cdylib (`player_web.wasm`)
# uniting the FULL Wave 3A/3B Stock Player (`art` + `world` + `interface` + full `render` +
# ALL 15 runtime/visual/network Tier 1 plugins) — ZERO `allow_ffi`, ZERO `ffi/*`, ZERO
# author-only plugins, ZERO Rust staticlibs, ZERO host imports (`--opt z --fp-strict`).
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$DIR/../.." && pwd)"
OUT_WASM="${1:-$DIR/player_web.wasm}"
VENOM_BIN="${VENOM_BIN:-$HOME/.blood/toolchains/venom-v16/venom}"
export BLOOD_STD_STORE="${BLOOD_STD_STORE:-$HOME/.blood/toolchains/venom-v16/std-store}"
DB_DIR="${PE_WASM_DB:-$ROOT/target/venom-db-wasm}"

WASM_LD_DIR=""
if command -v wasm-ld >/dev/null 2>&1; then
    WASM_LD_DIR="$(dirname "$(command -v wasm-ld)")"
elif [ -x "/opt/homebrew/opt/lld@22/bin/wasm-ld" ]; then
    WASM_LD_DIR="/opt/homebrew/opt/lld@22/bin"
elif [ -x "/opt/homebrew/opt/lld/bin/wasm-ld" ]; then
    WASM_LD_DIR="/opt/homebrew/opt/lld/bin"
elif [ -x "/usr/local/opt/lld/bin/wasm-ld" ]; then
    WASM_LD_DIR="/usr/local/opt/lld/bin"
fi
if [ -z "$WASM_LD_DIR" ] || [ ! -x "$WASM_LD_DIR/wasm-ld" ]; then
    echo "error: wasm-ld not found (install lld via Homebrew/LLVM or add wasm-ld to PATH)" >&2
    exit 1
fi
export PATH="$WASM_LD_DIR:$PATH"

STAGE="$(mktemp -d /tmp/pe-player-web-build.XXXXXX)"
trap 'rm -rf "$STAGE"' EXIT

mkdir -p "$STAGE/packages" "$STAGE/plugins" "$STAGE/targets"
cat > "$STAGE/workspace.blood" <<'EOF'
Workspace {
    members: ["pkg/*", "packages/*", "plugins/*", "targets/*"]
}
EOF
cp -R "$ROOT/pkg" "$STAGE/pkg"
for p in pe-math pe-codec pe-gpu-abi pe-play pe-plugin pe-walk test-plugin unwrap art world sound interface render pe-stage; do
    cp -R "$ROOT/packages/$p" "$STAGE/packages/$p"
done
for pl in ocean atmosphere vfx cloth fluids vegetation audio character-animation vehicles destruction crowds navigation npc ui network; do
    cp -R "$ROOT/plugins/$pl" "$STAGE/plugins/$pl"
done
cp -R "$DIR" "$STAGE/targets/player-web"

echo "==> Building 100% pure-Venom FULL 15-plugin freestanding player_web.wasm (--opt z --fp-strict)..."
(
    cd "$STAGE"
    "$VENOM_BIN" build player-web \
        --emit cdylib \
        --target wasm32-unknown-unknown \
        --wasm-stack-size 4194304 \
        --opt z \
        --fp-strict \
        --db "$DB_DIR" \
        -o "$OUT_WASM"
)
ls -lh "$OUT_WASM"
