"""Build desktop and web players with an external plugin and compare their gameplay digests.

    scripts/with-env python3 -B tests/e2e/custom_player.py [--engine PATH] [--out DIR]
        [--stock-player PATH] [--stock-web PATH]

The plugin is tests/fixtures/stand-in-units, linked from a copy outside of the engine's folders. The
headless checks need Node, the pinned Venom compiler and stock desktop and web builds.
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


def test(engine, folder, stock_player, stock_web):
    assert stock_player.is_file(), f"stock desktop player is missing: {stock_player}"
    assert stock_web.is_file(), f"stock Wasm player is missing: {stock_web}"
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

    # It steps the project headlessly with its linked plugin, and reports usage with no args.
    headless = run(player, "--headless", game, "--ticks", "5")
    assert headless.returncode == 0, headless.stdout + headless.stderr
    played = json.loads(headless.stdout)
    assert played["tick"] == 5 and played["nativeStates"] == {PLUGIN: "AQAAAA=="}, played
    route = run(player, "--route", game, game / "routes/t2.json")
    assert route.returncode == 0, route.stdout + route.stderr
    assert json.loads(route.stdout)["tick"] == 2
    usage = run(player)
    assert usage.returncode == 2 and "Usage:" in usage.stderr, usage
    web = folder / "web"
    built_web = run(engine, "build", "--custom", game, "--target", "web", "--plugins", "ocean",
                    "--add-plugin", f"{PLUGIN}={plugin}", "--output", web, "--release", "--compile")
    assert built_web.returncode == 0, built_web.stdout + built_web.stderr
    web_receipt = json.loads(built_web.stdout)
    assert web_receipt["hostImports"] == 0 and web_receipt["inWorld"] == ["pe-ocean", PLUGIN], web_receipt
    # Compare all four runtimes on the unmodified project, where no external plugin is enabled.
    plain = root / "tests/fixtures/first-game"
    at_five = folder / "five.json"
    at_five.write_text(json.dumps({"id": "five", "ticks": 5, "seat": 0, "commands": []}), encoding="utf-8")
    for label, binary in (("stock", stock_player), ("custom", player)):
        report = folder / f"{label}-route.json"
        routed = run(binary, plain, "--route", at_five, "--report", report, "--data", folder / label)
        assert routed.returncode == 0, (label, routed.stdout, routed.stderr)
        result = json.loads(report.read_text(encoding="utf-8"))
        assert result["verdict"] == "pass" and result["restored"] and result["tick"] == 5, result
        assert all(step["match"] for step in result["checkpoints"]), result
        if label == "stock":
            stock = result
        else:
            for key in ("recording", "digest", "tick", "receipts", "checkpoints"):
                assert stock[key] == result[key], (key, stock[key], result[key])
    checked = run("node", Path(__file__).resolve().with_name("custom_web_player.mjs"), web / "player.wasm",
                  game, played["digest"], stock_web, stock["digest"])
    assert checked.returncode == 0, checked.stdout + checked.stderr
    return {"linked": [PLUGIN], "bytes": player.stat().st_size, "web": json.loads(checked.stdout)}


if __name__ == "__main__":
    flags = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    flags.add_argument("--engine", type=Path, default=root / "target/release/engine")
    flags.add_argument("--out", type=Path)
    flags.add_argument("--stock-player", type=Path, default=Path(os.environ.get("PSYCHOENGINE_PLAYER_BIN",
                       root / "target/native/authoring/psychoengine-player")))
    flags.add_argument("--stock-web", type=Path, default=root / "target/client/player_bg.wasm")
    options = flags.parse_args()
    with workplace(options.out, "custom-player-") as place:
        try:
            result = test(program_file(options.engine.resolve()), place,
                          program_file(options.stock_player.resolve()), options.stock_web.resolve())
        except Exception:
            print(f"Custom player parity failed in {place}. Engine {options.engine}, "
                  f"VENOM_BIN={os.environ.get('VENOM_BIN') or shutil.which('venom')}, "
                  f"wasm-ld={shutil.which('wasm-ld')}, node={shutil.which('node')}", file=sys.stderr)
            raise
        print(json.dumps(result, indent=2))
