#!/bin/sh
# Build the desktop player that export.native packs beside a game.
# The result is for the platform this runs on.
set -eu
cd "$(dirname "$0")/.."
out=target/native
scripts/with-env python3 -B scripts/release_env.py cargo build --locked --release -p desktop
mkdir -p "$out"
name=psychoengine-player
if [ -f "target/release/$name.exe" ]; then name="$name.exe"; fi
cp "target/release/$name" "$out/$name"
notices="$out/NATIVE-THIRD-PARTY-NOTICES.txt"
scripts/with-env python3 -B scripts/native_notices.py --output "$notices"
case "$name" in
  *.exe)
    # Direct3D 12 compiles its shaders with Microsoft's DXC, when it has it.
    case "$(uname -m)" in arm64|aarch64) arch=arm64 ;; *) arch=x64 ;; esac
    scripts/with-env python3 -B scripts/shader_compiler.py --output "$out" --arch "$arch" --notices "$notices" ;;
esac
wc -c "$out/$name"
