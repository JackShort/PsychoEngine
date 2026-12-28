"""ER-161. Cross a held collapse in the native window and replay the recorded input."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from destruction_pause import prepare
from engine_fixture import fixture
from desktop_relocation import PLAYER, apart, decode


def inspect(p):
    work = p.temp / "inspection"
    work.mkdir()
    # Leave headroom around the hold boundaries since the shipping window
    # advances in wall time while screenshots are read back from the GPU.
    frames = (("left", 35), ("middle", 143), ("right", 229), ("resumed", 341))
    steps = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}},
             {"tap": "Enter"}, {"wait": {"phase": "playing"}}]
    for tag, tick in frames:
        steps.extend([{"wait": {"tick": tick}}, {"inspect": tag + ".json", "capture": tag + ".png"}])
    steps.extend([{"record": "played.json"}, {"exit": True}])
    script = work / "inspect.json"
    script.write_text(json.dumps(steps))
    proc = subprocess.run([str(PLAYER.resolve()), str(p.base), "--size", "480x360", "--audio", "null",
                           "--data", str(work / "data"), "--script", str(script)], env=p.env,
                          cwd=work, text=True, capture_output=True, timeout=600)
    if os.environ.get("WRECK_REPORT"):
        shutil.copytree(work, os.environ["WRECK_REPORT"])
    assert proc.returncode == 0, proc.stderr[-4000:]
    views = []
    images = []
    for tag, tick in frames:
        report = json.loads((work / (tag + ".json")).read_text())
        assert not report["errors"] and report["phase"] == "playing", report["errors"]
        assert report["hud"]["tick"] >= tick
        visuals = report["metrics"]["graphics"]["geometry"]["visuals"]
        # The intact office is a plain twelve-triangle box. A frozen
        # counter alone cannot establish that the collapsed mesh was used.
        assert visuals["skinnedParts"] > 0 and visuals["triangles"] > 1000 and visuals["visible"], visuals
        play = report["hud"]["play"]
        views.append(dict(tick=report["hud"]["tick"], x=play["camera"]["eye"][0],
                          **{key: play[key] for key in ("frame", "seen", "moving", "paused", "busy")}))
        images.append(decode(work / (tag + ".png")))
    left, middle, right, resumed = views
    assert left["x"] < middle["x"] < right["x"] and left["x"] < 0 < right["x"], views
    for view in views[:3]:
        assert view["paused"] and view["frame"] == 22, views
        assert view["seen"] == left["seen"] > 0 and view["moving"] == left["moving"] > 0, views
    assert middle["busy"] and right["busy"], views
    assert not resumed["paused"] and resumed["frame"] > 22 and resumed["seen"] > left["seen"], views
    differences = [apart(a, b) for a, b in zip(images, images[1:])]
    assert min(differences) > 1, differences

    def upper_floors(image):
        # In the three held views the upper stories cover the central
        # area above the horizon. When they fall, the sky is visible.
        h, w = len(image), len(image[0])
        pixels = [sum(p) / len(p) for row in image[h//6:h//3] for p in row[2*w//5:3*w//5]]
        return sum(pixels) / len(pixels)
    upper = list(map(upper_floors, images))
    assert max(upper[:3]) + 20 < upper[3], upper

    played = json.loads((work / "played.json").read_text())
    tape = played["recording"]
    route = dict(seat=tape["seat"], seed=tape["seed"], recording=tape, expect={"digest": played["digest"]})
    replay = p.call("route.play", build=p.build, route=route, requestKey="replay-camera-hold")
    assert replay["verdict"] == "pass" and replay["status"]["tick"] == played["tick"], replay
    print(json.dumps(dict(views=views, imageChange=differences, upper=upper, tick=played["tick"], digest=played["digest"])))


if __name__ == "__main__":
    with fixture("desktop-wreck") as (project, _):
        project.export(prepare(project))
        inspect(project)
