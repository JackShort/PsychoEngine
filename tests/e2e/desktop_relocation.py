"""Move between two places in a signed stream, then return to the opening view.

Exercise level activation through gameplay, the shipping window and recorded
input replay. Both places share the same camera, floor and central pillar.
The red and blue lamps belong to different cells. The returning picture must
agree with the fresh one while retaining the same texture and cell caches.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import fixture
from desktop_player import PLAYER, CONTROLS
from debug_draw import decode


RULES = r"""@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let old = std.json.Cursor.new(state)
    let frame = std.json.Cursor.new(input)
    let fire = frame.bool_or("fire", false) catch { _ => false }
    let prev = old.bool_or("prev", false) catch { _ => false }
    let east = old.bool_or("east", false) catch { _ => false }
    let change = ""
    if fire && !prev {
        east = !east
        let where = if east { "east" } else { "west" }
        // A level opens with fresh state, apart from what the request carries over.
        change = ",\"level\":{\"to\":\"${where}\",\"carry\":{\"state\":[\"prev\",\"east\"]}}"
    }
    .Ok("{\"state\":{\"prev\":${fire},\"east\":${east}},\"camera\":{\"eye\":[0,6,9],\"target\":[0,0,0],\"fov\":60}${change}}")
}
"""


def prepare(p):
    cells = dict(size=32, origins={"west": [0, 0, 0], "east": [8, 0, 0]}, focus="pillar",
                 terrain=dict(segments=8),
                 stream=dict(extent=dict(min=[-2, 0, -2], max=[10, 0, 2]), assign=True))
    levels = dict(version=1, initial="west", shared=["camera", "pillar"], references=["pillar"],
                  scenes={"west": {}, "east": {}}, cells=cells)
    ops = [
        dict(op="game.set", field="play", value=dict(state={}, controls=CONTROLS)),
        dict(op="game.set", field="tickLimit", value=30000),
        dict(op="terrain.configure", value=dict(form="flat", water="dry")),
        dict(op="set", entity="camera", component="Transform", field="translation", value=[0, 6, 9]),
        dict(op="set", entity="camera", component="Camera", field="target", value=[0, 0, 0]),
        dict(op="create", id="pillar", at=[0, 1, 0], components={
            "Driver": {}, "Visual": dict(kind="box", size=[1, 2, 1], color="#cccccc")}),
        dict(op="script.set", id="game", source=RULES),
    ]
    for name, x, color in [("left", -3, "#ff6040"), ("right", 259, "#4060ff")]:
        lamp = dict(color=color, lumens=200000, radius=20, shadow="map")
        ops.append(dict(op="create", id=name, at=[x, 3, 0], components={"Light": lamp}))
    ops.append(dict(op="level.configure", value=levels))
    patch = p.call("scene.patch", ops=ops, base=p.call("session.attach")["revision"], requestKey="places")
    p.export(patch["revision"])
    assert p.call("level.inspect")["cells"] == 65


def apart(a, b):
    assert len(a) == len(b) and len(a[0]) == len(b[0])
    return sum(abs(x - y) for l, r in zip(a, b) for p, q in zip(l, r) for x, y in zip(p, q)) / (
        len(a) * len(a[0]) * len(a[0][0]))


def run(p):
    work = p.temp / "places"
    work.mkdir()
    steps = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"tap": "Enter"},
             {"wait": {"phase": "playing"}}]
    pictures = (("opening", "west"), ("moved", "east"), ("returned", "west"))
    for tag, _ in pictures:
        if tag != "opening":
            steps += [{"tap": "Space"}]
        steps.extend([{"wait": {"frames": 40, "streamed": True}},
                      {"capture": tag + ".png"}, {"inspect": tag + ".json"}])
    steps.extend([{"record": "played.json"}, {"exit": True}])
    script = work / "script.json"
    script.write_text(json.dumps(steps))
    proc = subprocess.run([str(PLAYER.resolve()), str(p.base), "--size", "480x360", "--audio", "null",
                           "--data", str(work / "data"), "--script", str(script)], env=p.env,
                          cwd=work, text=True, capture_output=True, timeout=600)
    if os.environ.get("RELOCATION_REPORT"):
        shutil.copytree(work, os.environ["RELOCATION_REPORT"])
    assert proc.returncode == 0, proc.stderr[-4000:]
    installs, resets, images = [], [], []
    for tag, place in pictures:
        report = json.loads((work / (tag + ".json")).read_text())
        assert not report["errors"] and report["phase"] == "playing", report["errors"]
        graphics = report["metrics"]["graphics"]
        assert graphics["level"] == place, (tag, graphics["level"])
        feed = next(e for e in report["metrics"]["levels"] if e["phase"] == "cells")
        assert feed["failed"] == 0 and feed["installed"] > 0, feed
        installs.append(feed["installed"])
        resets.append(graphics["virtualTexture"]["transfer"]["cacheResets"])
        images.append(decode(work / (tag + ".png")))
    assert len(set(resets)) == 1 and installs == sorted(installs), (resets, installs)
    change, drift = apart(images[0], images[1]), apart(images[0], images[2])
    assert change > 4 and drift < 1, (change, drift)
    played = json.loads((work / "played.json").read_text())
    tape = played["recording"]
    route = dict(seat=tape["seat"], seed=tape["seed"], recording=tape, expect={"digest": played["digest"]})
    replay = p.call("route.play", build=p.build, route=route, requestKey="replay-places")
    assert replay["verdict"] == "pass" and replay["status"]["tick"] == played["tick"], replay
    print(json.dumps(dict(installs=installs, cacheResets=resets, change=change, drift=drift,
                          tick=played["tick"], digest=played["digest"])))


if __name__ == "__main__":
    with fixture("desktop-relocation") as (project, _):
        prepare(project)
        run(project)
