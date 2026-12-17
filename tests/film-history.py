"""Author a small history-sensitive GPU plugin and compare public film outputs.

Use a fresh local folder. Pass --browser with an existing prepared folder for
separate CPU/GPU qualification, or include it in the first invocation.
"""
import argparse
import json
from pathlib import Path

from gpu_fixture import Client, await_build, digest, key, root


def token(name):
    value = 2166136261
    for byte in name.encode():
        value = ((value ^ byte) * 16777619) & 0xffffffff
    return value


# Publish one state word on every committed tick. Only the presentation reads
# the history. The gameplay digest must match with or without GPU preroll.
WAT = f"""(module
 (import "psy_v2" "publish" (func $publish (param i32 i32 i32 i32 i32) (result i32)))
 (memory (export "memory") 1)
 (func (export "state_ptr") (result i32) i32.const 128)
 (func (export "step") (param i32) (result i32)
    i32.const 128 i32.const 128 i32.load i32.const 1 i32.add i32.store
    i32.const {token("signal")} i32.const 128 i32.const 4 i32.const 0 i32.const 0
    call $publish drop i32.const 0))"""

VERTEX = """
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
  return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
@fragment fn fs_main()->@location(0) vec4f {
  let v=ledger[0];
  return vec4f(f32(v.x)/16.,f32(v.y)/255.,f32(v.z)/64.,1.);
}
"""


def background():
    # In package order, a peer can draw before our compute. Its contribution
    # must survive on every canonical history update, including skipped ticks.
    source = VERTEX.split("  let v=ledger[0];")[0]+"  return vec4f(.375,.875,0.,1.);\n}\n"
    post = dict(id="draw", stage="post", vertices=3, depth="none", bindings=[], source=source)
    caps = ["gpu.frame", "gpu.render"]
    gpu = dict(abi=1, resources={}, budget=dict(bytes=1024, invocations=0, vertices=3), passes=[post])
    manifest = dict(abi=2, version="1.0.0", profile="simulation-v2", targets=["headless", "web"],
                    imports=[], capabilities=caps, gpu=gpu, limits=dict(fuel=0, memoryPages=0, hostCalls=0, outputs=0))
    return dict(id="background", manifest=manifest, grants=caps)


def graph(scene, levels=False):
    def binding(resource, name, access="read"):
        return dict(resource=resource, name=name, access=access)
    rw = binding("state", "ledger", "readWrite")

    def dispatch(name, stage, bindings, code):
        return dict(id=name, stage=stage, bindings=bindings, groups=[1, 1, 1], workgroup=[1, 1, 1],
                    source="@compute @workgroup_size(1) fn cs_main(){\n"+code+"\n}")
    init = dispatch("seed", "init", [rw], "ledger[0]=vec4u(0u,11u,0u,0u);")
    step = dispatch("remember", "update", [rw, binding("signal", "cpu"), binding("paint", "ink")], """
    let h=ledger[0];
    let previous=u32(round(textureLoad(ink,vec2i(0),0).r));
    let eye=select(0u,u32(round(16.*oe.eye.x)),oe.ids.x>0u);
    let hash=(h.y*37u+previous+oe.ids.x+eye+cpu[0]+oe.ids.y+oe.ids.z)%251u;
    ledger[0]=vec4u(h.x+1u,hash,h.z,0u);
""")
    # Per-draw scratch deliberately feeds back into the next tick. A second
    # warmup or sampled pass must never advance the canonical history.
    scene_inputs = [binding("@depth", "depthMap"), binding("@scene", "backdrop")]
    visible = "textureLoad(depthMap,vec2i(0),0)>=0. && all(textureLoad(backdrop,vec2i(0),0).xy==vec2f(.375,.875))"
    paint = dispatch("paint", "compute", [rw, binding("paint", "dye", "write")]
                     + (scene_inputs if scene else []), """
    var h=ledger[0];
    h.z=h.z+STEP;
    ledger[0]=h;
    textureStore(dye,vec2i(0),vec4f(f32((h.x*17u+h.z)%251u)));
""".replace("STEP", f"select(0u,1u,{visible})" if scene else "1u"))
    post = dict(id="read", stage="post", vertices=3, depth="none", source=VERTEX,
                bindings=[binding("state", "ledger")])
    if levels:
        post["source"] = VERTEX.replace("f32(v.y)/255.,f32(v.z)/64.", "0.,0.")
    resources = dict(signal=dict(kind="buffer", bytes=4, format="u32", channel="signal"),
                     state=dict(kind="buffer", bytes=16, format="vec4u"),
                     paint=dict(kind="texture", extent=[1, 1], format="r32float"))
    gpu = dict(abi=1, resources=resources, budget=dict(bytes=1024, invocations=3, vertices=3),
               passes=[init, step, paint, post])
    caps = ["channel.write", "gpu.frame", "gpu.compute", "gpu.channels", "gpu.storage", "gpu.render"]
    if scene:
        caps.append("gpu.scene")
    manifest = dict(abi=2, version="1.0.0", profile="simulation-v2", targets=["headless", "web"],
                    imports=["psy_v2.publish"], capabilities=caps, gpu=gpu,
                    simulation=dict(systems=["postPhysics"], stateBytes=4, channels=dict(signal=dict(maxBytes=4))),
                    limits=dict(fuel=10000, memoryPages=1, hostCalls=4, outputs=4))
    return dict(id="chronicle", wat=WAT, manifest=manifest, grants=caps)


def prepare(c, out, scene, levels=False):
    project = out/"project"
    assert not project.exists(), "Use a fresh fixture directory"
    c("project.create", path=str(project), template="blank", id="history-test", requestKey=key())
    opened = c("session.open", project=str(project), requestKey=key())
    c.session = opened["session"]
    ops = [dict(op="game.set", field="play", value=dict(sdk={"version": 1}, controls=dict(move=False, look=False))),
           dict(op="terrain.configure", value=dict(form="flat", water="dry")),
           dict(op="script.set", id="game", source="""
function step(f){return {camera:{eye:[f.tick/16,1.5,4],target:[0,1.5,0],fov:40}}}
return {step}""")]
    if levels:
        recipe = (root/"tests/fixtures/cinema-levels.psy").read_text()
        revision = c("script.run", source=recipe, input={"base": opened["revision"]}, requestKey=key())["result"]["revision"]
    else:
        revision = c("scene.patch", base=opened["revision"], ops=ops, requestKey=key())["revision"]
    if scene:
        revision = c("plugin.install", **background(), base=revision, requestKey=key())["revision"]
    installed = c("plugin.install", **graph(scene, levels), base=revision, requestKey=key())
    job = await_build(c, c("build.create", revision=installed["revision"], requestKey=key()))
    assert job["state"] == "succeeded", job
    build = job["result"]["build"]
    assert c("build.verify", build=build)["verified"] > 0
    return dict(build=build, scene=scene, levels=levels)


def sequence(fps=60, visits=None):
    shots = [dict(id="track", range=[0, fps//10], camera="game", startTick=30/fps)]
    if visits:
        shots = [dict(id=f"visit{i}", range=[i, i+1], camera="game", startTick=tick,
                      speed=0, muteEvents=True) for i, tick in enumerate(visits)]
    return dict(version=1, title="Tick memory", fps=[fps, 1], shutter=0, shots=shots)


def expected(tick):
    # Independent scalar reference for the uniform visible output.
    y, paint = 11, 0
    for t in range(tick+1):
        y = (y*37 + paint + t + t + t + int(t > 0) + t+1) % 251
        paint = ((t+1)*17+t+1) % 251
    return .2126*(tick+1)/16 + .7152*y/255 + .0722*(tick+2)/64


def plans(c, build, levels=False, seek=False):
    def plan(seq, history=True, **kw):
        args = dict(sequence=seq, preset="preview", width=192, height=128, outputs=["png"],
                    warmup=0, temporal=1, spatial=1, rays=4, build=build)
        if history:
            args["pluginHistory"] = "ticks"
        return c("film.plan", **dict(args, **kw), requestKey=key())

    if seek:
        return dict(seek=plan(sequence(visits=[240, 122, 122, 240])))
    if levels:
        return dict(levels=plan(sequence(visits=[6, 10, 6, 8, 2])))
    standard = sequence()
    a = plan(standard)
    b = plan(standard, frames=[5], temporal=3, spatial=2, warmup=2, passes=["motion", "depth"], samplingSeed=81)
    legacy = plan(standard, history=False, frame=5)
    assert "pluginHistory" not in legacy and a["pluginHistory"] == b["pluginHistory"]
    assert a["stateHash"] == b["stateHash"] == legacy["stateHash"]
    assert "pluginHistory" in c("film.diff", left=legacy["plan"], right=b["plan"])["globalImageChanges"]
    subset = plan(standard, frame=5)
    assert c("film.diff", left=a["plan"], right=subset["plan"])["channels"]["png"]["count"] == 0
    values = dict(forward=a, isolated=b, legacy=legacy, half=plan(sequence(30), frame=2),
                  reverse=plan(sequence(visits=[9, 6, 9])), subset=subset)
    assert a["pluginHistory"] == subset["pluginHistory"]
    assert a["pluginHistory"]["key"] == values["half"]["pluginHistory"]["key"]
    for name, p in values.items():
        frame = {"forward": 5, "isolated": 5, "legacy": 5, "half": 2, "reverse": 1, "subset": 5}[name]
        cmd = c("film.schedule", plan=p["plan"], frame=frame)
        assert ("pluginHistory" in cmd) == (name != "legacy")
        assert cmd["rows"][0]["tick"] == 6
    try:
        plan(standard, pluginHistory="unknown")
    except RuntimeError as error:
        assert "pluginHistory" in str(error)
    else:
        raise AssertionError("invalid history mode accepted")
    return values


def render(c, out, p, scene, legacy=False, resume=False, levels=False):
    complete = await_build(c, c("film.resume" if resume else "film.render", plan=p["plan"], requestKey=key()))
    assert complete["state"] == "succeeded", str(complete)[:2200]
    result = complete["result"]
    folder = out/"project"/result["root"]
    assert c("film.verify", plan=p["plan"])["valid"]
    rows = []
    for path in sorted((folder/"frames").glob("*.json")):
        frame = int(path.stem)
        report = json.loads(path.read_text())["reports"]["beauty"]
        cmd = c("film.schedule", plan=p["plan"], frame=frame)
        tick = cmd["rows"][0]["tick"]
        assert cmd["matchesReceipt"]
        if not legacy:
            assert report["pluginHistory"] == cmd["historyUsage"]
            wanted = expected(tick)
            if levels:
                entered = max(t for t in (0, 4, 8) if t <= tick)
                assert report["pluginHistory"]["levels"][0]["from"] == entered
                wanted = .2126*(tick-entered+1)/16
            assert abs(report["linear"]["mean"]-wanted) < .001, (frame, tick, report["linear"], wanted)
        rows.append(dict(frame=frame, tick=tick, image=digest(folder/"png"/(path.stem+".png")),
                         mean=report["linear"]["mean"]))
    profile = result["profile"]
    if not legacy:
        h = profile["pluginHistory"]
        assert h["peakBytes"] <= 192 << 20 and h["ticks"] > 0
        assert h["sceneDraws" if scene else "computeOnly"] == h["ticks"]
    else:
        assert "pluginHistory" not in profile
    return dict(rows=rows, profile=profile, reused=result["reusedFrames"], rendered=result["renderedFrames"])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
    parser.add_argument("--scene", action="store_true", help="include a scene-dependent compute kernel")
    variant = parser.add_mutually_exclusive_group()
    variant.add_argument("--levels", action="store_true", help="cross a room restart and seek back")
    variant.add_argument("--seek", action="store_true", help="rewind through a four-second GPU history")
    parser.add_argument("--browser", action="store_true")
    parser.add_argument("--case", nargs="+", choices=["forward", "isolated", "legacy", "half", "reverse", "resume", "subset"])
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(exist_ok=True, parents=True)
    c = Client(args.engine.resolve(), out/"state")
    c.env.pop("ENGINE_SOCKET", None)
    pointer = out/"source.json"
    if not pointer.exists():
        source = prepare(c, out, args.scene, args.levels)
        pointer.write_text(json.dumps(source))
    else:
        source = json.loads(pointer.read_text())
        c.session = c("session.open", project=str(out/"project"), requestKey=key())["session"]
    assert source["scene"] == args.scene and bool(source.get("levels")) == args.levels
    index = out/"plans.json"
    if index.exists():
        jobs = json.loads(index.read_text())
    else:
        jobs = plans(c, source["build"], args.levels, args.seek)
        index.write_text(json.dumps(jobs))
    print("Canonical clock", next(iter(jobs.values()))["pluginHistory"], flush=True)
    if not args.browser:
        return
    if args.seek:
        result = render(c, out, jobs["seek"], args.scene)
        rows = result["rows"]
        assert [r["tick"] for r in rows] == [240, 122, 122, 240]
        assert rows[0]["image"] == rows[3]["image"] and rows[1]["image"] == rows[2]["image"]
        history = result["profile"]["pluginHistory"]
        assert 241 <= history["ticks"] < 241+122 and history["hits"] >= 2
        (out/"seek.json").write_text(json.dumps(result, indent=2)+"\n")
        print("Verified backward seek and repeated checkpoints", result["profile"])
        return
    if args.levels:
        result = render(c, out, jobs["levels"], args.scene, levels=True)
        assert result["rows"][0]["image"] == result["rows"][2]["image"]
        (out/"levels.json").write_text(json.dumps(result, indent=2)+"\n")
        print("Verified cross-level seek and same-room restart", result["profile"])
        return
    results = {}
    for name in list(jobs)+["resume"]:
        dest = out/(name+".json")
        if args.case is None or name in args.case:
            c.env["ENGINE_CINEMA_BROWSER_MIB"] = "1" if name == "forward" else "128"
            if name == "resume":
                assert (out/"forward.json").exists()
                # Damage only this fixture's own generated image.
                folder = out/"project"/jobs["forward"]["root"]
                (folder/"png/000005.png").write_bytes(b"interrupted")
                record = render(c, out, jobs["forward"], args.scene, resume=True)
                assert record["reused"] == 5 and record["rendered"] == 1
            else:
                record = render(c, out, jobs[name], args.scene, legacy=name=="legacy")
            print(name, record["profile"], flush=True)
            dest.write_text(json.dumps(record, sort_keys=True, indent=2)+"\n")
        if dest.exists():
            results[name] = json.loads(dest.read_text())
    if "forward" in results and "subset" in results:
        compared = c("film.compare", left=jobs["forward"]["plan"], right=jobs["subset"]["plan"],
                     mode="pixels", frame=5, channels=["png"], decode=True)
        png = compared["rows"][0]["channels"]["png"]
        assert compared["match"] and png["equalFiles"] and png["sameSchedule"]
    if "forward" in results and "isolated" in results:
        # Six weights of 1/6 accumulate in f32. Keep the strictly identical
        # schedules below byte-exact, and check one code value for this
        # deliberately different accumulation schedule.
        compared = c("film.compare", left=jobs["forward"]["plan"], right=jobs["isolated"]["plan"],
                     mode="pixels", frame=5, channels=["png"], decode=True)
        png = compared["rows"][0]["channels"]["png"]
        assert compared["sameTake"] and not png["sameSchedule"] and png["match"]
        assert png["maxAbsolute8"] <= 1
        assert abs(results["forward"]["rows"][-1]["mean"]-results["isolated"]["rows"][0]["mean"]) < 1e-6
    if len(results) == 7:
        assert results["forward"]["profile"]["browserBatches"] >= 2
        reference = results["forward"]["rows"][-1]["image"]
        assert results["legacy"]["rows"][0]["image"] != reference
        for test in ("reverse", "half", "resume", "subset"):
            row = next(r for r in results[test]["rows"] if r["tick"] == 6)
            assert row["image"] == reference, (test,row,reference)
        reverse = results["reverse"]["rows"]
        assert reverse[0]["image"] == reverse[2]["image"]
        print("Verified independent tick 6", reference)


if __name__ == "__main__":
    main()
