"""The 4,096-cell streamed world of tests/e2e/levels_stream.py in the desktop player.

The world is exported natively. A route reaches the same digest headless and
in the exported player. A window run plays it with no level request and checks
that catalogue pages and cell packages were read and installed, that far ground
covers the band above the near patch and that its inputs replay headless. A
second run with one tampered cell package still plays and still replays. Both
preview workers then draw the travel, complete from the first picture on, and
once more with lamps in the cells.

Needs the client (--client), a player built by scripts/native.sh and, for a
reasonable run time, the release engine (--engine target/release/engine).
DESKTOP_PLAYER names another player. STREAM_REPORT names a folder for the
report and screenshots.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess

import sys as _sys; _sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import fixture
from levels_stream import author, WIDTH
from desktop_player import PLAYER, BROWSER_ONLY
from debug_draw import decode

TICKS = 1500


def exported(p, rev):
    """Every page and cell package travels into content, pinned like the rest."""
    p.export(rev)
    web = json.loads((p.base/"manifest.json").read_text())
    out = p.call("export.native", build=p.build, path="dist/desktop", requestKey="native")
    folder, binary = Path(out["path"]), Path(out["executable"])
    manifest = json.loads((folder/"content/manifest.json").read_text())
    names = set(manifest["files"])
    assert names == {n for n in web["files"] if not n.endswith(BROWSER_ONLY)}, names ^ set(web["files"])
    pages = [n for n in names if n.startswith("stream/pages/")]
    cells = [n for n in names if n.startswith("stream/cells/")]
    assert len(cells) == WIDTH * WIDTH and len(pages) == (WIDTH // 16) ** 2, (len(cells), len(pages))
    for name in pages + cells:
        assert manifest["files"][name]["sha256"] == web["files"][name]["sha256"], name
        assert (folder/"content"/name).is_file() or (folder/"content"/(name + ".br")).is_file(), name
    index = json.loads((folder/"content/levels.json").read_text())
    assert list(index["scenes"]) == ["start"] and index["stream"]["cells"] == WIDTH * WIDTH
    return folder, binary, dict(files=len(names), pages=len(pages), cells=len(cells))


def routes(p, binary):
    """The hero's walk with no input, headless and in the exported player."""
    route = dict(ticks=TICKS, seat=0, commands=[])
    native = p.call("route.play", build=p.build, route=route, requestKey="route-native")
    assert native["verdict"] == "pass", native
    file, report = p.temp/"route.json", p.temp/"route-report.json"
    file.write_text(json.dumps(route))
    proc = subprocess.run([str(binary), "--route", str(file), "--report", str(report)],
                          capture_output=True, text=True, timeout=600)
    assert not proc.returncode, proc.stderr[-2000:]
    direct = json.loads(report.read_text())
    assert direct["verdict"] == "pass" and direct["restored"] and all(c["match"] for c in direct["checkpoints"])
    assert direct["tick"] == native["status"]["tick"] == TICKS
    assert direct["digest"] == native["status"]["digest"], (direct["digest"], native["status"]["digest"])
    return dict(digest=direct["digest"], ms=round(direct["ms"]))


def band(path):
    """Ground and sky pixels in the upper band of the frame, as the browser test counts them."""
    rows = decode(path)
    h = len(rows)
    ground = sky = pixels = 0
    for row in rows[int(h * .3):int(h * .42)]:
        for r, g, b in row:
            pixels += 1
            if b > r + 18 and b > g + 4:
                sky += 1
            elif g >= b and g > r * 0.8:
                ground += 1
    return dict(ground=ground, sky=sky, pixels=pixels)


def window(p, binary, work, until, shots):
    """Play the export in a window with no level request, then replay its inputs headless.

    A busy computer reads and installs more slowly than the hero walks, so the
    pictures and the report wait for the view's packages as well as for a tick.
    """
    work.mkdir(parents=True, exist_ok=True)
    steps = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"tap": "Enter"},
             {"wait": {"phase": "playing"}}]
    for tick, name in shots:
        steps += [{"wait": {"tick": tick, "streamed": True}}, {"capture": name + ".png"}]
    steps += [{"wait": {"tick": until, "streamed": True}}, {"inspect": "play.json"}, {"record": "played.json"}, {"exit": True}]
    (work/"script.json").write_text(json.dumps(steps))
    proc = subprocess.run([str(binary), "--size", "960x600", "--audio", "null", "--data", str(work/"data"),
                           "--script", str(work/"script.json")], capture_output=True, text=True, timeout=600, cwd=work)
    assert not proc.returncode, proc.stderr[-4000:]
    play = json.loads((work/"play.json").read_text())
    played = json.loads((work/"played.json").read_text())
    assert play["phase"] == "playing" and not play["errors"], play["errors"]
    levels = play["metrics"]["levels"]
    feed = [e for e in levels if e["phase"] == "cells"]
    assert feed, levels
    models = play["metrics"]["graphics"]["geometry"]["residency"]["models"]
    assert [models[k] for k in ("pages", "resident", "missing")] == [1, 1, 0], models
    # Travel never waits on or swaps a level package.
    swaps = [e for e in levels if e["phase"] != "cells" and (e.get("to") not in (None, "start") or
             e["phase"] in ("waiting", "retrying", "rollback", "prefetchFailed"))]
    assert not swaps, swaps
    replay = dict(seat=played["recording"]["seat"], seed=played["recording"]["seed"],
                  recording=played["recording"], expect={"digest": played["digest"]})
    again = p.call("route.play", build=p.build, route=replay, requestKey="replay-" + work.name)
    assert again["verdict"] == "pass" and again["status"]["tick"] == played["tick"], again
    return play, played, feed[-1]


def previews(p, recording, work, shot):
    """The travel at tick 600 from new workers. The first picture misses nothing, and both backends agree."""
    work.mkdir()
    pictures, report = {}, {}
    for backend in "native", "browser":
        for turn in "first", "second":
            result = p.call("render.capture", build=p.build, recording=recording, camera="$game", tick=600, profile="standard",
                            resolution=[960, 600], backend=backend, requestKey=f"preview-{backend}-{turn}")
            assert result["streamedCells"] == [dict(missing=0, settled=True)], (backend, turn, result.get("streamedCells"))
            file = work/f"{backend}-{turn}.png"
            shutil.copy(result["previews"][0], file)
            pictures[backend, turn] = [pixel for row in decode(file) for pixel in row[::3]]
            seen = band(file)
            assert abs(seen["ground"] / seen["pixels"] - shot["ground"] / shot["pixels"]) < .05, (backend, turn, seen, shot)
    base = pictures["native", "first"]
    for key, other in pictures.items():
        far = sum(max(abs(a - b) for a, b in zip(m, n)) > 48 for m, n in zip(base, other)) / len(base)
        report["-".join(key)] = far
        assert far < .002, (key, far)
    return report


def lamps(p, work, plain):
    """Hang a lamp over every crate: an edit that the running preview workers take over.

    The crates are stamped into the cells, so no lamp is in the shared scene."""
    crate = {"Transform": {"translation": [0, 0.6, 0]},
             "Visual": {"kind": "box", "size": [1.2, 1.2, 1.2], "color": "#A0703C"},
             "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.6, 0.6, 0.6]}},
             "Light": {"color": "#ffffff", "lumens": 400000, "radius": 12}}
    rev = p.call("scene.patch", base=p.call("session.attach")["revision"],
                 ops=[{"op": "prefab.define", "prefab": "crate", "components": crate}], requestKey="lamps")["revision"]
    ready = p.wait_job(p.call("build.create", revision=rev, requestKey="build-lamps")["id"])
    assert ready["state"] == "succeeded", ready
    pictures = {}
    for backend in "native", "browser":
        result = p.call("render.capture", build=ready["build"], camera="$game", tick=600, profile="standard",
                        resolution=[960, 600], backend=backend, requestKey=f"lamps-{backend}")
        file = work/f"lamps-{backend}.png"
        shutil.copy(result["previews"][0], file)
        pictures[backend] = [pixel for row in decode(file) for pixel in row[::3]]
    before = [pixel for row in decode(plain) for pixel in row[::3]]
    lit = sum(sum(b) > sum(a) + 60 for a, b in zip(before, pictures["native"])) / len(before)
    assert lit > .05, lit
    far = sum(max(abs(a - b) for a, b in zip(m, n)) > 48 for m, n in zip(*pictures.values())) / len(before)
    assert far < .002, far
    return dict(lit=lit, differs=far)


def tamper(folder, name):
    """A copy of the export with one cell package changed after sealing."""
    copy = folder.parent/(folder.name + "-tampered")
    shutil.copytree(folder, copy)
    for file in (copy/"content"/name, copy/"content"/(name + ".br")):
        if file.is_file():
            data = bytearray(file.read_bytes())
            data[len(data) // 2] ^= 1
            file.write_bytes(bytes(data))
    return copy


if __name__ == "__main__":
    assert PLAYER.is_file(), "build the desktop player with scripts/native.sh"
    with fixture("desktop-stream") as (p, _):
        assert p.client, "the desktop check needs --client"
        p.env["ENGINE_NATIVE_PLAYER"] = str(PLAYER)
        out = Path(os.environ.get("STREAM_REPORT", p.temp/"evidence"))
        out.mkdir(parents=True, exist_ok=True)
        rev, authored = author(p)
        folder, binary, files = exported(p, rev)
        report = dict(authored=authored, export=files, route=routes(p, binary))

        work = p.temp/"window"
        play, played, feed = window(p, binary, work, 900, [(240, "start"), (600, "travel")])
        state = play["hud"]["play"]
        # About five cells of travel with no level request.
        assert state["rebases"] >= 2 and state["changes"] >= 10 and state["cell"] != "start", state
        # Pages and packages were read from content and installed, and the
        # frame drew far ground and stand-ins.
        assert feed["installed"] >= 20 and feed["failed"] == 0, feed
        assert feed["stats"]["pages"] >= 1 and feed["stats"]["packs"] >= 9, feed
        assert feed["stats"]["groundTriangles"] > 10000 and feed["instances"][1] > 100, feed
        shots = {}
        for name in ("start", "travel"):
            shutil.copy(work/(name + ".png"), out/(name + ".png"))
            shots[name] = band(work/(name + ".png"))
            assert shots[name]["ground"] > shots[name]["pixels"] * .05, (name, shots[name])
        report["window"] = dict(tick=played["tick"], digest=played["digest"], state=state, shots=shots,
                                feed={k: feed[k] for k in ("installed", "bytes", "failed", "inFlight", "stats", "instances")},
                                frameMs=play["metrics"]["frameMs"])

        report["previews"] = previews(p, played["recording"], p.temp/"previews", shots["travel"])

        report["lamps"] = lamps(p, p.temp/"previews", p.temp/"previews/native-first.png")

        # A changed package fails its digest check. The cell draws empty, the
        # game plays on and its inputs still replay.
        copy = tamper(folder, "stream/cells/c1_0_0.json")
        _, played, feed = window(p, copy/binary.name, p.temp/"tampered", 300, [])
        assert feed["failed"] >= 1 and feed["installed"] >= 10, feed
        report["tampered"] = dict(tick=played["tick"], digest=played["digest"], failed=feed["failed"], installed=feed["installed"])
        (out/"report.json").write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps(report))
