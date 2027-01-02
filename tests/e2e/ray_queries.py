"""Traced probe rays in the desktop player: native ray queries against the software walk.

Exports each authored folder (bench-courtyard and v030-showcase when none is named) with `engine export --target native`, plays it in a window
from its own camera with PSYCHOENGINE_RAY_QUERY=on and off, alternating the two in
ROUNDS rounds, and reads the pass timestamps the player keeps in its telemetry. Where the
adapter offers ray queries the hardware run must use them for every placement, draw the
same image as the walk, as closely as two runs of the walk agree, and report no errors. Prints and writes the median indirect and
forward pass times.

Then it plays each folder once more for each step that can fail, with PSYCHOENGINE_RAY_QUERY
set to fail-device, fail-pipeline or fail-build so that the device request, the probe pipeline
or the acceleration structures fail on purpose. Each run must connect, report no errors, report
that the probe rays take the walk and why, and draw the walk's image. Needs `./scripts/build.sh`
and `scripts/native.sh`.

    python3 scripts/author.py tests/fixtures/bench-courtyard.venom --out target/bench-courtyard
    python3 tests/e2e/ray_queries.py target/bench-courtyard target/v030-showcase
"""
from concurrent.futures import ProcessPoolExecutor
import json
from operator import sub
import os
from pathlib import Path
import shutil
import statistics
import struct
import subprocess
import sys
import zlib

ROOT = Path(__file__).resolve().parents[2]
EXE = ".exe" if os.name == "nt" else ""
PLAYER = Path(os.environ.get("DESKTOP_PLAYER") or ROOT/("target/native/psychoengine-player"+EXE))
ENGINE = Path(os.environ.get("ENGINE") or ROOT/("target/release/engine"+EXE)).resolve()
OUT = ROOT/"target/ray-queries"
ROUNDS = int(os.environ.get("ROUNDS", "4"))
SAMPLES = 12
# A Mac's screen gives a window of 1280 x 720 four times as many pixels. Shade as many as elsewhere.
SCALE = .5 if sys.platform == "darwin" else 1
# Each forced failure and the state the player must then report.
FORCED = {"fail-device": "device creation failed", "fail-pipeline": "pipeline failed", "fail-build": "build failed"}


def pixels(path):
    """RGB(A) bytes of an 8-bit PNG."""
    data = Path(path).read_bytes()
    pos, idat = 8, b""
    while pos < len(data):
        n, kind = struct.unpack(">I4s", data[pos:pos+8])
        body = data[pos+8:pos+8+n]
        pos += 12+n
        if kind == b"IHDR":
            w, h, depth, color = struct.unpack(">IIBB", body[:10])
            assert depth == 8
        elif kind == b"IDAT":
            idat += body
    ch = {2: 3, 6: 4}[color]
    raw, stride, out, prev, i = zlib.decompress(idat), w*ch, bytearray(), bytearray(w*ch), 0
    for _ in range(h):
        f, line = raw[i], bytearray(raw[i+1:i+1+stride])
        i += 1+stride
        for x in range(stride):
            a, b, c = line[x-ch] if x >= ch else 0, prev[x], prev[x-ch] if x >= ch else 0
            if f == 1:
                line[x] = (line[x]+a) & 255
            elif f == 2:
                line[x] = (line[x]+b) & 255
            elif f == 3:
                line[x] = (line[x]+(a+b)//2) & 255
            elif f == 4:
                p = a+b-c
                pa, pb, pc = abs(p-a), abs(p-b), abs(p-c)
                line[x] = (line[x]+(a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        out += line
        prev = line
    return w, h, ch, bytes(out)


def every_third(path):
    """Width, height, and the red, green and blue of every third pixel."""
    w, h, ch, data = pixels(path)
    return w, h, [data[c::3*ch] for c in range(3)]


# Reading a capture takes seconds, so each is read once, beside the run that comes after it.
READERS = None
DECODED = {}


def difference(a, b):
    """Mean absolute difference of two captures in 8-bit steps, and the share over 8,
    over every third pixel."""
    (wa, ha, pa), (wb, hb, pb) = DECODED[a].result(), DECODED[b].result()
    assert (wa, ha) == (wb, hb)
    apart = [sum(d) for d in zip(*(map(abs, map(sub, x, y)) for x, y in zip(pa, pb)))]
    return sum(apart)/3/len(apart), sum(d > 3*8 for d in apart)/len(apart)


def play(binary, work, switch=None):
    work.mkdir(parents=True)
    steps = [{"wait": {"frames": 10}}, {"tap": "Enter"}, {"wait": {"phase": "playing"}},
             # Automatic resolution follows the load on the GPU, and the pictures are compared.
             {"command": {"kind": "platform", "name": "resolution", "data": {"scale": SCALE}}}, {"wait": {"frames": 240}}]
    for i in range(SAMPLES):
        steps += [{"wait": {"frames": 15}}, {"inspect": f"t{i}.json"}]
    # Synchronize both runs at the same simulation tick after the 420-frame
    # sampling loop (240 warm-up + 12 * 15), since water and clouds move. The
    # loop spans more ticks where the GPU is shared, so leave room for that.
    steps += [{"wait": {"tick": 1200}}, {"capture": "view.png"}, {"exit": True}]
    (work/"script.json").write_text(json.dumps(steps))
    env = dict(os.environ)
    env.pop("PSYCHOENGINE_RAY_QUERY", None)
    if switch:
        env["PSYCHOENGINE_RAY_QUERY"] = switch
    proc = subprocess.run([str(binary), "--size", "1280x720", "--audio", "null", "--data", str(work/"data"),
                           "--script", str(work/"script.json")], capture_output=True, text=True, timeout=600, cwd=work, env=env)
    assert not proc.returncode, proc.stderr[-4000:]
    DECODED[work/"view.png"] = READERS.submit(every_third, work/"view.png")
    states = [json.loads((work/f"t{i}.json").read_text()) for i in range(SAMPLES)]
    assert states[-1]["tick"] < 1200, "The player ran too slowly to capture every run at one tick"
    rows = {}
    for state in states:
        gpu = state["metrics"]["graphics"].get("gpu") or []
        # Twelve values a frame: its number, the total, then ten passes.
        for r in range(0, len(gpu)-11, 12):
            rows[gpu[r]] = gpu[r:r+12]
    return states[-1], list(rows.values())


def main(folders):
    global READERS
    with ProcessPoolExecutor(2) as READERS:
        compare(folders)


def compare(folders):
    results = {}
    shutil.rmtree(OUT, ignore_errors=True)
    for folder in folders:
        author = json.loads((folder/"author.json").read_text())
        project = Path(author["project"])
        shutil.rmtree(project/"dist/native", ignore_errors=True)
        env = dict(os.environ, ENGINE_NATIVE_PLAYER=str(PLAYER))
        out = json.loads(subprocess.run([str(ENGINE), "export", str(project), "--target", "native", "--output", "dist/native"],
                                        capture_output=True, text=True, env=env, cwd=ROOT, timeout=900, check=True).stdout)
        binary = Path(out["executable"])
        times = {"rayQueries": [], "walk": []}
        last = {}
        for k in range(ROUNDS):
            for name in (["rayQueries", "walk"] if k % 2 == 0 else ["walk", "rayQueries"]):
                state, rows = play(binary, OUT/f"{project.name}-{name}-{k}", "off" if name == "walk" else "on")
                assert not state["errors"], state["errors"]
                times[name] += rows
                last[name] = state["metrics"]["graphics"]
        hardware, walk = last["rayQueries"], last["walk"]
        assert walk["device"]["rayQueries"] is False and walk["meshTracing"].get("rayQueries") is None
        offered = hardware["device"]["rayQueries"]
        assert hardware["device"]["rayQueryPath"]["state"] == ("in use" if offered else "not offered"), hardware["device"]
        assert walk["device"]["rayQueryPath"]["state"] == ("switched off" if offered else "not offered"), walk["device"]
        ok = lambda x: isinstance(x, (int, float)) and x > 0
        median = lambda rows, i: statistics.median([r[i] for r in rows if ok(r[i])])
        summary = {name: {"frames": len(rows), "indirectMs": median(rows, 5), "forwardMs": median(rows, 6), "frameMs": median(rows, 1)}
                   for name, rows in times.items()}
        # Runs of either path settle in slightly different states, so pair each
        # path's closest captures: hardware against walk, and walk against walk.
        shot = lambda name, k: OUT/f"{project.name}-{name}-{k}/view.png"
        mean, share = min(difference(shot("rayQueries", k), shot("walk", j)) for k in range(ROUNDS) for j in range(ROUNDS))
        floor = min((difference(shot("walk", k), shot("walk", j)) for k in range(ROUNDS) for j in range(k)), default=(0., 0.))
        summary["parity"] = {"meanDifference": mean, "shareOver8": share, "walkAgainstWalk": {"meanDifference": floor[0], "shareOver8": floor[1]}}
        forced = {}
        for switch, expected in FORCED.items():
            # One run in about ten settles further from the others. One that draws something else does so each time.
            for k in range(ROUNDS):
                state, _ = play(binary, OUT/f"{project.name}-{switch}-{k}", switch)
                assert not state["errors"], (switch, state["errors"])
                graphics = state["metrics"]["graphics"]
                device, path = graphics["device"], graphics["device"]["rayQueryPath"]
                assert device["rayQueries"] is False and graphics["meshTracing"].get("rayQueries") is None, (switch, device)
                assert path["path"] == "walk", (switch, path)
                if offered:
                    assert path["state"] == expected and path["reason"], (switch, path)
                forced_mean, forced_share = min(difference(shot(switch, k), shot("walk", j)) for j in range(ROUNDS))
                forced[switch] = {"path": path, "runs": k + 1, "meanDifference": forced_mean, "shareOver8": forced_share}
                close = forced_mean < 2*floor[0]+.5 and forced_share < 2*floor[1]+.01
                if close:
                    break
            assert close, (switch, forced[switch], summary["parity"])
        summary["forced"] = forced
        summary["built"] = hardware["meshTracing"].get("rayQueries")
        summary["scene"] = hardware["meshTracing"]["scene"]
        results[project.name] = summary
        print(project.name, json.dumps(summary))
        if offered:
            scene, built = summary["scene"], summary["built"]
            assert built and not built["reason"], built
            assert (built["instances"], built["triangles"]) == (scene["instances"], scene["triangles"]), (built, scene)
            # The same scene through either path: as close as two runs of the walk.
            assert mean < 2*floor[0]+.5 and share < 2*floor[1]+.01, summary["parity"]
        else:
            print("The adapter offers no ray queries; both runs used the walk.")
    (OUT/"ray-queries.json").write_text(json.dumps(results, indent=2))
    print("Passed native ray queries against the walk, and the walk after each forced failure")


if __name__ == "__main__":
    if sys.argv[1:]:
        main([Path(name) for name in sys.argv[1:]])
    else:
        from authored_scene import authored
        with authored("bench-courtyard") as courtyard, authored("v030-showcase") as showcase:
            main([courtyard, showcase])
