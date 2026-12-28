"""A generated streamed world of 4,096 cells through the public agent tools.

The hero walks to a cell 26 cells away that is unloaded when the goal is
set. No script requests a level. The run is checked for continuous travel,
measured per tick, exported, replayed under WebAssembly and optionally
played in a browser with far ground and stand-ins.
"""
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

import sys as _sys; _sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import fixture, ROOT

SIZE = 32
WIDTH = 64
GOAL = [24, 0, 9]

SCRIPT_FORMAT = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let actors_c = ci.field("actors") catch { _ => std.json.Cursor.new("{}") }
    let hero_c = actors_c.field("hero") catch { _ => std.json.Cursor.new("{}") }
    let tr_c = hero_c.field("translation") catch { _ => std.json.Cursor.new("[0,0,0]") }
    let c0 = tr_c.index(0u64) catch { _ => std.json.Cursor.new("0") }
    let c1 = tr_c.index(1u64) catch { _ => std.json.Cursor.new("0") }
    let c2 = tr_c.index(2u64) catch { _ => std.json.Cursor.new("0") }
    let px = c0.as_f64() catch { _ => 0.0f64 }
    let py = c1.as_f64() catch { _ => 0.0f64 }
    let pz = c2.as_f64() catch { _ => 0.0f64 }
    let nav_c = hero_c.field("navigation") catch { _ => std.json.Cursor.new("{}") }
    let nav_status = nav_c.str_or("status", "none") catch { _ => "none" }
    let long_c = nav_c.field("longRange") catch { _ => std.json.Cursor.new("{}") }
    let long_status = long_c.str_or("status", "none") catch { _ => "none" }
    let lvl_c = ci.field("level") catch { _ => std.json.Cursor.new("{}") }
    let stream_c = lvl_c.field("stream") catch { _ => std.json.Cursor.new("{}") }
    let cell = stream_c.str_or("focus", "") catch { _ => "" }
    let live_n = 0i64
    let live_it = stream_c.field("live") catch { _ => std.json.Cursor.new("[]") }
    while (live_it.next_elem() catch { _ => .None }) is .Some(_el) {
        live_n += 1i64
    }
    let pending_n = 0i64
    let pend_it = stream_c.field("pending") catch { _ => std.json.Cursor.new("[]") }
    while (pend_it.next_elem() catch { _ => .None }) is .Some(_el) {
        pending_n += 1i64
    }
    let rebases = stream_c.i64_or("rebases", 0i64) catch { _ => 0i64 }
    let changes = stream_c.i64_or("changes", 0i64) catch { _ => 0i64 }
    let orig_c = stream_c.field("origin") catch { _ => std.json.Cursor.new("[0,0,0]") }
    let orig_json = std.text.from_utf8_lossy(orig_c.raw() catch { _ => "[0,0,0]" })
    let ex = px - 9.0f64
    let ey = py + 6.5f64
    let ez = pz + 11.0f64
    let ty = py + 1.0f64
    let st = "{\"cell\":\"${cell}\",\"live\":${live_n},\"pending\":${pending_n},\"rebases\":${rebases},\"changes\":${changes},\"origin\":${orig_json},\"status\":\"${nav_status}\",\"long\":\"${long_status}\"}"
    .Ok("{\"camera\":{\"eye\":[${ex},${ey},${ez}],\"target\":[${px},${ty},${pz}],\"fov\":55},\"actors\":{\"hero\":{\"navigate\":{\"to\":[4,0,-3],\"cell\":%s,\"speed\":14,\"acceptance\":0.4}}},\"state\":${st},\"ui\":${st}}")
}
"""


def stream_operations(goal=GOAL):
    half = WIDTH // 2
    extent = {"min": [-half, 0, -half], "max": [half - 1, 0, half - 1]}
    stamps = [
        {"id": "crate", "prefab": "crate", "count": 3, "seed": 4, "margin": 2, "spacing": 3, "yaw": True, "skipInitial": True},
        {"id": "pillar", "prefab": "pillar", "count": 1, "chance": 0.35, "seed": 7, "margin": 4, "skipInitial": True},
        {"id": "cart", "prefab": "cart", "count": 1, "chance": 0.12, "seed": 8, "margin": 3},
    ]
    cells = {"size": SIZE, "origins": {"start": [0, 0, 0]}, "focus": "hero",
             "terrain": {"segments": 16, "seed": 9, "relief": 1.2, "ridges": 10},
             "stream": {"extent": extent, "assign": True, "stamps": stamps,
                        "budget": {"maxLive": 25, "loadsPerTick": 4, "maxEntities": 4096, "maxParked": 64},
                        "far": {"cells": 24, "standins": 2048}}}
    play = {"state": {}, "physics": {"gravity": [0, -9.81, 0]},
            "navigation": {"bounds": [-16, -16, 16, 16], "cell": 1, "expansionsPerTick": 4096}}

    def solid(half, color, y, body=True):
        out = {"Transform": {"translation": [0, y, 0]},
               "Visual": {"kind": "box", "size": [2 * v for v in half], "color": color}}
        if body:
            out["Body"] = {"kind": "static", "shape": {"type": "box", "halfExtents": half}}
        return out
    # Fine enough for a file of its own, which only the cells near it load.
    pillar = solid([0.8, 4, 0.8], "#D8D2C4", 4)
    pillar["Visual"] = {"parts": [pillar["Visual"], {"kind": "sphere", "size": [1.5, 1.5, 1.5], "segments": 64,
                                                     "color": "#D8D2C4", "translation": [0, 4.5, 0]}]}
    ops = [
        {"op": "game.set", "field": "play", "value": play},
        {"op": "game.set", "field": "tickLimit", "value": 20000},
        {"op": "terrain.configure", "value": {"form": "flat", "water": "dry"}},
        {"op": "set", "entity": "camera", "component": "Transform", "field": "translation", "value": [-9, 7, 11]},
        {"op": "set", "entity": "camera", "component": "Camera", "field": "target", "value": [0, 1, 0]},
        {"op": "create", "id": "hero", "at": [0, 0.9, 0], "components": {
            "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}},
            "Driver": {}, "Visual": {"kind": "capsule", "size": [0.6, 1.8, 0.6], "color": "#E04A2F"}}},
        {"op": "create", "id": "well", "at": [6, 0.5, -5], "components": {
            "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [1, 0.5, 1]}},
            "Visual": {"kind": "cylinder", "size": [2, 1, 2], "color": "#7A7F88"}}},
        {"op": "prefab.define", "prefab": "crate", "components": solid([0.6, 0.6, 0.6], "#A0703C", 0.6)},
        {"op": "prefab.define", "prefab": "pillar", "components": pillar},
        {"op": "prefab.define", "prefab": "cart", "components": {**solid([0.6, 0.5, 1.1], "#2F7FC8", 0.5, False), "Driver": {}}},
        {"op": "script.set", "id": "game", "source": SCRIPT_FORMAT % json.dumps(goal)},
        {"op": "level.configure", "value": {"version": 1, "initial": "start", "shared": ["camera", "hero"],
                                             "references": ["hero"], "scenes": {"start": {}}, "cells": cells}},
    ]
    return ops


def author(project):
    c = project.call
    rev = c("scene.patch", base=c("session.attach")["revision"], ops=stream_operations(), requestKey="atlas")["revision"]
    started = time.perf_counter()
    layout = c("level.inspect")
    inspectMs = (time.perf_counter() - started) * 1000
    assert layout["stream"] and layout["cells"] == WIDTH * WIDTH, layout["cells"]
    opening = layout["opening"]
    assert {r["name"] for r in opening["live"]} >= {"start"}
    assert all(r["reason"] in ("near", "retained") for r in opening["live"])
    page = c("level.inspect", limit=5)
    assert page["catalog"]["total"] == WIDTH * WIDTH and page["catalog"]["truncated"]
    far = c("level.inspect", id="c%d_0_%d" % tuple(GOAL[::2]), at=[0, 0, 0])
    assert far["entities"] >= 3 and far["live"]["live"]
    members = c("level.members", id="c%d_0_%d" % tuple(GOAL[::2]))
    assert all(r["stamped"] for r in members["rows"])
    return rev, {"cells": layout["cells"], "opening": len(opening["live"]), "inspectMs": round(inspectMs, 1)}


def simulate(project, rev):
    c = project.call
    run = c("run.start", revision=rev, seat=0, requestKey="start")["run"]
    tick, samples, seen = 0, [], set()
    while tick < 6000:
        started = time.perf_counter()
        c("run.step", run=run, expectedTick=tick, ticks=300, requestKey="go%d" % tick)
        elapsed = time.perf_counter() - started
        tick += 300
        play = c("play.inspect", run=run)
        s = play["state"]
        stream = play["level"]["stream"]
        seen.add(s["cell"])
        # Each engine call replays the saved recording before it steps, so
        # it simulates every tick so far.
        samples.append({"tick": tick, "callMs": round(elapsed * 1000), "msPerSimulatedTick": round(elapsed * 1000 / tick, 3), "cell": s["cell"],
                        "live": s["live"], "pending": s["pending"], "rebases": s["rebases"],
                        "status": s["status"], "long": s["long"], "parked": len(stream["parked"])})
        assert play["level"]["id"] == "start"
        if s["status"] == "arrived":
            break
    final = samples[-1]
    assert final["status"] == "arrived", samples
    assert final["cell"] == "c%d_0_%d" % tuple(GOAL[::2])
    assert len(seen) >= 12 and final["rebases"] >= 10, (seen, final)
    cost = [v["msPerSimulatedTick"] for v in samples[3:]]
    return run, {"ticks": tick, "cellsSeen": len(seen), "rebases": final["rebases"], "samples": samples,
                 "msPerSimulatedTick": {"max": max(cost), "mean": round(sum(cost) / len(cost), 3)}}


def film(project, run, ticks):
    """Two frames from the end of the walk. The pillar's file is not there when
    the film starts, and the runner stops when a picture lacks a model of its cells."""
    c = project.call
    end = (ticks - 60) * 24 // 60
    frames = [end - 2, end - 1]
    shot = {"id": "walk", "range": [0, end], "camera": "game"}
    sequence = {"version": 1, "title": "Walk", "aspect": [16, 9], "fps": [24, 1], "shots": [shot]}
    plan = c("film.plan", build=project.build, recording=c("run.recording", run=run)["recording"], sequence=sequence,
             preset="preview", outputs=["png"], frames=frames, width=320, height=180, requestKey="film")["id"]
    ready = project.wait_job(c("film.render", plan=plan, requestKey="render")["id"])
    assert ready["state"] == "succeeded", ready
    pictures = [(project.root / ".engine/films" / plan / f"png/{n:06}.png").read_bytes() for n in frames]
    assert pictures[0] != pictures[1], "the camera follows the walk"
    return {"frames": frames, "bytes": [len(p) for p in pictures]}


def exercise(project, graphical):
    rev, authored = author(project)
    run, travel = simulate(project, rev)
    report = dict(authored=authored, travel=travel)
    out = Path(os.environ.get("STREAM_REPORT", project.temp / "evidence"))
    out.mkdir(parents=True, exist_ok=True)
    if project.client:
        project.export(rev)
        index = json.loads((project.base / "levels.json").read_text())["stream"]
        assert index["cells"] == WIDTH * WIDTH and len(index["pages"]) == (WIDTH // 16) ** 2
        scenery = json.loads((project.base / "scenery.json").read_text())
        own = [m["page"] for m in scenery["visuals"]["models"] if m.get("page")]
        assert len(own) == 1, own
        report["model"] = next(p["bytes"] for p in scenery["pages"] if p["id"] == own[0])
        packages = list((project.base / "stream" / "cells").glob("*.json"))
        pages = list((project.base / "stream" / "pages").glob("*.json"))
        assert len(packages) == WIDTH * WIDTH and len(pages) == len(index["pages"])
        report["packages"] = {"cells": len(packages), "pages": len(pages),
                              "cellBytes": sum(p.stat().st_size for p in packages),
                              "pageBytes": sum(p.stat().st_size for p in pages)}
        report["ledger"] = project.compare(run)
        report["film"] = film(project, run, travel["ticks"])
    else:
        print("SKIPPED the export and its replay in WebAssembly, pass --client target/client", file=sys.stderr)
    if os.environ.get("STREAM_DIST"):
        shutil.copytree(project.dist, os.environ["STREAM_DIST"], dirs_exist_ok=True)
    if graphical:
        proc = subprocess.run(["node", ROOT / "tests" / "e2e" / "levels_stream_browser.mjs", project.dist, out],
                              env=project.env, text=True, capture_output=True, cwd=ROOT, timeout=600)
        assert not proc.returncode, (proc.stdout[-1200:], proc.stderr[-4000:])
        report["player"] = json.loads(proc.stdout.strip().splitlines()[-1])
    else:
        print("SKIPPED the browser run, pass --client target/client --browser", file=sys.stderr)
    (out / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    return report


if __name__ == "__main__":
    with fixture("stream") as (game, browser):
        print(json.dumps(exercise(game, browser), indent=2))
