#!/usr/bin/env python3
"""Build the players that some tests need, if they are missing or were built from other sources.

  ready_players.py native web    build what is not up to date, and nothing if all is

scripts/check.sh --changed runs this only if it picked a test that scripts/player_tests.txt names.
Looking takes under a second. The builds are those of scripts/native.sh and scripts/wasm.sh.
"""
import json
import os
from pathlib import Path
import subprocess
import sys

sys.dont_write_bytecode = True
import native_player
import player_sources
import wasm_stage

ROOT = Path(__file__).resolve().parents[1]
COMMANDS = {"native": ["scripts/native.sh"], "web": ["scripts/wasm.sh", "web"]}
# These would build another player, or put it where the tests do not look.
OTHER_PLAYER = ("PE_LINK_GAME", "PE_PLAYER_OUT", "PE_CLIENT_OUT")


def native_ready(root=ROOT):
    """Whether both desktop players are there and their receipt names the sources of this checkout.

    native_player.py removes the receipt before it builds and writes it last."""
    out = root / "target/native"
    name = native_player.NAME + (".exe" if sys.platform == "win32" else "")
    if not ((out / name).is_file() and (out / "authoring" / name).is_file()):
        return False
    try:
        receipt = json.loads((out / native_player.RECEIPT).read_bytes())
    except (OSError, ValueError):
        return False
    if receipt.get("linkedGame") or receipt.get("compilerPinSha256") != native_player._compiler_pin_digest(root):
        return False
    source = player_sources.digest(root)
    if receipt.get("sourceSha256") != source:
        return False
    worker = player_sources.digest(root, "author-worker")
    return receipt.get("authoringSourceSha256") == native_player.sha(f"{source}\n{worker}\n".encode())


def web_ready(root=ROOT):
    """Whether the browser player and the files beside it belong to this checkout."""
    threaded = os.environ.get("PE_WEB_THREADS") == "1"
    out = root / ("target/client-threaded" if threaded else "target/client")
    player = out / "player_bg.wasm"
    try:
        if player.stat().st_mtime_ns < (root / "scripts/venom.pin").stat().st_mtime_ns:
            return False
        return (
            (out / "transfer.wasm").is_file()
            and (out / "video.mjs").read_bytes() == (root / "web/video.mjs").read_bytes()
            and (out / "player.js").read_bytes() == wasm_stage.player_adapter(root, player, threaded)
            and player_sources.compare(player, root) == "same"
        )
    except (OSError, ValueError, IndexError):
        return False


READY = {"native": native_ready, "web": web_ready}


def chosen_elsewhere(kind):
    """The caller named the desktop player that the tests start."""
    return kind == "native" and any(os.environ.get(v) for v in ("PSYCHOENGINE_PLAYER_BIN", "ENGINE_NATIVE_PLAYER"))


def build(kinds):
    """Run the build scripts, side by side as scripts/build.sh does, and return those that failed."""
    env = {k: v for k, v in os.environ.items() if k not in OTHER_PLAYER}
    # Two compilers can't share one store that the caller named.
    apart = os.name != "nt" and not env.get("VENOM_DB") and not env.get("PE_WASM_DB")
    if apart and len(kinds) > 1:
        env.setdefault("BLOOD_JOBSERVER", "1")
    running, failed = [], []
    for kind in kinds:
        command = COMMANDS[kind]
        print(f"==> [players] The {kind} player is missing or outdated, and a picked test needs it: ./{' '.join(command)}", flush=True)
        job = subprocess.Popen(["sh", *command], cwd=ROOT, env=env, stdout=sys.stderr)
        running.append((kind, job))
        if not apart:
            job.wait()
    for kind, job in running:
        if job.wait() != 0:
            failed.append(kind)
    return failed


def main(kinds):
    if not kinds or any(kind not in COMMANDS for kind in kinds):
        sys.exit(__doc__)
    kinds = [kind for kind in COMMANDS if kind in kinds and not chosen_elsewhere(kind)]
    failed = build([kind for kind in kinds if not READY[kind]()])
    if failed:
        sys.exit(f"error: the build of these players failed: {', '.join(failed)}. Tests that need them can't be trusted")


if __name__ == "__main__":
    main(sys.argv[1:])
