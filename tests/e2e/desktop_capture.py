"""ER-197. Drive the native player through exported camera capture and interruption."""
from argparse import ArgumentParser
import json
from pathlib import Path
import subprocess

from cursor_capture import Client, ROOT, project, workplace


def play(player, content, folder, name, x, interruption):
    run_dir = folder / name
    run_dir.mkdir(parents=True)
    script = run_dir / "actions.json"
    steps = [
        {"wait": {"phase": "menu", "node": "start"}, "within": 60},
        {"press": "start"},
        {"wait": {"phase": "playing", "tick": 3}, "within": 60},
        {"wait": {"frames": 2}},
        {"pointer": "pointerdown", "button": 2, "x": x, "y": 200},
        {"key": "KeyW"}, {"key": "ShiftLeft"},
        {"motion": [40, -12]}, {"wait": {"frames": 5}},
        {"inspect": "held.json"},
        # Hidden windows stop presenting. Wait for elapsed time in that case.
        interruption, {"wait": {"ms": 70} if interruption.get("visible") is False else {"frames": 2}},
        {"inspect": "lost.json"},
        {"focus": True, "visible": True},
        {"wait": {"frames": 5}}, {"inspect": "back.json"},
        {"pointer": "pointerup", "button": 2, "x": x, "y": 200},
        {"wait": {"frames": 3}}, {"inspect": "late.json"},
        {"exit": True},
    ]
    script.write_text(json.dumps(steps))
    run = subprocess.run([player.resolve(), content.resolve(), "--size", "720x400",
                          "--audio", "null", "--data", run_dir/"data", "--script", script],
                         cwd=run_dir, capture_output=True, text=True, timeout=180)
    assert run.returncode == 0, (name, run.returncode, run.stderr[-1000:], run.stdout[-400:])
    records = [json.loads((run_dir / (key + ".json")).read_text())
               for key in ("held", "lost", "back", "late")]
    for frame in records:
        print(name, frame["phase"], frame["tick"], frame["input"]["cursor"], frame["input"]["levels"])
    return records


def verify(player, content, folder):
    for name, x, step in [("cancel", 120, {"focus": False}),
                          ("normal", 360, {"focus": False}),
                          ("always", 600, {"focus": False}),
                          ("escape", 120, {"tap": "Escape"}),
                          ("hidden", 120, {"visible": False})]:
        held, lost, back, late = play(player, content, folder, name, x, step)
        cursor = held["input"]["cursor"]
        assert held["phase"] == "playing" and cursor["locked"] and cursor["simulated"], (name, cursor)
        assert held["input"]["levels"]["moveY"] == 1 and held["input"]["levels"]["fast"] == 1
        for row in [lost, back, late]:
            actual = row["input"]["cursor"]
            assert row["phase"] == ("playing" if name == "cancel" else "paused"), (name, row["phase"])
            assert not actual["locked"] and actual["actual"] == "visible", (name, actual)
            assert actual["attempts"] == cursor["attempts"], (name, actual)
            assert not any(row["input"]["levels"].values()), (name, row["input"]["levels"])
        if name == "cancel":
            assert late["tick"] > lost["tick"] > held["tick"]
            assert late["input"]["cursor"]["mode"] == "visible"
        else:
            assert lost["tick"] == late["tick"]


def main():
    parser = ArgumentParser()
    parser.add_argument("--engine", type=Path, default=ROOT/"target/release/engine")
    parser.add_argument("--player", type=Path, default=ROOT/"target/native/psychoengine-player")
    parser.add_argument("--content", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "desktop-capture") as work:
        content = args.content
        if content is None:
            client = Client(args.engine.resolve(), work / "sessions")
            client.env["ENGINE_RESIDENT"] = "0"
            content = project(client, work)
        verify(args.player, content, work)


if __name__ == "__main__":
    main()
