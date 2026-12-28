"""End-to-end P0-04 check. All measurements come through public operations."""
import argparse
import base64
import hashlib
import json
import math
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, await_build, root


def make_character():
    parts = []
    joints = []

    def body(kind, at, size, color, roughness=.34, metallic=.19, **extra):
        parts.append(dict(kind=kind, translation=at, size=size, color=color,
                          roughness=roughness, metallic=metallic, segments=16, **extra))

    def bone(name, at, parent=None, **extra):
        if parent:
            extra["parent"] = parent
        joints.append(dict(name=name, position=at, **extra))

    shell, trim, accent, glow = "#e8e5dc", "#252e42", "#fa6228", "#53eaff"
    bone("hip", [0, .78, 0], radius=.22)
    bone("spine", [0, 1.02, 0], "hip", radius=.33)
    bone("neck", [0, 1.37, 0], "spine")
    bone("head", [0, 1.59, 0], "neck", tip=[0, 1.91, 0], radius=.3)
    body("capsule", [0, 1.085, 0], [.54, .65, .39], shell)
    body("box", [0, 1.08, .18], [.31, .21, .07], accent, bevel=.17)
    body("sphere", [0, 1.083, .22], [.107, .107, .036], glow, emission=1)
    body("cylinder", [0, 1.42, 0], [.22, .2, .22], trim, .16, .6)
    body("box", [0, 1.7, 0], [.72, .51, .51], shell, bevel=.22)
    body("box", [0, 1.68, .20], [.61, .30, .2], trim, .17, .39, bevel=.25)
    body("box", [0, .79, 0], [.43, .21, .3], trim, bevel=.13)
    for side, sign in (("L", 1), ("R", -1)):
        x = lambda value: value * sign
        body("sphere", [x(.142), 1.695, .302], [.078, .104, .03], glow, emission=1.5)
        body("sphere", [x(.353), 1.69, -.03], [.145, .235, .245], accent)
        bone("arm." + side, [x(.33), 1.27, 0], "spine", radius=.11)
        bone("elbow." + side, [x(.425), 1.02, 0], "arm." + side, radius=.12)
        bone("wrist." + side, [x(.425), .78, 0], "elbow." + side, tip=[x(.425), .70, .02], radius=.135)
        body("sphere", [x(.348), 1.27, 0], [.224, .218, .24], accent)
        body("capsule", [x(.408), 1.132, 0], [.16, .266, .16], shell)
        body("sphere", [x(.425), 1, 0], [.168, .168, .168], trim)
        body("capsule", [x(.425), .888, 0], [.174, .217, .17], shell)
        body("sphere", [x(.425), .73, .015], [.178, .207, .19], trim)
        bone("thigh." + side, [x(.14), .72, 0], "hip")
        bone("knee." + side, [x(.153), .44, .012], "thigh." + side)
        bone("ankle." + side, [x(.16), .135, 0], "knee." + side, tip=[x(.16), .07, .163])
        body("capsule", [x(.15), .577, 0], [.21, .326, .217], shell)
        body("sphere", [x(.154), .42, 0], [.205, .204, .213], trim)
        body("capsule", [x(.158), .27, 0], [.19, .276, .205], shell)
        body("box", [x(.16), .085, .051], [.242, .17, .369], accent, bevel=.17)
    def rotation(node, z):
        return dict(node=node, path="rotation", times=[0, .75, 1.5],
                    values=[[0, 0, 0, 1], [0, 0, math.sin(z / 2), math.cos(z / 2)], [0, 0, 0, 1]])
    rig = dict(type="custom", smooth=1, softness=.24, joints=joints, testPose=False)
    gesture = dict(name="wave", channels=[rotation("arm.L", .8), rotation("elbow.L", .82), rotation("neck", -.12)])
    return dict(id="unit", geometry=dict(parts=parts), author="Engine diagnostics",
                license="Original test geometry", distribute=True,
                settings=dict(rig=rig, animations=[gesture], threshold=48, triangles=22000, coarseTriangles=3000))


def author(client, out):
    fixture = out / "project"
    client("project.create", path=str(fixture), template="blank", requestKey="create")
    opened = client("session.open", project=str(fixture), requestKey="open")
    client.session = opened["session"]
    model = client("models.prepare", **make_character(), base=opened["revision"], requestKey="model")
    screen = [
        dict(kind="box", size=[1.37, 1.20, .17], color="#174059", roughness=.37, bevel=.042),
        dict(kind="box", size=[1.30, .033, .03], color="#eefdfd", translation=[0, .481, .083]),
        dict(kind="box", size=[.14, .14, .03], color="#fc642d", translation=[.508, .325, .082], bevel=.08),
    ]
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#48556a")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=(
            "@deterministic\n"
            "pub fn step(_state: str, input: str) -> Result<str, str> {\n"
            '    let ci = std.json.Cursor.new(input)\n'
            '    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }\n'
            '    .Ok("{\\"state\\":{\\"n\\":${tick}}}")\n'
            "}\n"
        )),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[3, 2.7, 7])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 1.2, 0], fov=50)),
        dict(op="create", id="pilot", at=[0, .12, 0], components={
            "Driver": {}, "Visual": dict(kind="model", asset="unit", clip="wave")}),
        dict(op="create", id="screen", at=[-.46, .61, .68], components={
            "Visual": dict(parts=screen),
            "Body": dict(kind="static", terrain=False, shape=dict(type="box", halfExtents=[.685, .6, .085]))}),
        dict(op="create", id="barrier", at=[-.46, 0, .68], components={"Collider": dict(radius=.54)}),
        dict(op="create", id="studio", at=[0, 1.82, -1.95], components={
            "Visual": dict(kind="box", size=[13, 4.0, .2], color="#475975", roughness=.83)}),
    ]
    revision = client("scene.patch", base=model["revision"], ops=ops, requestKey="scene")["revision"]
    job = client("build.create", revision=revision, requestKey="build")
    build = await_build(client, job)
    assert build["state"] == "succeeded", build
    build = build["result"]["build"]
    run = client("run.start", build=build, requestKey="start")["run"]
    step = client("run.step", run=run, expectedTick=0, ticks=42, requestKey="step")
    assert step["tick"] == 42
    return dict(session=client.session, revision=revision, build=build, run=run, tick=42, digest=step["digest"])


def binary(client, artifact):
    result = bytearray()
    pos = 0
    while pos is not None:
        part = client("artifact.read", id=artifact, offset=pos, bytes=262144)
        result.extend(base64.b64decode(part["data"]))
        pos = part["next"]
    assert len(result) == part["bytes"]
    return result


def reject(client, op, message, **kwargs):
    try:
        client(op, **kwargs)
    except RuntimeError as exc:
        assert message in str(exc), exc
        return
    raise AssertionError("Unexpected acceptance for " + op)


def capture(client, out, setup):
    camera = dict(eye=[.85, 1.61, 4.34], target=[0, 1.078, 0], fov=32, sun=[.6, 1, .85],
                  exposure=1.05, strength=3.45, fog=.001)
    pinned = dict(build=setup["build"], run=setup["run"], camera=camera, entity="pilot")
    passes = ["color", "albedo", "material", "ids", "materialIds", "depth", "deviceDepth",
              "normals", "velocity", "direct", "indirect", "specular", "shadow", "bounce",
              "emission", "fog", "wireframe", "cost"]
    overlays = ["bounds", "colliders", "skeleton", "joints", "navigation"]
    navigation = dict(center=[0, .15], size=[5, 4], radius=.22, samples=[33, 25], path=[[-2, .6], [2, .6]])
    request = dict(**pinned, passes=passes, overlays=overlays, navigation=navigation, requestKey="paired")
    before = client("run.inspect", run=setup["run"])
    source = client("scene.query", id="camera")
    data = client("view.diagnose", **request)
    (out / "paired.json").write_text(json.dumps(data, indent=2))
    assert data["verdict"] == "pass", data
    assert client("view.diagnose", **request) == data
    assert data["summary"]["unchanged"] and all(data["unchanged"].values())
    assert data["frameStamp"]["digest"] == setup["digest"]
    assert data["frameStamp"]["run"] == setup["run"] and data["frameStamp"]["tick"] == 42
    assert 0 < data["visibleFraction"] < 1 and data["occluders"][0]["id"] == "screen"
    assert abs(data["groundGap"]["metres"] - .12) < .03, data["groundGap"]
    assert data["jointCount"] == 16
    for key in overlays:
        assert data["overlays"][key]["available"], data["overlays"][key]
    for scope in ["context", "isolated"]:
        assert data["measurements"][scope]["cost"]["frontMismatchPixels"] == 0
        for channel in passes:
            assert data["captures"][scope + "-" + channel]
            assert data["buffers"][scope][channel]
    print("Paired capture", data["frameStamp"], data["visibility"], flush=True)
    assert client("scene.query", id="camera") == source
    assert client("run.inspect", run=setup["run"]) == before
    assert client("session.attach")["revision"] == setup["revision"]
    return data, pinned


def inspect(client, out, setup, data, pinned):
    report, captures, buffers = data["evidence"], data["captures"], data["buffers"]
    def table(name, **kwargs):
        return client("view.records", evidence=report, table=name, **kwargs)
    joints = table("joints", limit=3)
    assert joints["total"] == 16 and joints["cursor"]
    more = table("joints", limit=3, cursor=joints["cursor"])
    assert joints["rows"][0] != more["rows"][0]
    reject(client, "view.records", "cursor_expired", evidence=report, table="bounds", cursor=joints["cursor"])
    head = table("joints", query="head")["rows"][0]
    assert head["projected"]["inside"] and head["world"][1] > 1.3
    for t in ["navigation", "path", "draws", "bounds", "labels", "visuals", "materials", "assets", "conditions"]:
        assert table(t)["total"] > 0, t
    assert table("colliders", query="screen")["total"] == 1
    submissions = table("submissions", limit=100)
    assert submissions["total"] == data["summary"]["submissions"] and not data["summary"]["omittedSubmissions"]
    assert sum(v["indexedTriangles"] for v in submissions["rows"]) == sum(v["indexedTriangles"] for v in data["draws"].values())
    assert "0" in "".join(row["cells"] for row in table("navigation")["rows"])
    first = data["visibility"]["firstVisiblePixel"]
    blocked = data["visibility"]["firstHiddenPixel"]
    foreground = client("view.buffer", artifact=buffers["context"]["ids"], points=[first, blocked])
    subject = client("view.buffer", artifact=buffers["isolated"]["depth"], points=[first, blocked])
    assert all(v["tag"] == data["subject"]["low"] for v in subject["rows"])
    assert foreground["rows"][1]["tag"] == data["occluders"][0]["tag"]
    assert foreground["rows"][1]["world"][2] > subject["rows"][1]["world"][2]
    assert foreground["rows"][1]["axialMetres"] < subject["rows"][1]["axialMetres"]
    sight = zlib.decompress(binary(client, buffers["context"]["sight"]))
    i = (blocked[0] + blocked[1] * data["frameStamp"]["viewport"]["width"]) * 16
    tag, kind, depth, device = struct.unpack_from("<IIff", sight, i)
    assert tag == foreground["rows"][1]["tag"] and kind > 0
    assert depth == foreground["rows"][1]["axialMetres"] and 0 <= device <= 1
    normal = client("view.buffer", artifact=buffers["isolated"]["normals"], points=[first])["rows"][0]["values"]
    assert abs(math.sqrt(sum(normal[k] ** 2 for k in "xyz")) - 1) < .01, normal
    samples = client("view.buffer", artifact=buffers["context"]["material"], selection="subject", samples=True, limit=4)
    assert samples["total"] == data["visibility"]["visible"] and samples["cursor"]
    reject(client, "view.buffer", "cursor_expired", artifact=buffers["context"]["material"], samples=True,
           selection="all", cursor=samples["cursor"])
    assert 0 < samples["stats"]["roughness"]["mean"] <= 1
    cost = client("view.buffer", artifact=buffers["context"]["cost"])
    assert cost["stats"]["raster"]["sum"] == data["measurements"]["context"]["cost"]["total"]["raster"]
    assert cost["stats"]["raster"]["max"] > 1
    raw = client("view.buffer", artifact=buffers["isolated"]["velocity"], selection="covered")
    assert max(abs(raw["stats"]["xPixels"][k]) for k in ("min", "max")) > .01
    comparable = client("view.compare", left=captures["context-color"], right=captures["isolated-color"], threshold=0)
    assert comparable["conditionsMatch"] and comparable["scopes"]["paired"] and comparable["difference"]["changed"] > 0, comparable
    assert comparable["difference"]["includeAlpha"] and comparable["difference"]["alphaChanged"] > 0
    copy = client("view.compare", left=captures["presented"], right=captures["presented"])
    assert copy["conditionsMatch"] and copy["difference"]["changed"] == 0
    tone = client("material.measure", artifact=captures["presented"], region=[230, 30, 196, 271])
    assert .01 < tone["luma"] < .99 and tone["rmsContrast"] > .02
    single = client("view.diagnose", **pinned, isolate=False, tick=30, passes=["color"], overlays=[],
                    requestKey="earlier")
    assert single["verdict"] == "pass" and single["frameStamp"]["tick"] == 30, json.dumps(single)[:3000]
    compare = client("view.compare", left=single["captures"]["context-color"], right=captures["context-color"])
    assert not compare["conditionsMatch"] and "tick" in compare["mismatches"]
    reject(client, "view.diagnose", "horizon", **pinned, tick=43, requestKey="invalid-tick")
    reject(client, "view.diagnose", "budget", **pinned, width=16384, height=16384, requestKey="invalid-size")
    rpc = {"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {
        "name": "view_buffer", "arguments": dict(session=client.session, artifact=buffers["context"]["depth"],
                                                    points=[first, blocked])}}
    mcp = subprocess.run([client.binary, "mcp", "--tools", "view"], env=client.env, cwd=root,
                         input=json.dumps(rpc) + "\n", text=True, capture_output=True, timeout=30, check=True)
    assert json.loads(mcp.stdout)["result"]["structuredContent"]["rows"] == foreground["rows"]
    panels = [("presented", "WebGPU presentation"), ("context-color", "Context"), ("isolated-color", "Isolated"),
              ("context-ids", "Object IDs"), ("context-depth", "Axial depth"), ("context-normals", "World normals"),
              ("context-wireframe", "Wireframe"), ("context-bounds", "Posed bounds"), ("context-skeleton", "Skeleton"),
              ("context-joints", "Joint pivots"), ("context-colliders", "Colliders"), ("context-navigation", "Navigation"),
              ("isolated-albedo", "Base color"), ("isolated-material", "Roughness · metal · AO"),
              ("isolated-velocity", "Screen velocity"), ("isolated-direct", "Direct light"),
              ("isolated-indirect", "Indirect diffuse"), ("isolated-specular", "Specular"),
              ("isolated-emission", "Emission"), ("context-shadow", "Shadow visibility"),
              ("context-cost", "Raster fragments")]
    sheet = client("view.sheet", tiles=[dict(artifact=captures[k], label=label) for k, label in panels],
                   columns=3, tileWidth=420, requestKey="proof-sheet")
    assert not sheet["warnings"], sheet["warnings"]
    for name in ("presented", "context-color", "isolated-color", "context-skeleton"):
        (out / (name + ".png")).write_bytes(binary(client, captures[name]))
    (out / "sheet.png").write_bytes(binary(client, sheet["image"]))
    assert client("run.inspect", run=setup["run"])["digest"] == setup["digest"]
    return dict(sheet=sheet["image"], head=head, foreground=foreground["rows"], subject=subject["rows"],
                matched=comparable, mismatched=compare, tone=tone, earlier=single["evidence"])


def _check_material_reference(observation, reference):
    scope = reference.get("scope", "isolated")
    selection = reference.get("selection", "subject")
    checks = []
    verdict = observation.get("verdict")
    if verdict != "pass":
        return {"pass": False, "checks": checks, "reason": observation.get("reason") or verdict}
    tests = reference.get("tests") or []
    if not tests:
        raise ValueError("Supply at least one material test")
    buffers = observation["buffers"]
    passed = True
    for rule in tests:
        key = rule["buffer"]
        measurement = buffers.get(key)
        if not measurement or not measurement.get("artifact"):
            raise ValueError("Missing measured pass " + key)
        row = measurement["stats"].get(rule["channel"])
        if not row:
            raise ValueError(f"Unknown channel {rule['channel']} in {key}")
        statistic = rule.get("statistic", "mean")
        observed = row.get(statistic)
        tolerance = rule.get("tolerance", 0)
        minimum = rule["target"] - tolerance if "minimum" not in rule else rule["minimum"]
        maximum = rule["target"] + tolerance if "maximum" not in rule else rule["maximum"]
        if not (minimum <= maximum):
            raise ValueError("Choose target and tolerance or a min/max range")
        valid = (row.get("invalid", 0) == 0 and row.get("count", 0) > 0
                 and observed is not None and minimum <= observed <= maximum)
        checks.append(dict(buffer=key, channel=rule["channel"], statistic=statistic,
                           minimum=minimum, maximum=maximum, observed=observed,
                           count=row["count"], artifact=measurement["artifact"],
                           region=measurement.get("region"), **{"pass": valid}))
        if not valid:
            passed = False
    return {"pass": passed, "checks": checks, "evidence": observation.get("evidence"),
            "scope": scope, "selection": selection}


def light_study(client, out, setup, pinned):
    # Pure-Venom light-study & material reference program (mirrors `examples/programs/lib/diagnostics.venom`).
    setups = [
        dict(label="Morning", sun=[-.7, 1, .9], strength=3.5),
        dict(label="Copper rim", sun=[.8, .4, -.6], strength=5,
             lights=[dict(pos_radius=[-1.5, 1.7, 1, 5], color_watts=[1, .21, .06, 30])]),
        dict(label="Cool fill", sun=[0, 1, 0], strength=.35,
             lights=[dict(pos_radius=[1.4, .95, 1, 4], color_watts=[.05, .56, 1, 30])]),
    ]
    cameras = [{**pinned["camera"], **{k: v for k, v in item.items() if k in ("sun", "strength", "lights")}}
               for item in setups]
    columns = ["color", "direct", "indirect", "specular"]
    passes = columns + ["material"]
    calls = [
        {"op": "view.diagnose", "args": {
            "build": "$input.pinned.build", "run": "$input.pinned.run", "entity": "screen",
            "width": 240, "height": 160, "warmup": 3, "passes": ["albedo", "material"], "overlays": [],
            "camera": {"eye": [-0.46, 0.61, 2.02], "target": [-0.46, 0.61, 0.68], "rain": 0},
            "requestKey": "$task/swatch",
        }},
        {"op": "view.buffer", "args": {
            "artifact": "$calls.0.buffers.isolated.albedo", "selection": "subject",
            "region": "$input.reference.region",
        }},
        {"op": "view.buffer", "args": {
            "artifact": "$calls.0.buffers.isolated.material", "selection": "subject",
            "region": "$input.reference.region",
        }},
    ]
    for i in range(len(setups)):
        calls.append({"op": "view.diagnose", "args": {
            "build": "$input.pinned.build", "run": "$input.pinned.run", "entity": "$input.pinned.entity",
            "width": 432, "height": 260, "warmup": 5, "passes": passes, "overlays": [], "isolate": True,
            "camera": f"$input.cameras.{i}", "requestKey": f"$task/preview/sample-{i}",
        }})
    for i in range(len(setups)):
        calls.append({"op": "view.buffer", "args": {
            "artifact": f"$calls.{3 + i}.buffers.isolated.material", "selection": "subject",
        }})
    tiles = [
        {"label": f"{item['label']} · {ch}", "artifact": f"$calls.{3 + i}.captures.isolated-{ch}"}
        for i, item in enumerate(setups) for ch in columns
    ]
    calls.append({"op": "view.sheet", "args": {
        "columns": len(columns), "tileWidth": 330, "tiles": tiles, "requestKey": "$task/preview/sheet",
    }})
    ret = {
        "swatch": {
            "verdict": "$calls.0.verdict", "reason": "$calls.0.reason", "evidence": "$calls.0.evidence",
            "buffers": {
                "albedo": {"artifact": "$calls.0.buffers.isolated.albedo", "stats": "$calls.1.stats", "region": "$calls.1.region"},
                "material": {"artifact": "$calls.0.buffers.isolated.material", "stats": "$calls.2.stats", "region": "$calls.2.region"},
            },
        },
        "samples": [
            {
                "label": item["label"],
                "verdict": f"$calls.{3 + i}.verdict",
                "reason": f"$calls.{3 + i}.reason",
                "frame": f"$calls.{3 + i}.frameStamp",
                "evidence": f"$calls.{3 + i}.evidence",
                "color": f"$calls.{3 + i}.captures.isolated-color",
                "visibleFraction": f"$calls.{3 + i}.visibleFraction",
                "tone": f"$calls.{3 + i}.measurements.isolated.tone",
                "buffers": {"material": {
                    "artifact": f"$calls.{3 + i}.buffers.isolated.material",
                    "stats": f"$calls.{6 + i}.stats",
                    "region": f"$calls.{6 + i}.region",
                }},
            }
            for i, item in enumerate(setups)
        ],
        "sheet": "$calls.9.image",
        "warnings": "$calls.9.warnings",
    }
    payload = json.dumps({"calls": calls, "return": ret}, separators=(",", ":"), ensure_ascii=False)
    program = (
        "@deterministic\n"
        "pub fn run(_state: str, _input: str) -> Result<str, str> {\n"
        f'    .Ok(r#"{payload}"#)\n'
        "}\n"
    )
    reference = [dict(buffer="albedo", channel=k, target=(v / 255) ** 2, tolerance=.002)
                 for k, v in zip(["red", "green", "blue"], [23, 64, 89])]
    reference += [dict(buffer="material", channel="roughness", target=.37, tolerance=.006),
                  dict(buffer="material", channel="metallic", target=0, tolerance=.002)]
    swatch_ref = dict(region=[108, 68, 24, 24], tests=reference)
    wrong_ref = dict(region=[108, 68, 24, 24],
                     tests=[dict(buffer="material", channel="metallic", target=1, tolerance=.1)])
    study_ref = dict(tests=[
        dict(buffer="material", channel="metallic", minimum=.15, maximum=.35),
        dict(buffer="material", channel="roughness", minimum=.15, maximum=.5),
    ])
    response = client("script.run", source=program, input=dict(
        pinned=pinned, reference=swatch_ref, cameras=cameras), requestKey="inspect-study")
    raw = response["result"]
    good = _check_material_reference(raw["swatch"], swatch_ref)
    wrong = _check_material_reference(raw["swatch"], wrong_ref)
    first_stamp = None
    study_pass = True
    rows = []
    for sample in raw["samples"]:
        if sample.get("verdict") != "pass":
            study_pass = False
        stamp = sample["frame"]
        if first_stamp is None:
            first_stamp = stamp
        elif any(stamp.get(k) != first_stamp.get(k) for k in ("digest", "tick", "recording", "build", "alpha")):
            study_pass = False
        check = _check_material_reference(sample, study_ref)
        if not check["pass"]:
            study_pass = False
        rows.append(dict(label=sample["label"], frame=stamp, evidence=sample["evidence"],
                         color=sample["color"], visibleFraction=sample["visibleFraction"],
                         tone=sample["tone"], check=check))
    study = {"pass": study_pass, "samples": rows, "sheet": raw["sheet"], "warnings": raw["warnings"]}
    result = dict(good=good, wrong=wrong, study=study)
    (out / "study.json").write_text(json.dumps(result, indent=2))
    assert result["good"]["pass"] and not result["wrong"]["pass"], result
    assert study["pass"] and not study["warnings"], study
    assert len(rows) == 3 and all(row["frame"]["digest"] == setup["digest"] for row in rows)
    assert max(row["tone"]["luma"] for row in rows) - min(row["tone"]["luma"] for row in rows) > .04
    assert max(row["visibleFraction"] for row in rows) == min(row["visibleFraction"] for row in rows)
    change = client("view.compare", left=rows[0]["color"], right=rows[1]["color"])
    assert not change["conditionsMatch"] and "camera" in change["mismatches"]
    assert client("run.inspect", run=setup["run"])["digest"] == setup["digest"]
    (out / "lights.png").write_bytes(binary(client, study["sheet"]))
    return dict(calls=response["calls"], sheet=study["sheet"], samples=rows, reference=result["good"])


def bundled_frame(client, pinned):
    options = dict(build=pinned["build"], run=pinned["run"], camera=pinned["camera"],
                   resolution=[320, 180], tick=30, passes="all", previewStops={"indirect": 3})
    calls = [
        {"op": "render.capture", "args": {
            "build": "$input.build", "run": "$input.run", "camera": "$input.camera",
            "resolution": "$input.resolution", "tick": "$input.tick", "passes": "$input.passes",
            "previewStops": "$input.previewStops", "requestKey": "$task/studio/1",
        }},
        {"op": "view.buffer", "args": {"artifact": "$calls.0.buffers.sight", "points": [[160, 90]]}},
        {"op": "view.buffer", "args": {"artifact": "$calls.0.buffers.sight", "region": [140, 70, 40, 40]}},
        {"op": "view.compare", "args": {"left": "$calls.0.captures.normals", "right": "$calls.0.captures.normals"}},
        {"op": "render.export", "args": {"manifest": "$calls.0.manifest", "path": "./frame30", "requestKey": "$task/studio/2"}},
    ]
    ret = {
        "frame": "$calls.0",
        "center": {"sight": "$calls.1.rows.0"},
        "stats": {"sight": "$calls.2.stats"},
        "diff": "$calls.3",
        "files": "$calls.4",
    }
    payload = json.dumps({"calls": calls, "return": ret}, separators=(",", ":"), ensure_ascii=False)
    script = (
        "@deterministic\n"
        "pub fn run(_state: str, _input: str) -> Result<str, str> {\n"
        f'    .Ok(r#"{payload}"#)\n'
        "}\n"
    )
    data = client("script.run", input=options, source=script, requestKey="bundle30")["result"]
    frame = data["frame"]
    assert frame["frameStamp"]["tick"] == 30 and len(frame["captures"]) == 35 and {"skin", "cloud"} <= set(frame["captures"])
    assert frame["buffers"]["depth"] == frame["buffers"]["objectIds"]
    assert data["stats"]["sight"]["tag"]["count"] == 1600
    assert data["center"]["sight"]["pixel"] == [160,90] and not data["diff"]["difference"]["changed"]
    path = Path(data["files"]["path"])
    assert (path / "beauty.png").is_file() and (path / "sight.bin").is_file()
    saved = json.loads((path / "frame.json").read_text())
    assert saved["frameStamp"] == frame["frameStamp"]
    for channels in saved["files"].values():
        for channel in channels.values():
            assert channel["metadata"]["frameStamp"] == frame["frameStamp"]
            assert hashlib.sha256((path / channel["file"]).read_bytes()).hexdigest() == channel["sha256"]
    reject(client, "render.export", "single directory", manifest=frame["manifest"], path="../bad", requestKey="unsafe-frame")
    reject(client, "render.capture", "duplicate pass", passes=["objectIds","ids"], requestKey="duplicate-frame")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--no-light-study", action="store_true")
    opt = parser.parse_args()
    out = opt.out.resolve() if opt.out else Path(tempfile.mkdtemp(dir=root / "target", prefix="diagnostics-"))
    out.mkdir(parents=True, exist_ok=True)
    client = Client(opt.engine.resolve(), out / "state")
    client.env.pop("ENGINE_SOCKET", None)
    guide = client("describe", name="view.diagnose")
    assert guide["inputSchema"]["properties"]["width"]["default"] == 640
    assert guide["examples"][0]["entity"] == "pilot"
    setup_path = out / "setup.json"
    if opt.resume:
        setup = json.loads(setup_path.read_text())
        client.session = setup["session"]
    else:
        setup = author(client, out)
        setup_path.write_text(json.dumps(setup, indent=2))
    data, pinned = capture(client, out, setup)
    bundled_frame(client, pinned)
    measurements = inspect(client, out, setup, data, pinned)
    result = dict(setup=setup, evidence=data["evidence"], visibility=data["visibility"], jointCount=data["jointCount"],
                  groundGap=data["groundGap"], unchanged=data["unchanged"], checks=measurements)
    if not opt.no_light_study:
        result["lightStudy"] = light_study(client, out, setup, pinned)
    (out / "proof.json").write_text(json.dumps(result, indent=2))
    print("P0-04 check passed", out)


if __name__ == "__main__":
    main()
