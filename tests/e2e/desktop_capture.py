"""ER-197. Drive the native player through exported camera capture and interruption."""
from argparse import ArgumentParser
import json
from pathlib import Path
import subprocess

from cursor_capture import Client, ROOT, project, workplace


def trace(player, content, folder, name, actions):
    run_dir = folder / name
    run_dir.mkdir(parents=True)
    script = run_dir / "actions.json"
    steps = [
        {"wait": {"phase": "menu", "node": "start"}, "within": 60},
        {"press": "start"},
        {"wait": {"phase": "playing", "tick": 3}, "within": 60},
        {"wait": {"frames": 2}},
        *actions,
        {"exit": True},
    ]
    script.write_text(json.dumps(steps))
    run = subprocess.run([player.resolve(), content.resolve(), "--size", "720x400",
                          "--audio", "null", "--data", run_dir/"data", "--script", script],
                         cwd=run_dir, capture_output=True, text=True, timeout=180)
    assert run.returncode == 0, (name, run.returncode, run.stderr[-1000:], run.stdout[-400:])
    records = [json.loads((run_dir / step["inspect"]).read_text())
               for step in actions if "inspect" in step]
    for frame in records:
        print(name, frame["phase"], frame["tick"], frame["input"]["cursor"], frame["input"]["levels"])
    return records


def play(player, content, folder, name, x, interruption):
    return trace(player, content, folder, name, [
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
    ])


def handoff(player, content, folder):
    # Ordinary wheel, temporary right-button look, then a physical Shift
    # handoff. Releasing the mouse must leave the held keyboard levels alone.
    rows = trace(player, content, folder, "handoff", [
        {"wheel": -100, "x": 120, "y": 200},
        {"wait": {"frames": 4}}, {"inspect": "single.json"},
        {"pointer": "pointerdown", "button": 2, "x": 120, "y": 200},
        {"wait": {"frames": 3}}, {"key": "KeyW"}, {"key": "ShiftLeft"},
        {"motion": [40, -12]}, {"wheel": 100, "x": 120, "y": 200},
        {"wait": {"frames": 5}}, {"inspect": "held.json"},
        {"key": "ShiftRight"}, {"key": "ShiftLeft", "down": False},
        {"wait": {"frames": 3}}, {"inspect": "switch.json"},
        {"pointer": "pointerup", "button": 2, "x": 160, "y": 188},
        {"wait": {"frames": 3}}, {"inspect": "up.json"},
    ])
    expected = [
        (False, {}, "Wheel -100"),
        (True, {"fast": 1, "moveY": 1}, "Wheel 100"),
        (True, {"slow": 1, "moveY": 1}, "Wheel 100"),
        (False, {"slow": 1, "moveY": 1}, "Wheel 100"),
    ]
    assert len(rows) == len(expected)
    for row, (locked, levels, wheel) in zip(rows, expected):
        state = row["input"]
        assert row["phase"] == "playing" and state["cursor"]["locked"] == locked, state
        assert state["levels"] == levels, state
        names = [n["name"] for n in row["ui"]["semantics"] if n.get("id") == "wheel-value"]
        assert names == [wheel], names


def verify(player, content, folder):
    handoff(player, content, folder)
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
