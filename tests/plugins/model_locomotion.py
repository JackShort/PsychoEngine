"""Public motion matching, platform contacts, save/restore and WebGPU audit.

Uses the original procedural diagnostic character by default. --prepared is an
explicit, local-only test of an already licensed, prepared character record.
"""
import argparse
import json
import math
import shutil
import subprocess
import tempfile
from pathlib import Path
from statistics import mean

from visual_diagnostics import Client, binary, make_character, reject, root


def robot():
    data = make_character()
    data["id"] = "walker"
    settings = data["settings"]
    clips = settings["animations"]

    def legs(name, period, amplitude, phase=0):
        times = [period * k / 36 for k in range(37)]
        channels = []
        for side, sign in (("L", 1), ("R", -1)):
            swing = [sign * math.sin(t / period * math.tau + phase) for t in times]
            bend = [.04 + .58 * amplitude * max(0, -sign * math.cos(t / period * math.tau + phase))
                    for t in times]
            def animate(bone, values):
                qs = [[math.sin(x / 2), 0, 0, math.cos(x / 2)] for x in values]
                channels.append(dict(node=bone + "." + side, path="rotation", times=times, values=qs))
            animate("thigh", [amplitude * v - b * .5 for v, b in zip(swing, bend)])
            animate("knee", bend)
            animate("ankle", [-amplitude * v - b * .5 for v, b in zip(swing, bend)])
            animate("arm", [-.6 * amplitude * v for v in swing])
        clips.append(dict(name=name, channels=channels))

    legs("idle", 2, 0)
    legs("walk", 1.1, .37)
    legs("run", .68, .61, 2.76)
    legs("start", .34, .14)
    legs("stop", .31, .14, math.pi)
    legs("left", .52, .18, math.pi)
    legs("right", .52, .18)
    indexed = {"walk": dict(velocity=[0, 1.18]), "run": dict(velocity=[0, 3.03], followJoint={"ankle.L": 1, "ankle.R": .5}),
               "idle": {}, "wave": dict(kind="action")}
    for name in ["start", "stop"]:
        indexed[name] = dict(kind=name, velocity=[0, 1.18])
    indexed["stop"]["contacts"] = {"ankle.L": [[.16, .31]]}
    for name, angle in [("left", -1.57), ("right", 1.57)]:
        indexed[name] = dict(kind="turn", yaw=angle,
                             contacts={"ankle.L": [[0, .14], [.35, .52]], "ankle.R": [[.14, .35]]})
    settings.update(locomotion=dict(fps=30, clips=indexed), markers=dict(
        walk=[dict(name="left", time=.19), dict(name="right", time=.74)]))
    return data


def seed(c, out, prepared):
    project = out / "project"
    template = out / "seed" if prepared else project
    c("project.create", path=str(template), template="blank", requestKey="create")
    if prepared:
        # The only files read from the licensed source are its immutable
        # prepared record and cooked binary. No session or build there.
        shutil.copytree(template, project, ignore=shutil.ignore_patterns(".engine"))
        record = prepared.resolve()
        asset = json.loads(record.read_text())
        directory = record.parent.parent
        assert record.name.endswith(".asset.json") and asset["format"] == "model"
        assert asset["source"] == f'assets/data/{asset["digest"]}.model'
        (project / "assets/data").mkdir(parents=True, exist_ok=True)
        shutil.copyfile(record, project / "assets" / record.name)
        shutil.copyfile(directory / asset["source"], project / asset["source"])
        source = record.name.removesuffix(".asset.json")
        data = dict(id="walker", source=source, settings=dict(locomotion=True, triangles=46000, coarseTriangles=3700))
    else:
        data = robot()
    opened = c("session.open", project=str(project), requestKey="open")
    c.session = opened["session"]
    model = c("models.prepare", base=opened["revision"], requestKey="db", **data)
    report = model["details"]["report"]["locomotion"]
    assert len(report["rig"]["feet"]) == 2
    assert report["samples"] > 100 and report["matchFeatureBytes"] > report["graphFeatureBytes"]
    (out / "database.json").write_text(json.dumps(report, indent=2))
    return model["revision"], report


def retarget(c, revision, out):
    # Copy an indexed motion onto a shorter actor. A transferred track must
    # be rebuilt from the target landmarks, with the original events intact.
    derived = c("models.prepare", base=revision, requestKey="retarget", id="shorter", source="walker",
                settings={"clips": ["idle"], "fitHeight": 1.54,
                          "retarget": dict(source="walker", clips=["walk"], prefix="short-"),
                          "locomotion": dict(clips={"short-walk": {"kind": "cycle", "velocity": [0, .93]}})})
    summary = derived["details"]["report"]["locomotion"]
    assert len(summary["tracks"]) == 1 and summary["tracks"][0]["clip"] == "short-walk"
    retargeted = c("models.inspect", id="shorter", table="motion", clip="short-walk", limit=1)
    source = c("models.inspect", id="walker", table="motion", clip="walk", limit=1)
    assert retargeted["rows"][0]["points"]["hip"][1] < source["rows"][0]["points"]["hip"][1] * .9
    markers = c("models.inspect", id="shorter", table="clips")["rows"]
    transferred = next(v for v in markers if v["name"] == "short-walk")
    assert [m["name"] for m in transferred["markers"]] == ["left", "right"]
    review = c("models.compatibility", id="walker", replacement="shorter", mode="mesh")
    assert not review["compatible"] and any(v["code"] == "incompatible_motion_basis" for v in review["issues"])
    pose = c("models.pose", id="walker", clip="idle", seconds=.42, limit=2,
             animation=dict(locomotion=dict(mode="manual"), layers=[dict(clip="wave", mask="spine", weight=.6)],
                            look=[dict(node="head", target=[.15, 1.42, 1])],
                            ik=[dict(root="arm.R", joint="elbow.R", end="wrist.R",
                                     target=[-.46, 1.19, .3], pole=[-.65, .95, 0])]))["summary"]
    assert pose["look"] == pose["layers"] == pose["ik"] == 1 and pose["unresolvedTargets"] == 0
    assert pose["locomotion"]["plants"] == 2 and all(p["error"] < .005 for p in pose["locomotion"]["contacts"])
    (out / "retarget.json").write_text(json.dumps(dict(database=summary, clip=transferred, pose=pose), indent=2))
    return derived["revision"]


def interfaces(c, out, walk, run_speed, reference):
    args = dict(id="walker", clip=walk, seconds=.089, query=dict(velocity=[0, 0, run_speed], facing=[0, 1]))
    body = (
        '@deterministic\n'
        'pub fn run(_s: str, _i: str) -> Result<str, str> {\n'
        '    .Ok(r#"{"calls":[{"op":"models.match","args":"$input"}],"return":{"graph":"$last.graph","match":"$last.match"}}"#)\n'
        '}\n'
    )
    scripted = c("script.run", source=body, input=args, requestKey="compare-phases")["result"]
    rpc = {"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {
        "name": "models_match", "arguments": dict(session=c.session, **args)}}
    proc = subprocess.run([c.binary, "mcp", "--tools", "models"], env=c.env, cwd=root,
                          input=json.dumps(rpc) + "\n", text=True, capture_output=True, timeout=30, check=True)
    mcp = json.loads(proc.stdout)["result"]["structuredContent"]
    fields = ["clip", "frame", "reason", "jump", "contacts", "candidates", "mode"]
    def choices(result):
        return {kind: {k: result[kind][k] for k in fields} for kind in ["graph", "match"]}
    assert choices(scripted) == choices(mcp) == choices(reference)
    (out / "interfaces.json").write_text(json.dumps(dict(
        cli=choices(reference), psychoscript=choices(scripted), mcp=choices(mcp)), indent=2))


def search(c, report, prepared, out):
    by_kind = {}
    for row in report["tracks"]:
        by_kind.setdefault(row["kind"], []).append(row)
    walk, run = sorted(by_kind["cycle"], key=lambda row: row["speed"])[:2]
    walk_speed, run_speed = walk["speed"], run["speed"]
    walk, run, idle = walk["clip"], run["clip"], by_kind["idle"][0]["clip"]
    request = dict(velocity=[0, 0, run_speed], facing=[0, 1])
    results = []
    for i in range(16):
        x = c("models.match", id="walker", clip=walk, seconds=.089 * i, iterations=64, query=request)
        assert x["match"]["clip"] == x["graph"]["clip"] == run
        assert x["match"]["candidates"] > x["graph"]["candidates"]
        assert x["match"]["cost"]["total"] <= x["graph"]["cost"]["total"] + 1e-5
        results.append(x)
    def measure(rows):
        return {mode: {k: mean(s[mode][k] for s in rows) for k in
                    ("positionRms", "velocityRms", "changedContacts", "candidates", "micros")}
                for mode in ("match", "graph")}
    stats = measure(results)
    cases = {"walkToRun": {"summary": stats, "trials": results}}
    interfaces(c, out, walk, run_speed, results[1])
    assert stats["match"]["positionRms"] < stats["graph"]["positionRms"], stats
    assert len(set(s["match"]["frame"] for s in results)) >= 3
    if not prepared:
        for initial, velocity, facing, chosen in [
            (idle, [0, 0, 1.2], [0, 1], "start"), (run, [0, 0, 0], [0, 1], "stop"),
            (walk, [0, 0, .1], [1, 0], "right"), (walk, [0, 0, .1], [-1, 0], "left")
        ]:
            trials = []
            for i in range(16):
                row = c("models.match", id="walker", clip=initial, seconds=.089 * i, iterations=64,
                        query=dict(velocity=velocity, facing=facing))
                assert row["match"]["clip"] == row["graph"]["clip"] == chosen, row
                assert row["match"]["cost"]["total"] <= row["graph"]["cost"]["total"] + 1e-5
                trials.append(row)
            cases[chosen] = dict(summary=measure(trials), trials=trials)
        selected = c("models.match", id="walker", clip=walk, seconds=.23, query={"action": "wave"})
        assert selected["match"]["clip"] == "wave"
    sampled = c("models.inspect", id="walker", table="motion", clip=walk, limit=7)
    continuation = c("models.inspect", id="walker", table="motion", clip=walk, limit=7, cursor=sampled["cursor"])
    assert continuation["rows"][0]["frame"] == 7
    assert sampled["rows"][0]["path"] == [0, 0, 0]
    reject(c, "models.match", "invalid locomotion", id="walker", query={"minRate": 3, "maxRate": .3})
    test = c("models.pose", id="walker", clip=idle, seconds=.17, floor=.08,
             animation=dict(locomotion=dict(mode="manual")), limit=3)
    planted = test["summary"]["locomotion"]
    assert planted["plants"] == 2 and all(row["error"] < .005 for row in planted["contacts"]), planted
    (out / "search.json").write_text(json.dumps(cases, indent=2))
    return stats, dict(walk=walk, run=run, idle=idle, walkSpeed=walk_speed, runSpeed=run_speed)


def scene(c, revision, motion):
    # The deck translates, rotates and tilts. Scripted displacement is the
    # only source of actor motion. All model corrections remain visual.
    script = """@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let cs = std.json.Cursor.new(state)
    let t = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    let walk_speed = cs.f64_or("walkSpeed", 0.0f64) catch { _ => 0.0f64 }
    let run_speed = cs.f64_or("runSpeed", 0.0f64) catch { _ => 0.0f64 }
    let z = cs.f64_or("z", -3.1f64) catch { _ => -3.1f64 }
    let speed = 0.0f64
    if t > 24i64 && t <= 92i64 {
        speed = walk_speed
    }
    if t > 92i64 && t <= 143i64 {
        speed = run_speed
    }
    if t > 143i64 && t <= 181i64 {
        speed = walk_speed
    }
    let z2 = z + speed / 60.0f64
    let tf = t.to_f64()
    let angle = tf * 0.003f64
    let c = std.f64.cos(angle)
    let d = std.f64.sin(angle)
    let x = tf * 0.008f64
    let a = std.f64.sin(angle * 0.5f64)
    let b = std.f64.cos(angle * 0.5f64)
    let p = std.f64.sin(0.05f64)
    let q = std.f64.cos(0.05f64)
    let y = 1.15f64 + 0.16f64 / std.f64.cos(0.1f64) - z2 * std.f64.sin(0.1f64) / std.f64.cos(0.1f64)
    let rx = x + z2 * d
    let rz = z2 * c
    let bp = b * p
    let aq = a * q
    let nap = -a * p
    let bq = b * q
    let has_vel = t == 1i64 || (t > 24i64 && t <= 181i64 && (t < 55i64 || t > 76i64))
    if has_vel {
        let vx = speed * d
        let vz = speed * c
        return .Ok("{\\"state\\":{\\"z\\":${z2},\\"walkSpeed\\":${walk_speed},\\"runSpeed\\":${run_speed}},\\"actors\\":{\\"runner\\":{\\"translation\\":[${rx},${y},${rz}],\\"rotation\\":[0,${a},0,${b}],\\"animation\\":{\\"locomotion\\":{\\"facing\\":[${d},${c}],\\"interval\\":5,\\"fade\\":0.14,\\"maxPin\\":0.36,\\"velocity\\":[${vx},0,${vz}]}}},\\"deck\\":{\\"translation\\":[${x},1.15,0],\\"rotation\\":[${bp},${aq},${nap},${bq}]}}}")
    }
    .Ok("{\\"state\\":{\\"z\\":${z2},\\"walkSpeed\\":${walk_speed},\\"runSpeed\\":${run_speed}},\\"actors\\":{\\"runner\\":{\\"translation\\":[${rx},${y},${rz}],\\"rotation\\":[0,${a},0,${b}],\\"animation\\":{\\"locomotion\\":{\\"facing\\":[${d},${c}],\\"interval\\":5,\\"fade\\":0.14,\\"maxPin\\":0.36}}},\\"deck\\":{\\"translation\\":[${x},1.15,0],\\"rotation\\":[${bp},${aq},${nap},${bq}]}}}")
}
"""
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#405858")),
        dict(op="game.set", field="play", value=dict(state=dict(z=-3.1, **motion))),
        dict(op="script.set", id="game", source=script),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[3.5, 3.6, 4])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 2, 0], fov=45)),
        dict(op="create", id="runner", at=[0, 1.63, -3.1], components={
            "Driver": {}, "Visual": dict(kind="model", asset="walker", clip=motion["idle"])}),
        dict(op="create", id="deck", at=[0, 1.15, 0], components={
            "Body": dict(kind="kinematic", terrain=False, shape=dict(type="box", halfExtents=[2.1, .16, 8])),
            "Visual": dict(kind="box", size=[4.2, .32, 16], color="#597381", roughness=.38, bevel=.012)}),
        dict(op="create", id="trim", at=[0, .38, -6], components={
            "Visual": dict(kind="box", size=[24, .7, .18], color="#1d3447", roughness=.84)}),
    ]
    revision = c("scene.patch", base=revision, ops=ops, requestKey="scene")["revision"]
    job = c("build.create", revision=revision, requestKey="build")["id"]
    build = c("job.wait", job=job, timeoutMs=90000)
    assert build["state"] == "succeeded", build
    return build["result"]["build"]


def native(c, build, motion):
    run = c("run.start", build=build, requestKey="start")["run"]
    checks = {}
    t = 0
    for k in (12, 66, 89, 107, 118, 141, 171, 204):
        result = c("run.step", run=run, expectedTick=t, ticks=k-t, requestKey=f"step-{k}")
        t = k
        assert result["tick"] == t, result
        row = c("play.actors", run=run, id="runner")["rows"][0]
        gait = row["animation"]["locomotion"]
        if t in [12, 66, 204]:
            assert "velocity" not in gait["request"]
            x, _, z = gait["velocity"]
            expected = motion["walkSpeed"] if t == 66 else 0
            assert abs(math.hypot(x, z) - expected) < .001, (t, gait["velocity"])
        checks[str(t)] = dict(digest=result["digest"], clip=row["clip"], decision=gait["decision"])
        assert all(f["support"] == "deck" for f in gait.get("feet", []))
        if t == 107:
            saved = c("run.snapshot", run=run, expectedTick=t, requestKey="save")
    assert checks["66"]["clip"] == motion["walk"]
    assert checks["118"]["clip"] == motion["run"]
    assert checks["204"]["clip"] == motion["idle"]
    restored = c("run.restore", run=run, expectedTick=t, snapshot=saved["snapshot"], requestKey="restore")
    assert restored["digest"] == checks["107"]["digest"]
    repeated = c("run.step", run=run, expectedTick=107, ticks=97, requestKey="again")
    assert repeated["digest"] == checks["204"]["digest"]
    return dict(run=run, build=build, checks=checks, session=c.session)


def probe(c, setup, out):
    # Reconstruct one moving pose in a fresh WebGPU process through the
    # agent-facing diagnostics. This seek skips all but two rendered ticks.
    rows = json.loads((out / "frames.json").read_text())
    frame = next(v for v in rows if 109 < v["tick"] < 142 and
                 any(p["contact"] and p["weight"] >= .999 for p in v["contacts"]))
    x, y, z = frame["xyz"]
    camera = dict(eye=[x + 2.3, y + 1.25, z + 2.65], target=[x, y + 1., z], fov=38,
                  sun=[.7, .95, .45], strength=4.1, exposure=1.15, fog=.004)
    before = c("run.inspect", run=setup["run"])
    result = c("view.diagnose", run=setup["run"], build=setup["build"], tick=frame["tick"],
               width=640, height=400, camera=camera, entity="runner",
               passes=["color", "ids", "velocity", "normals", "depth"],
               overlays=["skeleton", "joints", "bounds"], requestKey=f"stance-{frame['tick']}")
    assert result["verdict"] == "pass", result
    assert result["frameStamp"]["digest"] == frame["digest"] and all(result["unchanged"].values()), (
        result["frameStamp"], frame["tick"], frame["digest"], result["unchanged"])
    row = c("view.records", evidence=result["evidence"], table="visuals", query="runner")["rows"][0]
    observed = row["locomotion"]
    assert observed["decision"] == frame["decision"]
    assert len(observed["contacts"]) == len(frame["contacts"])
    for a, b in zip(observed["contacts"], frame["contacts"]):
        assert a["node"] == b["node"] and a["support"] == b["support"]
        assert math.dist(a["worldSole"], b["worldSole"]) < .00001
    for layer in ["context-skeleton", "presented", "isolated-color"]:
        (out / (layer + ".png")).write_bytes(binary(c, result["captures"][layer]))
    assert c("run.inspect", run=setup["run"]) == before
    (out / "seek-pose.json").write_text(json.dumps(dict(frame=result["frameStamp"], record=row,
                                                       joints=result["jointCount"], unchanged=result["unchanged"]), indent=2))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--prepared", type=Path, help="Previously licensed prepared character .asset.json")
    parser.add_argument("--native-only", action="store_true")
    parser.add_argument("--probe-only", action="store_true", help="Use prior setup and WebGPU frame records in --out")
    args = parser.parse_args()
    out = args.out.resolve() if args.out else Path(tempfile.mkdtemp(dir=root/"target", prefix="locomotion-"))
    out.mkdir(exist_ok=True, parents=True)
    c = Client(args.engine.resolve(), out / "state")
    c.env.pop("ENGINE_SOCKET", None)
    if args.probe_only:
        setup = json.loads((out / "setup.json").read_text())
        c.session = setup["session"]
        probe(c, setup, out)
        print("Seek and contact readback passed", out)
        return
    revision, report = seed(c, out, args.prepared)
    stats, motion = search(c, report, args.prepared, out)
    if not args.prepared:
        revision = retarget(c, revision, out)
    print("Transitions", stats, flush=True)
    build = scene(c, revision, motion)
    setup = native(c, build, motion)
    setup.update(search=stats, motion=motion)
    (out / "setup.json").write_text(json.dumps(setup, indent=2))
    if not args.native_only:
        subprocess.run(["node", "tests/plugins/model-locomotion.mjs", str(out)], cwd=root, check=True, timeout=240)
        probe(c, setup, out)
    print("Locomotion check passed", out, flush=True)


if __name__ == "__main__":
    main()
