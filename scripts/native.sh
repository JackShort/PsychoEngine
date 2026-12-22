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
scripts/with-env python3 -B scripts/native_notices.py --output "$out/NATIVE-THIRD-PARTY-NOTICES.txt"
wc -c "$out/$name"
