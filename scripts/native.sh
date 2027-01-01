#!/bin/sh
# Build the Venom desktop player (`targets/player-desktop` -> `target/native/psychoengine-player`).
# Locked platform matrix: macos-arm64, linux-x64 (glibc), linux-arm64 (glibc), windows-x64, wasm32.
set -eu
ROOT=$(CDPATH='' cd -P -- "$(dirname -- "$0")/.." && pwd)
if [ "${_PE_WITH_ENV:-0}" != "1" ]; then
  exec "$ROOT/scripts/with-env" "$0" "$@"
fi
cd "$ROOT"
# A player with an older copy of the shaders would draw the old picture without a word.
for texts in shader_texts cloud_text particle_shader_texts; do python3 -B "scripts/$texts.py" --check; done
python3 -B scripts/native_libraries.py
scripts/wgpu.sh
exec python3 -B scripts/native_player.py "$@"
