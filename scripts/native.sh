#!/bin/sh
# Build the Venom desktop player (`targets/player-desktop` -> `target/native/psychoengine-player`).
# Locked platform matrix: macos-arm64, linux-x64 (glibc), linux-arm64 (glibc), windows-x64, wasm32.
set -eu
cd "$(dirname "$0")/.."
python3 -B scripts/native_libraries.py
scripts/wgpu.sh
exec scripts/with-env python3 -B scripts/native_player.py "$@"
