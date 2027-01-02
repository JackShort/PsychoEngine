"""One cutscene in a game without a player, in the built browser player and in the built desktop player.

The scene is written as code. A camera moves towards a gate, a cut shows it from the side, and the gate
rises. The browser player's own module says where camera and gate are. Each tick has the digest that the
engine has without a player, also after a save in the middle, and the desktop player reaches the same one.
Pictures of the game running there show the camera coming closer and the gate going up.

Needs the engine, the browser player of `scripts/wasm.sh web` and the desktop player of `scripts/native.sh`.
It draws on the graphics card.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from author import Client, await_build, root, workplace
from debug_draw import decode

# Told in tick 10, so frame 0 shows in tick 11. The second shot starts at frame 48 of 24 a second.
FIRST, CUT, END = 11, 11 + 120, 11 + 300
TICKS = [5, FIRST, 40, 70, 100, CUT - 1, CUT, 160, 190, 220, 250, 280, END - 1, END, 330]
# The running game shows these or the next one or two: two of the first shot, and three of the gate going up.
SEEN = [15, 115, 133, 213, 285]
SCRIPT = """@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    let more = if tick == 10u64 { ",\\"sequence\\":{\\"play\\":\\"opening\\"}" } else { "" }
    .Ok("{\\"state\\":${state},\\"camera\\":{\\"eye\\":[0,5,14],\\"target\\":[0,1,0],\\"fov\\":45}${more}}")
}
"""
SCENE = """
pub fn scene() needs { Scene } {
    game("The gate", script: "game", state: "{}")
    terrain(land("flat", water: "dry"))
    controls([], walk: false)
    place("gate", shape(box([0.2, 2.0, 2.0]), color: "#c8322a"), [3.0, 1.0, 0.0], with: [driver()])
    cutscene("opening", [
        shot("approach", 0.0, 48.0, [
            moves("eye", [key(0.0, [-2.0, 1.0, 3.0]), key(48.0, [0.0, 1.8, 1.8])], way: "cubic")
            holds("target", [3.0, 1.4, 0.0]), holds("fov", [38.0])
        ])
        shot("rising", 48.0, 120.0, [holds("eye", [9.0, 2.0, 1.4]), holds("target", [3.0, 2.0, 0.0]), holds("fov", [45.0])])
            .actor("gate", [moves("translation", [key(54.0, [3.0, 1.0, 0.0]), key(108.0, [3.0, 3.1, 0.0])], way: "cubic")])
    ])
}
"""


def near(a, b, most=1e-4):
    return all(abs(x - y) < most for x, y in zip(a, b, strict=True))


def without_player(client, revision):
    """What the engine has at each tick."""
    run = client("run.start", revision=revision, seat=0, requestKey="start")["run"]
    at, rows = 0, {}
    for tick in TICKS:
        told = client("run.step", run=run, expectedTick=at, ticks=tick - at, requestKey=f"to-{tick}")
        assert not told.get("error"), told
        at = tick
        rows[tick] = told["digest"]
    return rows


def gate_in(picture):
    """The middle of the red gate from the left and from the top, and its height, in parts of the picture."""
    found = [(x, y) for y, row in enumerate(picture) for x, (r, g, b, *_) in enumerate(row) if r > 1.5 * max(g, b) and r > 40]
    assert found, "the gate isn't in the picture"
    wide, high = len(picture[0]), len(picture)
    rows = [y for _, y in found]
    return sum(x for x, _ in found) / len(found) / wide, sum(rows) / len(found) / high, (max(rows) - min(rows) + 1) / high


def played(program, out):
    """Pictures of the running game, from a window that stays hidden."""
    steps = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"tap": "Enter"}, {"wait": {"phase": "playing"}}]
    for tick in SEEN:
        steps += [{"wait": {"tick": tick}}, {"capture": f"desktop-{tick}.png"}]
    (out / "script.json").write_text(json.dumps([*steps, {"exit": True}]))
    ran = subprocess.run([program, "--size", "640x360", "--data", str(out / "data"), "--script", str(out / "script.json"), "--script-hidden"],
                         capture_output=True, text=True, timeout=300, cwd=out)
    assert not ran.returncode, ran.stderr[-4000:]
    return [gate_in(decode(out / f"desktop-{tick}.png")) for tick in SEEN]


def check(opt, out):
    client = Client(opt.engine.resolve(), out / "state")
    client.env.pop("ENGINE_SOCKET", None)
    project = out / "project"
    client("project.create", path=str(project), template="blank", requestKey="create")
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    written = client("scene.patch", base=opened["revision"], ops=[dict(op="script.set", id="game", source=SCRIPT)], requestKey="script")["revision"]
    revision = client("scene.build", base=written, source=SCENE, requestKey="scene")["revision"]
    alone = without_player(client, revision)

    job = await_build(client, client("build.create", revision=revision, requestKey="build"))
    assert job["state"] == "succeeded", job
    client("export.web", build=job["build"], path="dist/web", requestKey="web")
    told = subprocess.run(["node", Path(__file__).with_name("cutscene-player.mjs"), project / "dist/web", json.dumps(TICKS)],
                          check=True, capture_output=True, text=True, timeout=120).stdout
    (out / "browser.json").write_text(told)
    rows = {row["tick"]: row for row in json.loads(told)}
    for tick in TICKS:
        row = rows[tick]
        assert row["digest"] == alone[tick] == row["restored"], ("the browser player plays something else", tick, row, alone[tick])
    eye = {tick: rows[tick]["camera"]["eye"] for tick in TICKS}
    gate = {tick: rows[tick]["gate"] for tick in TICKS}
    assert near(eye[5], [0, 5, 14]) and near(eye[END], [0, 5, 14]), ("the game doesn't get its camera back", eye)
    assert near(eye[FIRST], [-2, 1, 3]) and near(eye[CUT], [9, 2, 1.4]), ("a shot doesn't start at its key", eye)
    way = [eye[tick][0] for tick in TICKS if FIRST <= tick < CUT]
    assert all(b > a + .05 for a, b in zip(way, way[1:])), ("the camera doesn't move", way)
    assert all(near(gate[tick], [3, 1, 0]) for tick in TICKS if tick <= CUT), ("the gate moves too early", gate)
    heights = [gate[tick][1] for tick in TICKS if 145 < tick < END - 30]
    assert all(b > a + .05 for a, b in zip(heights, heights[1:])), ("the gate doesn't rise", heights)
    assert all(near(gate[tick], [3, 3.1, 0]) for tick in TICKS if tick >= END - 1), ("the gate doesn't stay open", gate)

    # The desktop player also seeks, saves and restores on its way.
    client.env["ENGINE_NATIVE_PLAYER"] = str(opt.player.resolve())
    native = client("export.native", build=job["build"], path="dist/native", requestKey="native")["executable"]
    for tick in (40, 190, 330):
        route, report = out / f"route-{tick}.json", out / f"desktop-{tick}.json"
        route.write_text(json.dumps(dict(ticks=tick, seat=0)))
        ran = subprocess.run([native, "--route", str(route), "--report", str(report)], capture_output=True, text=True, timeout=120)
        assert not ran.returncode, ran.stderr[-2000:]
        desktop = json.loads(report.read_text())
        assert desktop["verdict"] == "pass" and desktop["digest"] == alone[tick], ("the desktop player plays something else", tick, desktop, alone[tick])
    shown = played(native, out)
    (_, _, far), (_, _, close), *side = shown
    assert close > far * 1.2, ("the camera doesn't come closer in the picture", shown)
    assert all(abs(x - .5) < .05 for x, _, _ in side), ("the second shot doesn't show the gate in the middle", shown)
    assert side[0][1] > side[1][1] + .05 and side[1][1] > side[2][1] + .05, ("the gate doesn't go up in the picture", shown)
    print("The same cutscene in both players", json.dumps(dict(eye=way, gate=heights, shown=shown)), out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    name = lambda n: n + (".exe" if sys.platform == "win32" else "")
    parser.add_argument("--engine", type=Path, default=root / "target/release" / name("engine"))
    parser.add_argument("--player", type=Path, default=root / "target/native" / name("psychoengine-player"))
    parser.add_argument("--out", type=Path)
    opt = parser.parse_args()
    with workplace(opt.out, "cutscene-players-") as out:
        check(opt, out)


if __name__ == "__main__":
    main()
