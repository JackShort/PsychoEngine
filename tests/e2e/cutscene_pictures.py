"""Pictures of a cutscene that a game plays, at fixed ticks and without a window.

Shows the game's camera, the way into the sequence, a hard cut, focus, a camera that goes along with an
actor, lights that belong to a shot, a view from above, framing, a skip and the way back. The checks find a cut that isn't one, a focus
that doesn't move, an actor that leaves its place in the picture and a picture that turns over. Whether it looks right is for a person to say, so --out
keeps the pictures and a clip over the cut.

Needs the engine and the desktop player, and FFmpeg for the clip. It draws on the graphics card.
"""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from author import Client, root, workplace
from debug_draw import decode

# Told in tick 10, so frame 0 shows in tick 11 and the cut in tick 71. The next cut only turns, which
# would smear over the whole picture if it counted as motion.
CUT, TURN, ALONG, LIT, OVER, BOTH, END = 71, 131, 161, 221, 251, 281, 311
SCRIPT = """@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    if tick == 10u64 {
        return .Ok("{\\"state\\":${state},\\"camera\\":{\\"eye\\":[0,5,14],\\"target\\":[0,1,0],\\"fov\\":45},\\"sequence\\":{\\"play\\":\\"intro\\",\\"blendIn\\":20,\\"blendOut\\":30,\\"skip\\":\\"skip\\"}}")
    }
    .Ok("{\\"state\\":${state},\\"camera\\":{\\"eye\\":[0,5,14],\\"target\\":[0,1,0],\\"fov\\":45}}")
}
"""
# The far shot looks at the red side, the near one past a green box at a blue wall.
INTRO = dict(version=1, fps=[60, 1], shots=[
    dict(id="wide", range=[0, 60], camera="high", actors=dict(mover=dict(tracks=dict(
        translation=dict(keys=[dict(frame=0, value=[-4, 1, 0]), dict(frame=60, value=[0, 1, 0])]))))),
    dict(id="close", range=[60, 120],
         tracks=dict(eye=[-2.5, 1.6, 3.5], target=[0, 1.2, -4], fov=40, aperture=1.2, focusMeters=dict(
             keys=[dict(frame=60, value=3.6), dict(frame=80, value=3.6), dict(frame=110, value=13)])),
         actors=dict(mover=dict(tracks=dict(translation=[-1.2, 1, 0])))),
    dict(id="turn", range=[120, 150], tracks=dict(eye=[-2.5, 1.6, 3.5], target=[-7, 1.4, -2], fov=40, shutter=180)),
    dict(id="along", range=[150, 210], follow="mover", lookAt="mover", focusOn="mover", tracks=dict(eye=[0, .4, 5], fov=40, aperture=1.2),
         actors=dict(mover=dict(tracks=dict(translation=dict(keys=[dict(frame=150, value=[-4, 1, 0]), dict(frame=210, value=[2, 1, 0])]))))),
    # Halfway a red spot comes on beside the box, and a blue light that rides on the camera.
    dict(id="lit", range=[210, 240], tracks=dict(eye=[0, 1.6, 6], target=[0, 1.2, 0], fov=40),
         actors=dict(mover=dict(tracks=dict(translation=[0, 1, 0]))), lights=dict(
             key=dict(follow="mover", lookAt="mover", color="#ff3018", tracks=dict(position=[2.5, 1, 3], radius=12, lumens=dict(
                 interpolation="hold", keys=[dict(frame=210, value=0), dict(frame=225, value=900)]))),
             fill=dict(cameraRelative=True, color="#2040ff", tracks=dict(position=[-3, 0, 3], radius=12, lumens=dict(
                 interpolation="hold", keys=[dict(frame=210, value=0), dict(frame=225, value=1500)]))))),
    # Over the box, past the point where the camera looks straight down.
    dict(id="over", range=[240, 270], stabilization=dict(version=1, mode="transport"), tracks=dict(target=[0, 1, 0], fov=40, eye=dict(
         keys=[dict(frame=240, value=[0, 9, 2]), dict(frame=270, value=[0, 9, -2])]))),
    # The box walks out to the side, and the post stays where it is.
    dict(id="both", range=[270, 300], framing=dict(subjects=["mover", "post0"], safe=[.1, .1, .9, .9]),
         tracks=dict(eye=[1, 1.4, 9], target=[1, 1.1, 0], fov=40), actors=dict(mover=dict(tracks=dict(translation=dict(
             keys=[dict(frame=270, value=[0, 1, 0]), dict(frame=300, value=[-5.5, 1, 0])])))))])
SHOTS = [("game", 5), ("way in", 21), ("before the cut", CUT - 1), ("on the cut", CUT), ("after the cut", CUT + 1),
         ("focus near", 88), ("focus far", TURN - 3), ("turned", TURN), ("along", ALONG + 10), ("farther along", LIT - 10), ("unlit", LIT + 10), ("lit", LIT + 28), ("before the top", OVER + 13), ("past the top", OVER + 17), ("both", BOTH + 1), ("both, apart", BOTH + 28), ("way back", END + 15), ("game again", END + 40)]


def box(size, color, at, **more):
    return dict(Transform=dict(translation=at), Visual=dict(kind="box", size=size, color=color, roughness=.6), **more)


def scene(client, project):
    client("project.create", path=str(project), template="blank", requestKey="create")
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    entities = dict(
        high=dict(Transform=dict(translation=[9, 6, 9]), Camera=dict(target=[-1, 1, -1], fov=40)),
        mover=box([1.2, 2, 1.2], "#2fa84f", [-4, 1, 0], Driver={}),
        red=box([.6, 4, 8], "#c23b2e", [-7, 2, -2]),
        blue=box([10, 5, .6], "#2f5fc2", [2, 2.5, -9]))
    # Stripes show how sharp the wall is, and posts how far the ground goes back.
    for i in range(9):
        entities[f"stripe{i}"] = box([.25, 5, .1], "#f2f2f2", [-2.4 + i, 2.5, -8.6])
    for i in range(6):
        entities[f"post{i}"] = box([.2, 1.2, .2], "#f0b429", [3, .6, 4 - i * 2.4])
    ops = [dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#5b6b52")),
           dict(op="script.set", id="game", source=SCRIPT),
           dict(op="game.set", field="play", value=dict(state={}, sequences=dict(intro=INTRO),
                                                        controls=dict(move=False, actions=[dict(id="skip", key="Space")])))]
    ops += [dict(op="create", id=name, at=c["Transform"]["translation"], components=c) for name, c in entities.items()]
    return client("scene.patch", base=opened["revision"], ops=ops, requestKey="scene")["revision"]


def apart(a, b, tile=16):
    """How much two pictures differ in the tile where they differ most, from 0 to 255."""
    sums = {}
    for y, (row, other) in enumerate(zip(a, b)):
        for x, (p, q) in enumerate(zip(row, other)):
            key = y // tile, x // tile
            sums[key] = sums.get(key, 0) + sum(abs(u - v) for u, v in zip(p, q))
    return max(sums.values()) / (tile * tile * 3)


def sharpness(rows, left, right, top, bottom):
    """The mean square of the step between neighbours. A soft edge has as much of a step, but in parts."""
    part = [row[left:right] for row in rows[top:bottom]]
    return sum((sum(p) - sum(q)) ** 2 for row in part for p, q in zip(row, row[1:])) / (len(part) * len(part[0]) * 9)


def edges(rows, height=.3):
    """Where the green box begins and ends in a line above the horizon, in parts of the picture's width."""
    line = rows[int(len(rows) * height)]
    green = [x for x, (r, g, b) in enumerate(line) if g > 1.2 * max(r, b)]
    assert green, "the box isn't in the picture"
    return [green[0] / len(line), (green[-1] + 1) / len(line)]


def box_color(rows):
    """The mean colour in the middle of the picture, where the green box stands."""
    h, w = len(rows), len(rows[0])
    part = [p[:3] for row in rows[h * 2 // 5:h * 3 // 5] for p in row[w * 12 // 25:w * 13 // 25]]
    return [sum(p[i] for p in part) / len(part) for i in range(3)]


def check(opt, out):
    client = Client(opt.engine.resolve(), out / "state")
    client.env.pop("ENGINE_SOCKET", None)
    client.env["PSYCHOENGINE_PLAYER_BIN"] = str(opt.player.resolve())
    revision = scene(client, out / "project")
    size = [opt.width, opt.width * 9 // 16]
    report = {}
    try:
        for profile in opt.profiles:
            shared = dict(revision=revision, backend="native", profile=profile, resolution=size)
            press = [dict(tick=40, action="input", input=dict(skip=1))]
            series = [dict(samples=[dict(tick=tick, label=f"{tick} {name}") for name, tick in SHOTS]),
                      dict(commands=press, samples=[dict(tick=39, label="39 before the skip"), dict(tick=40, label="40 skipped")])]
            swept = client("render.sweep", **shared, series=series, columns=3, warmup=16, requestKey=f"sweep-{profile}")
            shutil.copy(swept["previews"][0], out / f"{profile}.png")
            found = report[profile] = {}
            # Frames that follow each other as in play. At 24 a second no picture shows the tick of the cut.
            for name, cut, fps in [("cut", CUT, 60), ("turn", TURN, 60), ("missed", TURN, 24)]:
                first = cut - 6 if fps == 24 else cut - 4
                clip = client("render.capture", **shared, tick=first, frames=10, fps=fps, format="mp4",
                              requestKey=f"{name}-{profile}")
                folder = out / f"{profile}-{name}"
                folder.mkdir(exist_ok=True)
                subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", clip["videoPath"], str(folder / "%02d.png")], check=True)
                ticks = [first + int(i * 60 / fps + .5) for i in range(10)]
                at = next(i for i, tick in enumerate(ticks) if tick >= cut)
                shown = [decode(folder / f"{i + 1:02}.png") for i in (at - 1, at, 9)]
                found[name] = dict(tick=ticks[at], before=apart(shown[0], shown[2]), after=apart(shown[1], shown[2]))
            for name, tick in [("near", 88), ("far", TURN - 3)]:
                still = client("render.capture", **shared, tick=tick, requestKey=f"{name}-{profile}")
                w, h = size
                found[name] = sharpness(decode(still["previews"][0]), w * 21 // 100, w * 37 // 100, h // 5, h // 2)
            along = [decode(client("render.capture", **shared, tick=tick, requestKey=f"along-{tick}-{profile}")["previews"][0])
                     for tick in (ALONG + 10, LIT - 10)]
            lit = [decode(client("render.capture", **shared, tick=tick, requestKey=f"lit-{tick}-{profile}")["previews"][0])
                   for tick in (LIT + 10, LIT + 28)]
            found["lit"] = [box_color(rows) for rows in lit]
            over = [decode(client("render.capture", **shared, tick=tick, requestKey=f"over-{tick}-{profile}")["previews"][0])
                    for tick in (OVER + 13, OVER + 17)]
            # The same two pictures, and one of them upside down.
            found["over"] = [apart(*over), apart(over[0], [row[::-1] for row in over[1][::-1]])]
            both = decode(client("render.capture", **shared, tick=BOTH + 28, requestKey=f"both-{profile}")["previews"][0])
            found["both"] = edges(both, .42)
            found["along"] = dict(actor=[edges(rows) for rows in along], scene=apart(*along))
            print(profile, json.dumps(found), flush=True)
    finally:
        client("render.close", requestKey="close")
        (out / "report.json").write_text(json.dumps(report, indent=2))
    for profile, found in report.items():
        for name in ("cut", "turn", "missed"):
            assert found[name]["before"] > 40, (profile, name, found[name])
            assert found[name]["after"] < opt.most, ("the shot before a cut still shows", profile, name, found[name])
        assert found["far"] > found["near"] * 1.25, ("the wall doesn't come into focus", profile, found)
        dark, lit = found["lit"]
        assert lit[0] > dark[0] + 15 and lit[2] > dark[2] + 5, ("the lights of the shot don't show", profile, dark, lit)
        assert found["over"][0] < found["over"][1] * .6, ("the picture turns over", profile, found["over"])
        # Without framing the box would be cut off at the left.
        assert .09 < found["both"][0] < .2 and found["both"][1] < .5, ("the box isn't kept in the picture", profile, found["both"])
        first, last = found["along"]["actor"]
        still = all(abs(a - b) < .01 for a, b in zip(first, last))
        assert still and found["along"]["scene"] > 40, ("the camera doesn't go along", profile, found["along"])
    print("Cutscene pictures passed", out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    name = lambda n: root / "target/release" / (n + (".exe" if sys.platform == "win32" else ""))
    parser.add_argument("--engine", type=Path, default=name("engine"))
    parser.add_argument("--player", type=Path, default=name("psychoengine-player"))
    parser.add_argument("--profiles", nargs="+", default=["standard", "compact"])
    parser.add_argument("--width", type=int, default=640)
    parser.add_argument("--most", type=float, default=20, help="how much a tile may change after a cut, of 255")
    parser.add_argument("--out", type=Path)
    opt = parser.parse_args()
    with workplace(opt.out, "cutscene-") as out:
        check(opt, out)


if __name__ == "__main__":
    main()
