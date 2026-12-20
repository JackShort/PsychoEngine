"""Correlate the nine installed simulations with the same development renderer.

Use --prepare to stage once. Use --resume with a new evidence directory to
observe a fresh instance of the saved build. All changes stay in that job.
"""
from pathlib import Path
import argparse
import base64
import hashlib
import json
import math
import os
import struct
import subprocess
import uuid
from compose import ALL, assemble, gb, stage

PROBES = [
    ("atmosphere", "sample", dict(point=[0, 2, 0])),
    ("character-animation", "presentation", dict(actor="guide")),
    ("cloth", "inspect", dict(target="pennant")),
    ("crowds", "inspect", dict(group=1)),
    ("destruction", "handoff", dict(target="gate")),
    ("fluids", "volume", dict(region=2)),
    ("ocean", "surface", dict(point=[5, 0, 3])),
    ("vegetation", "status", {}),
    ("vehicles", "telemetry", dict(target="launch")),
]
QUERIES = [dict(plugin=p, method=m, args=a) for p, m, a in PROBES]


def prepare(out):
    out.mkdir(parents=True)
    p = gb.Project(out, "pier")
    rev = stage(p)
    lock = p.call("plugin.package.list")["lock"]
    assert set(lock) == set(ALL)
    for name in ALL:
        assert assemble.package_inputs(p, name)["sha256"] == lock[name]["sha256"]
    p.export(rev)
    gb.write(out / "selection.json", dict(build=p.build, revision=rev, lock=lock))
    print("Sealed", p.build, rev, flush=True)
    return p, p.build


class Resume(gb.Project):
    """Open only a prior proof created by prepare()."""
    def __init__(self, out):
        receipt = json.loads((out / "selection.json").read_text())
        self.temp, self.binary = out, gb.cli()
        self.env = dict(os.environ, ENGINE_STATE=str(out / "state"))
        self.env.pop("ENGINE_SOCKET", None)
        self.root, self.session = out / "pier", None
        opened = self.call("session.open", project=str(self.root), branch="main",
                           capabilities=["read", "execute"], requestKey="resume-" + uuid.uuid4().hex)
        self.session, self.build = opened["session"], receipt["build"]
        assert opened["revision"] == receipt["revision"]
        assert self.call("plugin.package.list")["lock"] == receipt["lock"]
        self.call("build.verify", build=self.build)
def mcp(p, tool, args):
    msg = dict(jsonrpc="2.0", id=1, method="tools/call",
               params=dict(name="runtime_" + tool, arguments=dict(args, session=p.session)))
    process = subprocess.run([p.binary, "mcp", "--tools", "runtime"], cwd=p.temp,
                             env=p.env, input=json.dumps(msg) + "\n", capture_output=True,
                             check=True, text=True, timeout=90)
    result = json.loads(process.stdout)["result"]
    assert not result["isError"], str(result)[:320]
    return result["structuredContent"]


def proof(p, build, out):
    key = uuid.uuid4().hex + "/"
    out.mkdir(parents=True)

    def action(op, label, **kwargs):
        return p.call("runtime." + op, requestKey=key + label, **kwargs)

    instance = action("open", "open", build=build, controls=True, width=960, height=540)["instance"]

    def args(link):
        return dict(attachment=link, hdrPoints=[[.5, .5], [.25, .75], [.82, .62]],
                    parts=["gameplay", "input", "renderer", "passes", "camera", "memory"],
                    extensionQueries=QUERIES,
                    gpuRanges=[dict(plugin="ocean", resource="sea", x=0, y=0, width=160, height=1)])

    def image(shot, label):
        ref = shot["artifact"]
        assert ref["kind"] == "image/png"
        path = out / (label + ".png")
        with path.open("wb") as dst:
            offset = 0
            while offset is not None:
                part = p.call("artifact.read", id=ref["id"], offset=offset, bytes=262144)
                dst.write(base64.b64decode(part["data"], validate=True))
                offset = part["next"]
        return dict(path=path.name, sha256=hashlib.sha256(path.read_bytes()).hexdigest())
    def sample(data, label):
        assert data["instance"] == instance and data["build"] == build
        stamp = data["stamp"]
        frame = stamp["gpuFrame"]
        tick = stamp["tick"]
        graph = data["renderer"]["extensions"]
        queries = data["extensionQueries"]
        state = data["gameplay"]["state"]
        record = dict(stamp=stamp, presentation=data.get("presentation"), state=state,
                      queries=queries, passes=graph["packages"], input=data["input"],
                      memory=data["memory"], camera=data["camera"], hdr=data["hdr"])
        if data.get("artifact"):
            assert data["presentation"]["stamp"]["frame"] == stamp["frame"]
            record["image"] = image(data, label)
        gb.write(out / (label + ".json"), record)
        assert graph["frame"] == data["hdr"]["gpuFrame"] == data["passes"]["graph"]["frame"] == frame
        assert queries["tick"] == graph["tick"] == data["gameplay"]["tick"] == tick
        assert len(queries["rows"]) == len(QUERIES) == len(ALL)
        assert all(r["tick"] == tick for r in queries["rows"])
        for sent, row in zip(QUERIES, queries["rows"]):
            assert row["plugin"] == sent["plugin"] and row["method"] == sent["method"]
        reads = {r["plugin"]: r["value"] for r in queries["rows"]}
        assert reads.keys() == set(ALL)
        assert not state["issues"] and state["tick"] == tick
        pose = reads["character-animation"]
        assert pose["written"] == 16 and pose["solvedTick"] == tick, (tick, pose)
        assert reads["crowds"]["members"] == 8 and reads["cloth"]["ready"]
        assert reads["vegetation"]["plots"] == 1
        assert reads["destruction"]["available"] and reads["fluids"]["found"]
        assert reads["atmosphere"]["active"] and reads["ocean"]["wet"]
        assert reads["vehicles"]["tick"] == tick
        for package in ("atmosphere", "cloth", "vegetation", "crowds"):
            assert reads[package]["tick"] == tick, (package, reads[package]["tick"], tick)
        rows = sorted((row["order"], row["name"]) for p in graph["packages"]
                      for row in p["passes"] if row["executed"])
        labels = [n for n in data["passes"]["names"] if n.startswith("plugin.") and ".copy." not in n]
        assert labels == [name for _, name in rows]
        ocean, = data["gpuRanges"]
        assert ocean["tick"] == tick and ocean["gpuFrame"] == frame
        values = struct.unpack("<40f", base64.b64decode(ocean["data"], validate=True))
        assert abs(values[1] - tick / 60) < 1e-4 and values[20] == 1
        assert all(math.isfinite(v) for v in values[0:6])
        print(label, tick, frame, state.get("requests", 0), state["wind"], len(rows), flush=True)
        return dict(frame=frame, tick=tick, wind=state["wind"], mean=reads["atmosphere"]["mean"],
                    requests=state.get("requests", 0), backwind=state.get("backwind", False),
                    changed=state.get("change", 0), fuel=sum(x["cost"]["fuel"] for x in queries["rows"]),
                    image=record.get("image"), passes=len(rows), waterSeconds=values[1],
                    sail=reads["cloth"]["reaction"], foliageDay=reads["vegetation"]["day"])

    try:
        active = p.call("runtime.list")["instances"]
        assert any(x["instance"] == instance and x["state"] == "running" for x in active)
        reader = action("attach", "reader", instance=instance)
        assert reader["access"] == "read"
        link = reader["attachment"]
        begin = [dict(type="press", key="Enter"), dict(type="wait", ms=410)]
        action("input", "denied", attachment=link, actions=begin, reject="runtime_read_only")
        control = action("attach", "player", instance=instance, access="control")["attachment"]
        action("subscribe", "watch", attachment=link, entities=["launch", "pennant"])
        action("input", "enter", attachment=control, actions=begin)
        now = p.call("script.run", input=args(link), requestKey=key + "snapshot",
                     source='return await call("runtime.query",ctx.input)')["result"]
        start = sample(now, "psychoscript")
        a = sample(action("capture", "initial", **args(link)), "before")
        gust = [dict(type="press", key="KeyG"), dict(type="wait", ms=480)]
        issued = action("input", "shift", attachment=control, actions=gust)
        assert issued == action("input", "shift", attachment=control, actions=gust)
        b = sample(mcp(p, "capture", dict(args(link), requestKey=key + "changed")), "shift")
        inputs = p.call("runtime.poll", attachment=link, mode="inputs")
        press, = [r for r in inputs["rows"] if r.get("key") == "KeyG" and r["kind"] == "keydown"]
        stream = p.call("runtime.poll", attachment=link, after=press["before"], limit=128)
        gb.write(out / "input.json", dict(inputs=inputs, frames=stream))
        assert stream["state"] == "matched" and not stream["gap"]
        assert a["requests"] == 0 and b["requests"] == 1 and b["backwind"]
        assert a["tick"] < b["changed"] <= b["tick"], (a, b)
        accepted = [r for r in stream["rows"] if r.get("input", {}).get("gust") == 1
                    and r["prior"] < b["changed"] <= r["tick"]]
        assert accepted and press["priorTick"] < b["changed"]
        changed = accepted[0]
        # A frame can be superseded. Count the first subsequent frame
        # that the presentation observer actually reported, including itself.
        shown = next(r for r in stream["rows"] if r["frame"] >= changed["frame"]
                     and r.get("presentedBy") and not r["superseded"])
        assert press["arrival"] <= shown["presentedBy"] and shown["tick"] >= b["changed"]
        assert a["mean"][0] > 0 and b["mean"][0] < 0
        for i, token in enumerate((link, control)):
            end = action("detach", "detach-" + str(i), attachment=token)
            assert end["detached"]
        again = mcp(p, "attach", dict(instance=instance, requestKey=key + "again"))
        assert again["instance"] == instance and again["build"] == build
        c = sample(action("capture", "resume", **args(again["attachment"])), "reconnect")
        assert c["requests"] == b["requests"] and c["changed"] == b["changed"]
        assert c["tick"] > end["status"]["tick"] >= b["tick"] and c["frame"] > b["frame"]
        assert c["backwind"] and c["mean"][0] < 0
        return dict(build=build, instance=instance, deniedControl=True, reattached=True,
                    samples=[start, a, b, c], gust=press, observed=len(stream["rows"]),
                    consumedFrame=changed["frame"], firstPresented=shown["frame"],
                    shownThrough=shown["tick"], sampleTicks=shown["sampleTicks"],
                    interpolation=shown["alpha"])
    finally:
        action("close", "finish", instance=instance)


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("job", type=Path)
    ap.add_argument("--prepare", action="store_true")
    ap.add_argument("--resume", type=Path, metavar="EVIDENCE")
    a = ap.parse_args()
    job = a.job.resolve()
    if a.resume:
        p = Resume(job)
        build, out = p.build, a.resume.resolve()
    else:
        p, build = prepare(job)
        out = job / "live"
    if not a.prepare:
        result = proof(p, build, out)
        subprocess.run(["node", "tests/plugins/standalone.mjs", p.root / "dist/web"],
                       cwd=gb.sdk_root(p.binary), env=p.env, timeout=150, check=True)
        gb.write(out / "live.json", dict(result, standalone=True))
        print("Verified live instance and standalone export", build)
