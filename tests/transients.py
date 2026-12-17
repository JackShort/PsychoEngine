"""Verify allocation decisions in a real WebGPU frame and a running game."""
import argparse
import itertools
import json
from pathlib import Path
import subprocess
import sys
import uuid
sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client, root
from benchmark import fetch, write


def assert_plan(frame, dedicated):
    passes = [p for p in frame["stages"] if p["name"].startswith("custom.")]
    assert [p["name"] for p in passes] == [
        "custom.edges", "custom.composite", "custom.tone", "custom.finish"]
    assert [p["kind"] for p in passes] == ["compute", "render"] * 2
    logical = [r for r in frame["textures"] if r["id"].startswith("output/")]
    assert [r["id"] for r in logical] == ["output/ink", "output/image", "output/toneMap", "output/final"]
    assert len(set(r["physical"] for r in logical)) == (4 if dedicated else 2)
    for x, y in itertools.combinations(logical, 2):
        if x["physical"] == y["physical"]:
            assert x["lastUse"] < y["firstUse"]
    assert frame["savedBytes"] == (0 if dedicated else 2*logical[0]["bytes"])
    assert frame["logicalBytes"]-frame["physicalBytes"] == frame["savedBytes"]
    by_name = {r["id"]: r for r in frame["textures"]}
    for p in frame["stages"]:
        for name in p["reads"] + p["writes"]:
            r = by_name[name]
            assert r["firstUse"] <= p["index"] <= r["lastUse"]
    assert logical[-1]["lastUse"] == next(p["index"] for p in frame["stages"] if p["name"]=="temporal")


def test(out, engine, reuse):
    if not reuse:
        subprocess.run([sys.executable, "scripts/author.py", "tests/fixtures/graphics.psy",
                        "--engine", engine, "--out", out, "--preview", "--skip-routes"],
                       cwd=root, check=True)
    report = json.loads((out/"author.json").read_text())
    c = Client(engine, out/"state")
    c.session = report["session"]
    graph = c("gpu.inspect")["graph"]
    graph["passes"] = graph["passes"][:2] + [
        dict(id="tone", stage="compute", inputs=["image"], output="toneMap",
             source="return p.color * vec3f(.9,.99,.94);"),
        dict(id="finish", stage="post", inputs=["toneMap"], output="final",
             source="return max(p.color,vec3f(0.));")]
    graph["budget"].update(bytes=80000000, operationsPerPixel=2048)
    run = str(uuid.uuid4())
    variants = {}
    for dedicated in [True, False]:
        graph["dedicated"] = dedicated
        label = "dedicated" if dedicated else "reuse"
        key = run+"/"+label
        rev = c("gpu.install", base=c("session.attach")["revision"], graph=graph,
                requestKey=key)["revision"]
        plan = c("gpu.inspect")["analysis"]["allocationPlan"]
        assert [r["physical"] for r in plan["resources"]] == ([0, 1, 2, 3] if dedicated else [0, 1, 0, 1])
        job = c("build.create", revision=rev, requestKey=key+"/build")
        bid = c("job.wait", job=job["id"])["build"]
        cap = c("view.capture", build=bid, shot="camera", width=960, height=544, tick=8,
                warmup=16, camera=dict(jitter=False, seconds=1.2), requestKey=key+"/frame")
        assert cap["verdict"] == "pass", cap
        evidence = json.loads(fetch(c, cap["evidence"]))
        write(out/(label+".json"), evidence)
        frame = evidence["frameGraph"]
        assert_plan(frame, dedicated)
        (out/(label+".png")).write_bytes(fetch(c, cap["image"]))
        variants[label] = dict(build=bid, revision=rev, image=cap["image"], plan=plan, frame=frame)
        print(label, bid, frame["physicalBytes"], "saved", frame["savedBytes"], flush=True)
    diff = c("view.compare", left=variants["dedicated"]["image"], right=variants["reuse"]["image"], threshold=0)
    assert diff["difference"]["changed"] == diff["difference"]["alphaChanged"] == 0, diff
    instance = c("runtime.open", build=bid, width=960, height=544, requestKey=run+"/live")["instance"]
    try:
        link = c("runtime.attach", instance=instance, requestKey=run+"/attach")["attachment"]
        live = c("runtime.query", attachment=link, parts=["passes", "renderer"])
        write(out/"live.json", live)
        frame = live["passes"]["graph"]
        assert_plan(frame, False)
        assert frame["frame"] == live["stamp"]["gpuFrame"]
        assert frame["tick"] == live["stamp"]["tick"]
    finally:
        c("runtime.close", instance=instance, requestKey=run+"/close")
    write(out/"report.json", dict(variants=variants, compare=diff, live=live["stamp"], graph=frame))
    print("Presented", frame["frame"], "at tick", frame["tick"], "comparison", diff["difference"])


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--engine", type=Path, default=root/"target/release/engine")
    p.add_argument("--out", required=True, type=Path)
    p.add_argument("--reuse", action="store_true")
    opts = p.parse_args()
    test(opts.out.resolve(), opts.engine.resolve(), opts.reuse)
