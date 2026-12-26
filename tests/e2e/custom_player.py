"""Build a desktop player with a plugin that is no part of the engine, and let it start that plugin.

    python3 -B tests/e2e/custom_player.py [--engine PATH] [--out DIR]

The plugin is tests/fixtures/stand-in-units, linked from a copy outside of the engine's folders. The
player opens no window yet, so this asks for `--about` and `--check PROJECT`. It needs the compiler.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import program_file, root, workplace

PLUGIN = "stand-in-units"


def run(program, *args):
    env = {**os.environ, "ENGINE_HOME": str(root)}
    return subprocess.run([str(program), *map(str, args)], cwd=root, env=env, capture_output=True, text=True, encoding="utf-8")


def project(folder, configs):
    """The first game, whose falling box counts as a unit, with these settings of plugins."""
    shutil.copytree(root / "tests/fixtures/first-game", folder)
    path = folder / "game.json"
    game = json.loads(path.read_text(encoding="utf-8"))
    game["pluginConfigs"] = configs
    path.write_text(json.dumps(game), encoding="utf-8")
    return folder


def test(engine, folder):
    settings = {"prefix": "crate", "speed": 2}
    game = project(folder / "game", {PLUGIN: settings})
    plugin = folder / "plugins" / PLUGIN
    shutil.copytree(root / "tests/fixtures" / PLUGIN, plugin)

    out = folder / "player"
    built = run(engine, "build", "--custom", game, "--target", "desktop", "--add-plugin", f"{PLUGIN}={plugin}",
                "--output", out, "--release", "--compile")
    assert built.returncode == 0, built.stdout + built.stderr
    receipt = json.loads(built.stdout)
    assert receipt["compiled"] and receipt["inWorld"] == [PLUGIN] and receipt["unknownPlugins"] == [], receipt

    player = program_file(out / "player")
    about = run(player, "--about")
    assert about.returncode == 0 and json.loads(about.stdout)["linked"] == [PLUGIN], about

    started = run(player, "--check", game)
    assert started.returncode == 0, started.stderr
    # Four bytes: the plugin has started and moved nothing
    assert json.loads(started.stdout) == {"nativeStates": {PLUGIN: "AAAAAA=="}}, started.stdout

    wrong = run(player, "--check", project(folder / "wrong", {PLUGIN: {"prefix": "crate"}}))
    assert wrong.returncode == 1 and wrong.stderr.startswith(f"game.pluginConfigs.{PLUGIN}: "), wrong
    missing = run(player, "--check", project(folder / "missing", {PLUGIN: settings, "crowdz": {}}))
    assert missing.returncode == 1 and missing.stderr.startswith("game.pluginConfigs.crowdz: "), missing

    # It cannot play, and says so
    window = run(player)
    assert window.returncode == 2 and "no window" in window.stderr, window
    return {"linked": [PLUGIN], "bytes": player.stat().st_size}


if __name__ == "__main__":
    flags = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    flags.add_argument("--engine", type=Path, default=root / "target/release/engine")
    flags.add_argument("--out", type=Path)
    options = flags.parse_args()
    with workplace(options.out, "custom-player-") as place:
        print(json.dumps(test(program_file(options.engine.resolve()), place), indent=2))
