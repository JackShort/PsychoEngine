"""Exercise a live Compact atlas on the native graphics backend.

Run with python3 -B tests/e2e/desktop_lamp_atlas.py after building the player.
The first view needs high resolution faces. Gravity moves the point lights
out of view, then 120 consecutive low-demand frames permit a smaller atlas.
"""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from desktop_quality import PLAYER, ROOT, command


def falling_lamps(game):
    shutil.copytree(ROOT / "tests/fixtures/first-game", game)
    config = game / "game.json"
    info = json.loads(config.read_bytes())
    info["tickLimit"] = 4000
    info["play"]["physics"]["gravity"] = [0, -55, 0]
    config.write_text(json.dumps(info))
    scene = game / "scenes/main.scene.json"
    data = json.loads(scene.read_bytes())
    for i in range(24):
        name = f"lamp{i}"
        data["entities"].append(dict(id=name, name=name, tags=[], components=dict(
            Transform=dict(translation=[(i % 6) * 2 - 5, 1.2, 4 - i // 6 * 2.5],
                           rotation=[0, 0, 0, 1], scale=[1, 1, 1]),
            Light=dict(color="#ff9966", radius=6, lumens=3200, shadow="map"),
            Body=dict(kind="dynamic", mass=1, shape=dict(type="sphere", radius=.05),
                      mask=0, terrain=False))))
    scene.write_text(json.dumps(data))


def run(player, work):
    game = work / "game"
    falling_lamps(game)
    script = work / "script.json"
    steps = [command("graphics", shadows="medium", outerSunCascade="on")]
    checks = [("near", 2), ("hold", 64), ("far", 200)]
    for name, frames in checks:
        steps.extend([{"wait": {"frames": frames}}, {"inspect": name + ".json"}])
    script.write_text(json.dumps([*steps, {"exit": True}]))
    subprocess.run([str(player.resolve()), str(game), "--data", str(work / "data"),
                    "--size", "1280x800", "--profile", "compact", "--audio", "null",
                    "--script", str(script)], check=True, timeout=240, cwd=work)

    depths = {}
    for name, _ in checks:
        result = json.loads((work / (name + ".json")).read_bytes())
        assert not result["errors"], result["errors"]
        display = result["display"]
        assert display["quality"] == "compact" and display["graphics"]["shadows"] == "medium"
        graphics = result["metrics"]["graphics"]
        lights = graphics["localLights"]
        assert len(lights) == 24 and all(l["shadow"] == "map" for l in lights)
        if name == "far":
            assert all(l["position"][1] < -50 for l in lights), lights[0]
        sizes = {row["id"]: row["bytes"] for row in graphics["allocations"]}
        # Eight live composition slots. A standalone still takes all 144.
        assert sizes["local shadow pose"] == 8 * 77728, sizes["local shadow pose"]
        depths[name] = sizes["local shadow depth"]
    assert depths == {"near": 2048**2 * 4, "hold": 2048**2 * 4, "far": 512**2 * 4}, depths
    return depths


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--player", type=Path, default=PLAYER)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="desktop-lamps-") as path:
        print(json.dumps(run(args.player, Path(path).resolve())))
