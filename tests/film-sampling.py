"""Two-take camera sampling controls and receipts through the public engine API."""
import argparse
import copy
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory

from engine_fixture import Project
from gpu_fixture import Client, await_build, digest, key, root

MAX = (1 << 32) - 1
SHOT = dict(id="fixed", range=[0, 1], camera="game", startTick=2, speed=.4)
TIMELINE = dict(version=1, title="Sampling control", fps=[24, 1], shutter=180, aspect=[8, 5],
                sensorMm=36, shots=[SHOT])
FORMAT = dict(preset="preview", width=256, height=160, temporal=3, spatial=1, warmup=1,
              outputs=["png"], passes=["depth"])


def striped_scene(c, out):
    project = out/"project"
    c("project.create", path=str(project), template="blank", requestKey=key())
    opened = c("session.open", project=str(project), requestKey=key())
    c.session = opened["session"]
    ops = [
        dict(op="game.set", field="play",
             value=dict(sdk={"version": 1}, controls=dict(move=False, look=False), state=dict(step=0))),
        dict(op="terrain.configure", value=dict(form="flat", water="dry")),
        dict(op="script.set", id="game", source="""
function step(f){
  f.state.step=f.tick
  return {camera:{eye:[0,1.5,4],target:[0,1.5,0],fov:40}}
}
return {step}"""),
    ]
    # Subpixel-sensitive vertical edges with a stable world and no plugins.
    for i in range(-9, 10):
        box = dict(kind="box", size=[.092, 1.85, .14], emission=.55,
                   color="#f1b241" if i % 2 == 0 else "#12becb")
        ops.append(dict(op="create", id=f"edge{i + 9}", at=[i*.194, 1.5, 0], components={"Visual": box}))
    revision = c("scene.patch", base=opened["revision"], ops=ops, requestKey=key())["revision"]
    job = await_build(c, c("build.create", revision=revision, requestKey=key()))
    assert job["state"] == "succeeded", job
    build = job["result"]["build"]
    assert c("build.verify", build=build)["verified"] > 0
    wasm = next((project/".engine"/"builds"/build).rglob("player_bg.wasm"))
    return dict(build=build, revision=revision, playerSha256=digest(wasm))


def take(c, build, label):
    run = c("run.start", build=build, seat=0, requestKey=key())["run"]
    command = dict(id=label, tick=5, action="input", input={})
    c("run.input", run=run, expectedTick=0, command=command, requestKey=key())
    c("run.step", run=run, expectedTick=0, ticks=5, requestKey=key())
    original = c("run.recording", run=run)["recording"]
    c("run.step", run=run, expectedTick=5, ticks=1, requestKey=key())
    extended = c("run.recording", run=run)["recording"]
    c("run.stop", run=run, expectedTick=6, requestKey=key())
    return [dict(build=build, recording=r, sequence=TIMELINE) for r in (original, extended)]


def rejected(c, op, **args):
    try:
        c(op, **args, requestKey=key())
    except RuntimeError as e:
        assert "sampling" in str(e).lower(), e
        return
    raise AssertionError(f"unexpected success in {op}")


def frame(c, result, n):
    schedule = c("film.schedule", plan=result["plan"], frame=0)
    assert schedule["take"] == result["take"]
    assert schedule["integrated"]
    assert schedule["samplingSeed"] == result["samplingSeed"] == n
    assert schedule["sampling"] == result["sampling"]
    assert schedule["sampling"]["mode"] == ("take" if n is None else "explicit")
    assert schedule["total"] == 3
    for index, row in enumerate(schedule["rows"]):
        assert row["seed"] == schedule["rows"][0]["seed"]
        assert math.isclose(row["takeTick"], 2 + (2 + index)/6)
        assert math.isclose(row["weight"], 1/3)
    return schedule


def public_plan(c, source, n=None, **changes):
    options = {**source, **FORMAT, **changes}
    if n is not None:
        options["samplingSeed"] = n
    result = c("film.plan", **options, requestKey=key())
    assert result["take"] == source["recording"]["integrity"]
    return result, frame(c, result, n)


def controls(row):
    # Return every camera/sample field except the three perturbed optical values.
    rest = copy.deepcopy(row)
    rest.pop("seed")
    jitter = [rest["camera"].pop(k) for k in ("eye", "target", "filmShift")]
    return rest, jitter


def record(result, schedule):
    first = schedule["rows"][0]
    return dict(plan=result["plan"], take=result["take"], stateHash=result["stateHash"],
                eventHash=result["eventHash"], samplingSeed=result["samplingSeed"],
                rotation=first["seed"], schedule=schedule["sha256"],
                ticks=[r["takeTick"] for r in schedule["rows"]], firstShift=first["camera"]["filmShift"],
                optics=[{k:r["camera"][k] for k in ("eye","target","filmShift")} for r in schedule["rows"]])

def schedules(c, a, b, extended):
    assert a["recording"]["digest"] == b["recording"]["digest"]
    assert a["recording"]["inputs"][0]["id"] == "shotA" and b["recording"]["inputs"][0]["id"] == "shotB"
    # The label and consequent recording fingerprint are the only differences.
    left, right = [copy.deepcopy(v["recording"]) for v in (a, b)]
    for item in (left, right):
        item.pop("integrity")
        item["inputs"][0].pop("id")
    assert left == right
    for seed in (-1, 1.2, None, "0", MAX + 1):
        rejected(c, "film.plan", **a, **FORMAT, samplingSeed=seed)
    report = {}
    for label, source in (("A", a), ("B", b), ("extended", extended)):
        plan, base = public_plan(c, source)
        pinned, shared = public_plan(c, source, 0)
        assert plan["plan"] != pinned["plan"]
        assert plan["take"] == pinned["take"]
        assert plan["stateHash"] == pinned["stateHash"]
        assert plan["eventHash"] == pinned["eventHash"]
        for old, fixed in zip(base["rows"], shared["rows"]):
            original, p = controls(old)
            after, q = controls(fixed)
            assert original == after and all(x != y for x, y in zip(p, q))
        if label == "A":
            expected, first = shared, pinned
        else:
            assert shared["rows"] == expected["rows"]
            assert shared["schedule"] == expected["schedule"]
            assert shared["take"] != expected["take"]
            if label == "B":
                assert pinned["stateHash"] == first["stateHash"]
                assert pinned["eventHash"] == first["eventHash"]
        report[label] = dict(takeDefault=record(plan, base), explicit=record(pinned, shared))
    assert len(set(row["takeDefault"]["rotation"] for row in report.values())) == 3
    other, alternate = public_plan(c, a, MAX)
    mcp = Project.mcp(c, "film.plan", **a, **FORMAT, samplingSeed=MAX, requestKey=key())
    assert mcp["plan"] == other["plan"] and mcp["samplingSeed"] == MAX
    assert alternate["schedule"] != expected["schedule"]
    for old, new in zip(expected["rows"], alternate["rows"]):
        before, p = controls(old)
        after, q = controls(new)
        assert before == after and p != q
    depth = [c("film.schedule", plan=r["plan"], frame=0, channel="depth") for r in (first, other)]
    assert depth[0]["rows"] == depth[1]["rows"]
    assert depth[0]["schedule"] == depth[1]["schedule"] and not depth[0]["integrated"]
    diff = c("film.diff", left=first["plan"], right=other["plan"])
    assert diff["channels"]["png"]["count"] == 1 and diff["channels"]["depth"]["count"] == 0
    assert not diff["globalImageChanges"]
    longer = dict(TIMELINE, shots=[dict(SHOT, range=[0, 2])])
    both, zero = public_plan(c, a, 0, sequence=longer)
    assert zero["rows"] == expected["rows"]
    one = c("film.schedule", plan=both["plan"], frame=1)
    partial = c("film.plan", **dict(a, sequence=longer), **FORMAT, frame=1, samplingSeed=0, requestKey=key())
    assert one["rows"] == c("film.schedule", plan=partial["plan"], frame=1)["rows"]
    _, renamed = public_plan(c, a, 0, sequence=dict(TIMELINE, shots=[dict(SHOT, id="other")]))
    rotations = [v["rows"][0]["seed"] for v in (expected, one, renamed)]
    assert len(set(rotations)) == 3
    for n in (None, 0, MAX):
        options = {**a, **FORMAT, "temporal": 1}
        if n is not None:
            options["samplingSeed"] = n
        pid = c("film.plan", **options, requestKey=key())["plan"]
        camera = c("film.schedule", plan=pid, frame=0)["rows"][0]["camera"]
        if n is None:
            center = camera
        assert camera == center and camera["filmShift"] == [0, 0]

    # The readback shape cannot enter the optical phase. Carry through zero in PS.
    via = c("script.run", source="""
const p = await call("film.plan", {...ctx.input, tileSize:64, requestKey:ctx.task+"/pin"})
const r = await call("film.schedule", {plan:p.plan, frame:0})
return {n:p.samplingSeed, rotation:r.rows[0].seed, schedule:r.schedule}
""", input=dict(**a, **FORMAT, samplingSeed=0), requestKey=key())["result"]
    assert via == dict(n=0, rotation=expected["rows"][0]["seed"], schedule=expected["schedule"])
    recipe = root/"examples/programs/cinema-sampling.psy"
    run = c("script.run", source=recipe.read_text(), requestKey=key(),
            input=dict(build=a["build"], sequence=TIMELINE, samplingSeed=MAX,
                       recordings=[a["recording"], b["recording"]], settings=FORMAT))["result"]
    assert run["sameSchedule"] and not run["sameTake"]
    assert run["samplingSeed"] == MAX and run["plans"][0]["schedule"] == alternate["sha256"]
    return dict(takes=report, alternate=record(other, alternate), script=via, recipe=run, mcpPlan=mcp["plan"],
                affectedChannels=diff["channels"], singleSampleCentered=True, shotFrameRotations=rotations,
                recipeSha256=digest(recipe), depthInvariant=True), first, other


def render(c, out, result):
    home = out/"project"/result["root"]
    pid, seed = result["plan"], result["samplingSeed"]
    if result["mode"] == "offline":
        print("Rendering", pid, "samplingSeed", seed, flush=True)
        done = await_build(c, c("film.render", plan=pid, requestKey=key()))
        assert done["state"] == "succeeded", done
    tested = c("film.verify", plan=pid)
    assert tested["valid"] and tested["samplingSeed"] == seed
    assert tested["sampling"]["mode"] == "explicit"
    schedule = frame(c, result, seed)
    assert schedule["matchesReceipt"]
    manifest = json.loads((home/"manifest.json").read_text())
    assert manifest["samplingSeed"] == manifest["settings"]["samplingSeed"] == seed
    assert manifest["take"] == result["take"]
    signed = json.loads((home/"frames/000000.json").read_text())
    assert signed["samplingSeed"] == signed["sample"]["samplingSeed"] == seed
    assert signed["sample"]["sampling"]["views"] == [dict(shot="fixed", seed=schedule["rows"][0]["seed"])]
    return dict(plan=pid, samplingSeed=seed, take=manifest["take"], png=digest(home/"png/000000.png"),
                depth=digest(home/"passes/depth/000000.exr"), receipt=digest(home/"frames/000000.json"))


def images(c, out, b, first, other):
    a_image = render(c, out, first)
    print("Rendering second recording as a preview", flush=True)
    b_preview = c("film.preview", **b, **FORMAT, samplingSeed=0, requestKey=key())
    b_image = render(c, out, b_preview)
    other_image = render(c, out, other)
    assert a_image["png"] == b_image["png"] != other_image["png"]
    assert a_image["depth"] == b_image["depth"] == other_image["depth"]
    def compare(right):
        return c("film.compare", left=first["plan"], right=right["plan"], frame=0,
                 mode="pixels", channels=["png", "depth"], decode=True)
    check, changed = compare(b_preview), compare(other)
    assert check["sameReportedDevice"] is not False
    assert not check["sameTake"] and not check["match"]
    channel = check["rows"][0]["channels"]["png"]
    assert channel["equalPixels"] and channel["sameSchedule"] and channel["equalFiles"], channel
    assert changed["sameTake"] and not changed["match"]
    new = changed["rows"][0]["channels"]["png"]
    assert not new["equalPixels"] and not new["sameSchedule"]
    for delta in (check, changed):
        depth = delta["rows"][0]["channels"]["depth"]
        assert depth["equalPixels"] and depth["sameSchedule"] and depth["equalFiles"]
    def rgb(row):
        return {k:row[k] for k in ("samples", "meanAbsolute8", "p99Absolute8", "maxAbsolute8")}
    args = dict(action="estimate", fromPreview=b_preview["plan"], quality="preview", resolution=[256, 160],
                temporal=3, spatial=1, warmup=1, audio=False, passes=["depth"])
    direct = c("film.direct", **args, requestKey=key())
    assert direct["samplingSeed"] == 0
    assert frame(c, direct, 0)["schedule"] == frame(c, first, 0)["schedule"]
    rejected(c, "film.direct", **args, samplingSeed=1)

    # Check both levels of provenance. Corrupt only a synthetic private fixture
    # that this test generated and restore its exact bytes before continuing.
    for path in ("manifest.json", "frames/000000.json"):
        receipt = out/"project"/first["root"]/path
        saved = receipt.read_bytes()
        modified = json.loads(saved)
        modified["samplingSeed"] = MAX
        try:
            receipt.write_text(json.dumps(modified))
            assert not c("film.verify", plan=first["plan"])["valid"]
        finally:
            receipt.write_bytes(saved)
    assert c("film.verify", plan=first["plan"])["valid"]
    return dict(left=a_image, right=b_image, changed=other_image, sameTake=check["sameTake"],
                strictMatch=check["match"], sameReportedDevice=check["sameReportedDevice"],
                sameSchedule=channel["sameSchedule"], equalPixels=channel["equalPixels"],
                sharedSeedRgb=rgb(channel), changedSeedRgb=rgb(new), decodedDepthEqual=True,
                promotedSeed=direct["samplingSeed"], changedReceiptRejected=True)


def verify(engine, out, headless):
    out.mkdir(parents=True, exist_ok=True)
    c = Client(engine.resolve(), out/"state")
    pin = out/"setup.json"
    if pin.is_file():
        source = json.loads(pin.read_text())
        c.session = source.pop("session")
    else:
        source = striped_scene(c, out)
        pin.write_text(json.dumps(dict(**source, session=c.session)))
    a, extended = take(c, source["build"], "shotA")
    b, _ = take(c, source["build"], "shotB")
    report, first, other = schedules(c, a, b, extended)
    report.update(engineSha256=digest(engine), source=source)
    print("Camera rotations", [t["takeDefault"]["rotation"] for t in report["takes"].values()],
          "locked", report["script"]["rotation"], flush=True)
    if not headless:
        report["pixels"] = images(c, out, b, first, other)
    (out/"report.json").write_text(json.dumps(report, indent=2)+"\n")
    print("Passed", out/"report.json")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--engine", type=Path, default=root/"target/release/engine")
    cli.add_argument("--out", type=Path)
    cli.add_argument("--headless", action="store_true", help="Only inspect sample schedules")
    args = cli.parse_args()
    if args.out:
        verify(args.engine, args.out.resolve(), args.headless)
    else:
        with TemporaryDirectory() as temporary:
            verify(args.engine, Path(temporary), args.headless)

