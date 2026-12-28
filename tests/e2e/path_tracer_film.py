"""Path-traced film: the same frames each time, movement that the noise filter
does not smear, passes that add up to the frame, progress inside a frame, going
on after a stop, and a fresh player when the one at work is gone.

A skinned bar bends for half a second before a camera, in the fixture of
tests/e2e/path_tracer.py. The authoring player draws the frames: build it with
scripts/native.sh, or name one in PSYCHOENGINE_PLAYER_BIN. The build that is
filmed holds the web player in target/client, so run scripts/wasm.sh first.
Takes about two minutes.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import await_build, root  # noqa: E402
from geometry_pool import read_png  # noqa: E402
from path_tracer import Studio  # noqa: E402

SIZE = dict(width=320, height=180)


class Film:
    def __init__(self, s):
        c = self.client = s.client
        self.folder = s.out / "project/.engine/films"
        job = await_build(c, c("build.create", revision=s.revision, requestKey="build"), 900)
        assert job["state"] == "succeeded", str(job)[:1200]
        run = c("run.start", revision=s.revision, requestKey="run")["run"]
        c("run.step", run=run, expectedTick=0, ticks=60, requestKey="step")
        self.given = dict(build=job["build"], recording=c("run.recording", run=run)["recording"])
        self.plans = 0

    def plan(self, frames, shutter=360, passes=(), outputs=("png",), untraced=False, **trace):
        self.plans += 1
        shot = dict(id="bend", range=[0, 24], tracks=dict(eye=[6, 1.2, 700.5], target=[0, 1.2, 700.5], focalMm=40))
        sequence = dict(version=1, title="Bend", sensorMm=36, aspect=[16, 9], fps=[24, 1], shutter=shutter, shots=[shot])
        return self.client("film.plan", requestKey=f"plan{self.plans}", preset="review", outputs=list(outputs), passes=list(passes), frames=frames,
                           sequence=sequence, **({} if untraced else dict(pathTrace=trace)), **SIZE, **self.given)["id"]

    def render(self, plan, op="film.render"):
        self.plans += 1
        job = await_build(self.client, self.client(op, plan=plan, requestKey=f"render{self.plans}"), 900)
        assert job["state"] == "succeeded", str(job)[:1200]
        return job["result"]

    def picture(self, plan, frame, name=None):
        path = self.folder / plan / f"png/{frame:06}.png"
        if name:
            shutil.copy(path, self.folder.parents[2] / f"{name}.png")
        width, height, n, rows = read_png(path)
        return [[row[x * n:x * n + 3] for x in range(width)] for row in rows]


def read_exr(path):
    """The channels of a ZIP-compressed OpenEXR picture, each a list of numbers."""
    raw = path.read_bytes()
    assert struct.unpack_from("<2I", raw) == (20000630, 2), path
    at, head = 8, {}

    def word():
        nonlocal at
        end = raw.index(b"\0", at)
        text, at = raw[at:end].decode(), end + 1
        return text

    while name := word():
        word()
        size = struct.unpack_from("<i", raw, at)[0]
        head[name], at = raw[at + 4:at + 4 + size], at + 4 + size
    x0, y0, x1, y1 = struct.unpack("<4i", head["dataWindow"])
    width, height = x1 - x0 + 1, y1 - y0 + 1
    kinds, rest = [], head["channels"]
    while rest != b"\0":
        name, rest = rest.split(b"\0", 1)
        kinds.append((name.decode(), {0: "I", 1: "e", 2: "f"}[struct.unpack_from("<i", rest)[0]]))
        rest = rest[16:]
    assert head["compression"] == b"\3", head["compression"]
    out = {name: [] for name, _ in kinds}
    wide = sum(width * struct.calcsize(k) for _, k in kinds)
    for start in struct.unpack_from(f"<{-(-height // 16)}Q", raw, at):
        y, size = struct.unpack_from("<2i", raw, start)
        lines = min(16, height - y)
        block = raw[start + 8:start + 8 + size]
        if size < wide * lines:
            coded = bytearray(zlib.decompress(block))
            for i in range(1, len(coded)):
                coded[i] = (coded[i - 1] + coded[i] - 128) & 255
            block = bytearray(len(coded))
            block[::2], block[1::2] = coded[:(len(coded) + 1) // 2], coded[(len(coded) + 1) // 2:]
        spot = 0
        for _ in range(lines):
            for name, kind in kinds:
                out[name] += struct.unpack_from(f"<{width}{kind}", block, spot)
                spot += width * struct.calcsize(kind)
    return out


def film_players(project):
    """Process ids of the players that trace a film of this project."""
    command = ["ps", "-axo", "pid=,command="]
    if os.name == "nt":
        command = ["powershell", "-NoProfile", "-Command", "[Console]::OutputEncoding = [Text.Encoding]::UTF8; Get-CimInstance Win32_Process"
                   " -Filter \"Name = 'psychoengine-player.exe'\" | ForEach-Object { \"$($_.ProcessId) $($_.CommandLine)\" }"]
    rows = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", check=True).stdout.splitlines()
    # Windows quotes a path with spaces.
    return [int(row.split()[0]) for row in rows if "--film-worker " + str(project) in row.replace('"', "")]


def apart(a, b):
    """Root mean square difference of two pictures, of 255."""
    total = sum((p - q)**2 for r, s in zip(a, b) for v, w in zip(r, s) for p, q in zip(v, w))
    return (total / (3 * len(a) * len(a[0])))**.5


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    out = args.out or Path(tempfile.mkdtemp(prefix="path-tracer-film-"))
    out.mkdir(parents=True, exist_ok=True)
    print("Pictures in", out)
    s = Studio(args.engine.resolve(), out.resolve())
    s.client.env.setdefault("ENGINE_CINEMA_CLIENT", str(root / "target/client"))
    try:
        film = Film(s)
        frame = 5
        # The clip is at its fastest here. A still shutter shows how far it moves.
        clean = film.plan([frame], samples=2048, bounces=2)
        rough = film.plan([frame], samples=64, bounces=2)
        filtered = film.plan([frame], samples=64, bounces=2, denoise=True)
        still = film.plan([frame], shutter=0, samples=512, bounces=2)
        for plan in (clean, rough, still):
            assert film.render(plan)["pathTrace"]["notTraced"] == []
        film.render(filtered)
        shown = {k: film.picture(p, frame, k) for k, p in dict(clean=clean, rough=rough, filtered=filtered, still=still).items()}
        off = {k: round(apart(v, shown["clean"]), 3) for k, v in shown.items()}
        print("difference from the clean frame, of 255:", off)
        assert off["still"] > 3 * off["filtered"], "the bar must blur as it moves"
        assert off["filtered"] < off["rough"], "the filter must bring the frame closer to the clean one"

        # The same settings give the same frame in another plan of the same take.
        wanted = film.picture(filtered, frame)
        shutil.rmtree(film.folder / filtered)
        again = film.plan([frame], samples=64, bounces=2, denoise=True)
        film.render(again)
        # On Vulkan the noise filter gives one of two results, a last digit apart.
        off = [abs(p - q) for r, s in zip(film.picture(again, frame), wanted) for v, w in zip(r, s) for p, q in zip(v, w) if p != q]
        assert max(off, default=0) <= 1 and len(off) <= 12, f"{len(off)} values differ, by up to {max(off)} of 255"

        # The parts of the light add up to the frame, moments, lens and all. Data
        # is what one ray through the middle of each pixel meets.
        asked = ["emission", "direct", "indirect", "depth", "normals", "geomNormals", "position", "uv", "albedo", "roughness", "metallic", "ids",
                 "materialId", "motion"]
        plan = film.plan([0, frame], passes=asked, outputs=["exr"], samples=64, bounces=3)
        report = film.render(plan)
        kept = film.folder / plan
        whole = read_exr(kept / f"exr/{frame:06}.exr")
        named = dict(normals="normal", ids="objectId")
        data = {p: read_exr(kept / f"passes/{named.get(p, p)}/{frame:06}.exr") for p in asked}
        off = [abs(sum(data[p][c][i] for p in asked[:3]) - v) / max(v, .01) for c in "RGB" for i, v in enumerate(whole[c])]
        print(f"the parts of the light add up to the frame within {max(off):.5f}")
        assert max(off) < .004 and all(max(data[p]["G"]) > 0 for p in ("direct", "indirect")), max(off)
        rows = json.loads((kept / f"frames/{frame:06}.json").read_text())["reports"]
        assert rows["direct"]["draws"] == rows["position"]["draws"] == 0, "a kept pass must not be drawn again"
        far, spot, up = data["depth"]["Z"], data["position"], data["geomNormals"]
        met = [i for i, z in enumerate(far) if z > 0]
        # The camera looks along -X from x = 6.
        assert met and max(abs(6 - spot["X"][i] - far[i]) for i in met) < .002
        assert max(abs(sum(up[c][i]**2 for c in "XYZ") - 1) for i in met) < .001
        assert all(data["ids"]["ID"][i] and data["materialId"]["ID"][i] for i in met)
        assert set(data["uv"]) == {"U", "V"} and set(data["roughness"]) == {"Y"} and set(data["motion"]) == {"X", "Y"}
        # The first exposure is a cut. At frame 5, the stationary camera
        # sees the upper end of the bar moving down and to the left.
        first = read_exr(kept / "passes/motion/000000.exr")
        assert set(first) == {"X", "Y"} and not any(first["X"]) and not any(first["Y"])
        dx, dy = data["motion"]["X"], data["motion"]["Y"]
        moving = [i for i in met if dx[i] < -1 and dy[i] > 1]
        assert len(moving) > 1000 and min(dx) < -10 and max(dy) > 10, (len(moving), min(dx), max(dy))
        for wrong, trace in (["specular"], dict(samples=8)), (["position"], None):
            try:
                film.plan([frame], passes=wrong, **(trace or {}), untraced=trace is None)
            except RuntimeError as e:
                assert "pathTrace" in str(e) or "path-traced" in str(e), e
            else:
                raise AssertionError(f"accepted {wrong}")

        # Stop in the third frame, then go on: finished frames stay.
        c, plan = film.client, film.plan([2, 3, 4, 5], samples=1024, bounces=4)
        job = c("film.render", plan=plan, requestKey="stopped")["id"]
        inside, until = set(), time.monotonic() + 300
        while time.monotonic() < until:
            state = c("job.status", job=job)
            assert state["state"] in ("queued", "running"), str(state)[:1200]
            progress = state.get("progress") or {}
            if progress.get("traced"):
                inside.add((progress["completed"], *progress["traced"]))
            if progress.get("completed", 0) >= 2:
                break
            time.sleep(.2)
        c("job.cancel", job=job, requestKey="stop")
        while (state := c("job.status", job=job)["state"]) in ("queued", "running"):
            time.sleep(.2)
        assert state == "cancelled" and inside, (state, inside)
        result = film.render(plan, "film.resume")
        print("told inside a frame:", sorted(inside)[:4], "kept", result["reusedFrames"], "rendered", result["renderedFrames"])
        assert result["reusedFrames"] >= 2 and result["reusedFrames"] + result["renderedFrames"] == 4

        # The player ends in the middle of a frame. The film does not notice.
        plan = film.plan([4], samples=1024, bounces=4)
        film.render(plan)
        whole = film.picture(plan, 4)
        shutil.rmtree(film.folder / plan)
        plan = film.plan([4], samples=1024, bounces=4)
        job = c("film.render", plan=plan, requestKey="hurt")["id"]
        players, ended, until = [], [], time.monotonic() + 300
        while time.monotonic() < until:
            state = c("job.status", job=job)
            assert state["state"] in ("queued", "running"), str(state)[:1200]
            if not players:
                # Listing them takes Windows longer than a fast card needs for the frame, so do it early.
                players = film_players(film.folder.parents[1].resolve())
            elif (state.get("progress") or {}).get("traced"):
                ended = players
                assert len(ended) == 1, ended
                os.kill(ended[0], getattr(signal, "SIGKILL", signal.SIGTERM))  # Windows ends it at once for either.
                break
            time.sleep(.1)
        job = await_build(c, dict(id=job, state="running"), 900)
        assert ended and job["state"] == "succeeded", str(job)[:1200]
        profile = json.loads((film.folder / plan / "manifest.json").read_text())["profile"]
        assert profile["playerRestarts"] == 1 and profile["browserBatches"] == 0, profile
        assert film.picture(plan, 4) == whole, "a frame must not depend on which player drew it"
        assert film_players(film.folder.parents[1].resolve()) == []
    finally:
        s.client("session.close", requestKey="close")
    print("path-traced film passed")


if __name__ == "__main__":
    main()
