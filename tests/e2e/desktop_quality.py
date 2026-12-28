"""Verify desktop quality commands, launch timing and the active simulation seed."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[2]
PLAYER = ROOT / "target/native" / ("psychoengine-player.exe" if os.name == "nt" else "psychoengine-player")


def command(name, **data):
    return {"command": {"kind": "platform", "name": name, "data": data}}


def run(player, project, work):
    work.mkdir(parents=True, exist_ok=True)
    script = work / "script.json"
    # No-op requests must let the script continue in the same presentation.
    # A real change must finish the rebuild before the next inspection.
    script.write_text(json.dumps([
        {"wait": {"frames": 6}},
        command("graphics", extendedLightGrid=True),
        {"inspect": "first.json"},
        command("quality", mode="compact", keepOverrides=True),
        {"inspect": "same.json"},
        command("quality", mode="compact"),
        {"inspect": "reset.json"},
        command("quality", mode="mobile"),
        {"inspect": "changed.json"},
        command("quality", mode="mobile"),
        {"inspect": "repeat.json"},
        command("restart", seed=0xF1234567),
        {"wait": {"frames": 2}},
        {"inspect": "restarted.json", "record": "replay.json"},
        {"exit": True},
    ]))
    subprocess.run([str(player.resolve()), str(project.resolve()), "--data", str(work / "data"),
                    "--size", "640x360", "--profile", "compact", "--audio", "null",
                    "--script", str(script)], check=True, timeout=240, cwd=work)

    def inspect(name, expected):
        data = json.loads((work / f"{name}.json").read_bytes())
        display = data["display"]
        assert display["quality"] == display["profile"] == expected, (name, display)
        if name in ("first", "same"):
            assert display["graphics"]["extendedLightGrid"] == "on", display
        elif name == "reset":
            assert not display["graphics"]["customized"], display
        return data["metrics"]["frames"]

    first = inspect("first", "compact")
    assert first == inspect("same", "compact") == inspect("reset", "compact")
    changed = inspect("changed", "mobile")
    assert changed > first and changed == inspect("repeat", "mobile")
    launch = json.loads((work / "first.json").read_bytes())["startup"]["launch"]
    stages = launch["stagesMs"]
    assert set(stages) == {"files", "world", "window", "device", "scene", "pipelines", "firstFrame"}
    assert all(ms >= 0 for ms in stages.values()) and launch["firstFrameMs"] > 0
    assert abs(sum(stages.values()) - launch["firstFrameMs"]) < 0.01
    restarted = json.loads((work / "restarted.json").read_bytes())
    replay = json.loads((work / "replay.json").read_bytes())
    assert restarted["startup"]["launch"] == launch
    assert restarted["hud"]["seed"] == replay["recording"]["seed"] == 0xF1234567
    return dict(compact=first, mobile=changed)


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--player", type=Path, default=Path(os.environ.get("DESKTOP_PLAYER", PLAYER)))
    ap.add_argument("--project", type=Path, default=ROOT / "tests/fixtures/first-game")
    ap.add_argument("--out", type=Path, help="Keep the script, settings and inspections in a new directory")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix="desktop-quality-") as folder:
        print(json.dumps(run(args.player, args.project, (args.out or Path(folder)).resolve())))
