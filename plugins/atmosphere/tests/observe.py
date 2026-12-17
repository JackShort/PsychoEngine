"""Reopen a sealed build for a live inspection or an offline camera proof.

Use after browser.py. Both paths use public SDK commands. They require a
WebGPU browser and an engine with development and/or cinema support.
"""
import argparse
from base64 import b64decode
from hashlib import sha256
import json
import os
from pathlib import Path
import struct
import subprocess
from time import monotonic, sleep
from uuid import uuid4


class Inspection:
    def __init__(self, folder, label):
        self.folder = folder.resolve()
        self.receipt = json.loads((self.folder / (label + ".json")).read_text())
        self.settings = {**os.environ, "ENGINE_STATE": str(self.folder / "state")}
        self.settings.pop("ENGINE_SOCKET", None)
        self.prefix = "observation/" + uuid4().hex + "/"
        self.dest = self.folder / label
        self.dest.mkdir(exist_ok=True)

    def call(self, name, key=None, **args):
        if key:
            args["requestKey"] = self.prefix + key
        args["session"] = self.receipt["session"]
        cmd = [self.settings["ENGINE"], name, "-"]
        proc = subprocess.run(cmd, cwd=self.folder, env=self.settings, capture_output=True,
                              input=json.dumps(args), text=True, timeout=360)
        if proc.returncode:
            raise RuntimeError((name, proc.stdout[:1700], proc.stderr[:500]))
        return json.loads(proc.stdout)

    def write(self, name, data):
        (self.dest / (name + ".json")).write_text(json.dumps(data, indent=2) + "\n")

    def image(self, name, item):
        if isinstance(item, str):
            item = self.call("artifact.read", id=item, offset=0, bytes=16)
        data = bytearray()
        while len(data) < item["bytes"]:
            result = self.call("artifact.read", id=item["id"], offset=len(data), bytes=262144)
            chunk = b64decode(result["data"])
            if not chunk:
                raise IOError("Incomplete screenshot artifact")
            data.extend(chunk)
        assert data.startswith(b"\x89PNG") and len(data) == item["bytes"]
        (self.dest / (name + ".png")).write_bytes(data)
        return sha256(data).hexdigest()

    def cinema(self, flight=False):
        source = self.receipt["flight"] if flight else self.receipt
        take = source["recording"]
        ticks = [112, 436, 690] if flight else [2, 540, 602, 1202]
        stem = "flight" if flight else "weather"
        # 30 fps, first shot offset by one simulation tick. An exposure center
        # then matches exactly one of the recorded even ticks, with no smear.
        plan = dict(version=1, title="Crossing" if flight else "Weather study",
                    fps=[30, 1], sensorMm=36, aspect=[16, 9], shutter=0,
                    shots=[dict(id=stem, range=[0, ticks[-1] // 2],
                                camera="game", startTick=1)])
        params = dict(build=self.receipt["build"], recording=take, sequence=plan,
                      frames=[tick // 2 - 1 for tick in ticks], width=960, height=540)
        sample = self.call("sequence.sample", **params)
        self.write(stem + "-camera", sample)
        observed = [row["views"][0]["camera"]["takeTick"] for row in sample["rows"]]
        assert observed == ticks, (observed, ticks)
        preview = self.call("film.preview", stem + "/offline", **params, temporal=1, spatial=2,
                            contactSheet=dict(columns=2, width=480, labels=["frame", "shot"]))
        self.write(stem + "-preview", preview)
        picture = self.image(stem + "-offline", preview["artifact"])
        audit = self.call("film.replay", plan=preview["plan"], limit=0)
        assert audit["valid"] and audit["compared"] == take["ticks"] + 1
        assert audit["stateHash"] == preview["stateHash"] == sample["stateHash"]
        self.write(stem + "-replay", dict(audit=audit, ticks=ticks, sheetSha256=picture))
        print(stem, "cinema", preview["plan"], "ticks", observed, "replayed", audit["compared"], flush=True)

    def live(self):
        build = self.receipt["build"]
        opened = self.call("runtime.open", "open", build=build, width=1280, height=720, controls=True)
        instance = opened["instance"]
        captured = []
        active = self.receipt["tag"] == "active"
        try:
            link = self.call("runtime.attach", "link", instance=instance)
            assert link["access"] == "read"
            watch = link["attachment"]
            control = self.call("runtime.attach", "control", instance=instance, access="control")["attachment"]
            self.call("runtime.subscribe", "observe", attachment=watch, profile=True)
            self.call("runtime.input", "enter", attachment=control,
                      actions=[dict(type="press", key="Enter")])
            ranges = [dict(plugin="atmosphere", resource=name, x=0, y=0, width=w, height=1)
                      for name, w in [("storm", 96), ("stormReceivers", 192), ("stormStats", 128)]]
            for i, tick in enumerate([45, 535]):
                deadline = monotonic() + 70
                while monotonic() < deadline:
                    q = self.call("runtime.query", attachment=watch, parts=["gameplay"])
                    if q["stamp"]["tick"] >= tick:
                        break
                    sleep(.17)
                else:
                    raise AssertionError(("live game stopped", q["stamp"]))
                parts = ["gameplay", "camera", "passes", "renderer", "input", "ui", "memory", "audio"]
                cap = self.call("runtime.capture", "frame" + str(i), attachment=watch, parts=parts,
                                hdrPoints=[[.24, .5], [.5, .53]], gpuRanges=ranges if active else [])
                self.write("live-" + str(i), cap)
                stamp = cap["stamp"]
                game = cap["gameplay"]
                assert cap["instance"] == instance and cap["build"] == build
                assert stamp["tick"] == game["tick"] == cap["viewTick"]
                assert stamp["gpuFrame"] == cap["renderer"]["frame"] == cap["hdr"]["gpuFrame"]
                assert stamp["gpuFrame"] == cap["passes"]["graph"]["frame"]
                assert cap["presentation"]["stamp"]["frame"] == stamp["frame"]
                png = self.image("live-" + str(i), cap["artifact"])
                captured.append(dict(stamp=stamp, sha256=png, game=game["state"], digest=game["digest"]))
                if active:
                    ranges0 = {r["resource"]: r for r in cap["gpuRanges"]}
                    for request in ranges:
                        gpu = ranges0[request["resource"]]
                        assert gpu["gpuFrame"] == stamp["gpuFrame"] and gpu["tick"] == stamp["tick"]
                    header = struct.unpack("<24f", b64decode(ranges0["storm"]["data"]))
                    receivers = struct.unpack("<48f", b64decode(ranges0["stormReceivers"]["data"]))
                    assert header[3] == stamp["tick"] and header[10] == 3
                    assert game["state"]["reading"]["tick"] == stamp["tick"] - 1
                    for offset, key in [(4, "wetness"), (5, "standing"), (6, "snowCover")]:
                        assert abs(receivers[offset] - game["state"]["storm"][key]) < .0001
                    assert receivers[39] == 1 and receivers[41:44] == (0, 0, 0)
                print("live capture", stamp["tick"], stamp["gpuFrame"], flush=True)
            self.call("runtime.detach", "detach", attachment=watch)
            self.call("runtime.input", "move", attachment=control, actions=[
                dict(type="down", key="f"), dict(type="wait", ms=120), dict(type="up", key="f")])
            again = self.call("runtime.attach", "again", instance=instance)
            fresh = self.call("runtime.query", attachment=again["attachment"], parts=["gameplay", "camera"])
            assert fresh["instance"] == instance and fresh["stamp"]["tick"] > captured[-1]["stamp"]["tick"]
            assert fresh["gameplay"]["state"]["flight"] > 0
            native = self.call("run.start", "reference", build=build, seat=0)["run"]
            previous = 0
            for frame in captured:
                tick = frame["stamp"]["tick"]
                row = self.call("run.step", "verify/" + str(tick), run=native, expectedTick=previous,
                                ticks=tick - previous)
                state = self.call("play.inspect", run=native)["state"]
                frame["nativeDigest"] = row["digest"]
                frame["sameReadings"] = state == frame["game"]
                previous = tick
            self.write("live", dict(instance=instance, build=build, frames=captured, reconnect=fresh))
            assert all(f["sameReadings"] and f["nativeDigest"] == f["digest"] for f in captured)
        finally:
            self.call("runtime.close", "close", instance=instance)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--tag", default="active")
    parser.add_argument("checks", nargs="+", choices=["live", "cinema", "flight"])
    options = parser.parse_args()
    session = Inspection(options.folder, options.tag)
    for check in options.checks:
        if check == "live":
            session.live()
        else:
            session.cinema(check == "flight")
