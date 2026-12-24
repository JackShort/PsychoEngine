#!/bin/sh
# Build the desktop player that export.native packs beside a game.
# The result is for the platform this runs on. On a Mac,
# --target windows-x64 builds the player for Windows.
# It also builds the authoring player, which traces pictures and films and
# never ships, in target/native/authoring. --game-only leaves that out.
set -eu
cd "$(dirname "$0")/.."
exec scripts/with-env python3 -B scripts/native_player.py "$@"
