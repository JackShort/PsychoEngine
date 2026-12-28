"""Standalone public API acceptance test for skinned, animated blend shapes.

The local glTF is generated from equations here. No downloads, licensed
content, DCC tool or edited project files are needed.
"""
import argparse
import base64
import json
from math import cos, sin, sqrt, pi
from pathlib import Path
import struct

import sys as _sys; from pathlib import Path as _Path; _sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "plugins"))
from visual_diagnostics import Client, binary, reject, root
from author import workplace


def subtract(a, b):
    return tuple(x - y for x, y in zip(a, b))


def normal(du, dv):
    a, b, c = du
    x, y, z = dv
    out = (b * z - c * y, c * x - a * z, a * y - b * x)
    r = sqrt(sum(x * x for x in out))
    return tuple(x / r for x in out)


def crown(path):
    data = bytearray()
    views, accessors = [], []

    def view(raw):
        data.extend(b"\0" * ((-len(data)) % 4))
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=len(raw)))
        data.extend(raw)
        return len(views) - 1

    def values(rows, code="f", bounds=False, sparse=False):
        width = len(rows[0])
        meta = dict(componentType={"f": 5126, "H": 5123, "B": 5121}[code],
                    count=len(rows), type={1: "SCALAR", 2: "VEC2", 3: "VEC3", 4: "VEC4"}[width])
        if bounds:
            meta.update(min=list(map(min, zip(*rows))), max=list(map(max, zip(*rows))))
        pack = struct.Struct("<" + code * width).pack
        if sparse:
            ids = [i for i, v in enumerate(rows) if any(v)]
            indices = view(struct.pack("<" + "H" * len(ids), *ids))
            samples = view(b"".join(pack(*rows[i]) for i in ids))
            meta["sparse"] = dict(count=len(ids), indices=dict(bufferView=indices, componentType=5123),
                                  values=dict(bufferView=samples))
        else:
            meta["bufferView"] = view(b"".join(pack(*v) for v in rows))
        accessors.append(meta)
        return len(accessors) - 1

    def point(u, v, target=None):
        ridge = (1 + cos(8 * u)) / 2
        r = .51 + (.17 + .018 * cos(16 * u)) * cos(v)
        y = .305 * sin(v) + .04 * ridge
        if target == "open":
            r += .36 + .075 * sin(v)
            y *= .58
        elif target == "petals":
            r += (.12 + .24 * sin(v)) * ridge
            y += .24 * ridge
        elif target == "lift":
            y += .16 * max(0, sin(v)) ** 2
        elif target == "turn":
            u += .19 * sin(v)
        x = r * cos(u) + (.34 if target == "drift" else 0)
        return (x, y, -r * sin(u))

    def surface(u, v, target=None):
        epsilon = .0001
        du = subtract(point(u + epsilon, v, target), point(u - epsilon, v, target))
        dv = subtract(point(u, v + epsilon, target), point(u, v - epsilon, target))
        return point(u, v, target), normal(du, dv)

    angles, levels = 96, 24
    grid = [(2 * pi * i / angles, 2 * pi * j / levels) for i in range(angles) for j in range(levels)]
    positions, normals = zip(*(surface(u, v) for u, v in grid))
    colors, influences = [], []
    for u, v in grid:
        polished = (1 + cos(16 * u)) * .5
        raised = (sin(v) + 1) / 2
        metal = min(1., max(0., (raised - .62) * 4)) * (.7 + .3 * polished)
        colors.append(tuple(a + (b - a) * metal for a, b in zip((.018, .18, .24), (.94, .46, .082))))
        influences.append((1 - raised, raised, 0, 0))
    ids = []
    for i in range(angles):
        for j in range(levels):
            def ix(a, b):
                return (a % angles) * levels + (b % levels)
            a, b, c, d = ix(i, j), ix(i + 1, j), ix(i, j + 1), ix(i + 1, j + 1)
            ids.extend([(k,) for k in (a, b, c, c, b, d)])
    names = ["open", "petals", "lift", "turn", "drift"]
    targets = []
    for target in names:
        p, n = zip(*(surface(u, v, target) for u, v in grid))
        dp = [subtract(a, b) for a, b in zip(p, positions)]
        dn = [subtract(a, b) for a, b in zip(n, normals)]
        targets.append(dict(POSITION=values(dp, bounds=True, sparse=target == "lift"), NORMAL=values(dn)))
    primitive = dict(attributes=dict(POSITION=values(positions, bounds=True), NORMAL=values(normals),
                                     COLOR_0=values(colors), JOINTS_0=values([(0, 1, 0, 0)] * len(grid), "B"),
                                     WEIGHTS_0=values(influences)),
                     indices=values(ids, "H"), targets=targets, material=0)
    node_weights = [0, 0, .125, 0, 0]
    mesh = dict(primitives=[primitive], extras=dict(targetNames=names), weights=[0, 0, 0, 0, 0])
    times = values([(0,), (1,), (2,)], bounds=True)
    full = [1, 1, 1, .5, .75]
    weights = values([(x,) for x in node_weights + full + node_weights])
    shifts = values([(0, 0, 0), (0, .089, 0), (0, 0, 0)])
    clip = dict(name="bloom", samplers=[dict(input=times, output=weights), dict(input=times, output=shifts)],
                channels=[dict(sampler=0, target=dict(node=0, path="weights")),
                          dict(sampler=1, target=dict(node=2, path="translation"))])
    doc = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0, 1])], meshes=[mesh],
               nodes=[dict(mesh=0, skin=0, name="crown", weights=node_weights),
                      dict(name="base", children=[2]), dict(name="rim")],
               skins=[dict(joints=[1, 2])], animations=[clip],
               materials=[dict(pbrMetallicRoughness=dict(roughnessFactor=.29, metallicFactor=.58))],
               bufferViews=views, accessors=accessors, buffers=[dict(byteLength=len(data),
               uri="data:application/octet-stream;base64," + base64.b64encode(data).decode("ascii"))])
    path.write_text(json.dumps(doc, separators=(",", ":")))
    return names


CONTROLS = dict(morphs=[dict(node="crown", target="drift", weight=-.25, mix=.5)])


def author(client, out):
    fixture = out / "project"
    client("project.create", path=str(fixture), template="blank", requestKey="create")
    opened = client("session.open", project=str(fixture), requestKey="open")
    client.session = opened["session"]
    path = fixture / "assets/crown.gltf"
    path.parent.mkdir(exist_ok=True)
    names = crown(path)
    imported = client("asset.import", id="crown", path="assets/crown.gltf", author="Engine test",
                      license="Original generated geometry", distribute=True,
                      settings=dict(visual=True, triangles=6000, coarseTriangles=420, threshold=64),
                      base=opened["revision"], requestKey="import")
    report = imported["details"]["report"]
    assert report["morphTargets"] == len(names) and report["morphBytes"] == report["morphDeltas"] * 12
    assert report["triangles"] > 4 * report["coarseTriangles"] and report["joints"] == 2
    assert report["clips"][0]["channels"] == 3
    query = client("models.pose", table="morphs", id="crown", clip="bloom", seconds=.5, animation=CONTROLS)
    assert [r["target"] for r in query["rows"]] == names
    assert [r["weight"] for r in query["rows"]] == [.5, .5, .5625, .25, .0625], query
    assert query["summary"]["morphControls"] == 1
    assert client("models.inspect", table="morphs", id="crown")["rows"][2]["weight"] == .125
    reject(client, "models.pose", "morph", id="crown", animation=dict(morphs=[dict(
        node="#0", target="#3", weight=40)]))
    animation = dict(name="manual", channels=[dict(node="crown", path="weights", curve="step",
                                                   times=[0, .5], values=[[0] * 5, [1] * 5])])
    derived = client("models.prepare", id="crown-variant", source="crown",
                     settings=dict(animations=[animation], coarseTriangles=300, measure=True),
                     base=imported["revision"], requestKey="variant")
    for lod in ["coarse", "fine"]:
        q = client("models.pose", id="crown-variant", table="morphs", lod=lod, clip="manual", seconds=.5)
        assert [v["weight"] for v in q["rows"]] == [1] * 5
    transfer = client("models.prepare", id="copy", source="crown",
                      settings=dict(retarget=dict(source="crown-variant", clips=["manual"], fps=30)),
                      base=derived["revision"], requestKey="retarget")
    check = client("models.pose", id="copy", table="morphs", clip="manual", seconds=.5)
    assert [v["weight"] for v in check["rows"]] == [1] * 5, check
    base = client("models.prepare", id="base", source="crown", settings=dict(morphs=False),
                  base=transfer["revision"], requestKey="base-shape")
    assert client("models.inspect", id="base", table="morphs")["total"] == 0
    assert client("models.inspect", id="base", table="clips")["rows"][0]["channels"] == 1
    older = client("models.compatibility", id="crown", replacement="base", mode="mesh")
    assert not older["compatible"] and any("morph" in issue["message"] for issue in older["issues"])
    donor = client("models.compatibility", id="crown", replacement="crown-variant", mode="mesh")
    assert donor["compatible"] and donor["models"][0]["morphTargets"] == 5, donor
    script = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.i64_or("tick", 0i64) catch { _ => 0i64 }
    .Ok("{\"actors\":{\"flower\":{\"clip\":\"bloom\",\"animation\":{\"morphs\":[{\"node\":\"crown\",\"target\":\"drift\",\"weight\":-0.25,\"mix\":0.5}]}}},\"state\":{\"n\":${tick}}}")
}
"""
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#373f44")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=script),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[2, 2.6, 4])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 1.1, 0], fov=42)),
        dict(op="create", id="floor", at=[0, .018, 0], components={
            "Visual": dict(kind="plane", size=[48, 1, 48], color="#283140", roughness=.57)}),
        dict(op="create", id="stand", at=[0, .23, 0], components={
            "Visual": dict(parts=[
                dict(kind="cylinder", size=[2.8, .37, 2.8], color="#1c2e3b", segments=96, roughness=.26),
                dict(kind="cylinder", size=[2.67, .093, 2.67], color="#344359", segments=96,
                     translation=[0, .211, 0], roughness=.34),
                dict(kind="torus", tube=.007, size=[2.74, 2, 2.74], color="#dfa761", segments=96,
                     translation=[0, .192, 0], roughness=.26, metallic=.63),
                dict(kind="model", asset="crown", size=[1.2, .35, 1.2], translation=[0, .35, 0]),
                dict(kind="cylinder", size=[.41, .45, .41], color="#344359", segments=96,
                     translation=[0, .436, 0], roughness=.28)])}),
        dict(op="create", id="flower", at=[0, 1, 0], components={
            "Driver": {}, "Visual": dict(kind="model", asset="crown", clip="bloom")}),
        dict(op="create", id="core", at=[0, .949, 0], components={
            "Visual": dict(kind="sphere", size=[.53, .58, .53], color="#f2ce82", emission=.3, roughness=.2)}),
    ]
    revision = client("scene.patch", base=base["revision"], ops=ops, requestKey="scene")["revision"]
    job = client("build.create", revision=revision, requestKey="build")["id"]
    build = client("job.wait", job=job, timeoutMs=90000)
    assert build["state"] == "succeeded", build
    build = build["result"]["build"]
    run = client("run.start", build=build, requestKey="start")["run"]
    step = client("run.step", run=run, expectedTick=0, ticks=90, requestKey="step")
    assert step["tick"] == 90
    return dict(session=client.session, revision=revision, build=build, run=run, digest=step["digest"],
                report=report)


def capture(client, out, setup):
    pinned = dict(build=setup["build"], run=setup["run"], entity="flower", width=640, height=400)
    before = client("run.inspect", run=setup["run"])
    rows = []
    for tick in [0, 30, 60, 90]:
        camera = dict(eye=[1.65, 3.35, 4.0], target=[0, .98, 0], fov=34,
                      sun=[.64, 1, .44], exposure=1.18, strength=3.7, fog=.002)
        if tick == 90:
            camera["eye"] = [18, 41, 63]
        data = client("view.diagnose", **pinned, camera=camera, tick=tick, warmup=5,
                      passes=["color", "normals", "velocity", "shadow", "wireframe", "cost"],
                      overlays=["bounds", "joints"], requestKey=f"shape-{tick}")
        (out / f"frame-{tick}.json").write_text(json.dumps(data, indent=2))
        assert data["verdict"] == "pass" and data["summary"]["unchanged"] and all(data["unchanged"].values())
        assert data["measurements"]["context"]["cost"]["frontMismatchPixels"] == 0
        report = data["evidence"]
        audit = client("view.records", evidence=report, table="visuals", query="flower")["rows"][0]
        bounds = client("view.records", evidence=report, table="bounds", query="flower")["rows"][0]
        actual = bounds["submittedTriangles"]
        lod = "fine" if actual == setup["report"]["triangles"] else "coarse"
        assert lod == ("fine" if tick < 90 else "coarse"), (lod, actual, setup["report"])
        assert audit["morphCount"] == 5
        clip = audit["clips"][0]
        native = client("models.pose", id="crown", lod=lod, table="morphs", clip=clip["name"],
                        seconds=clip["time"], animation=CONTROLS if tick else {})
        for browser, host in zip(audit["morphs"], native["rows"]):
            assert browser["target"] == host["target"] and abs(browser["weight"] - host["weight"]) < 1e-5
        error = max(abs(bounds[k][i] - native["summary"][k][i] - int(i == 1)) for k in ["min", "max"] for i in range(3))
        assert error < .00002, (tick, clip, error, bounds, native)
        velocity = client("view.buffer", artifact=data["buffers"]["isolated"]["velocity"], selection="covered")["stats"]
        speed = max(abs(velocity[k][v]) for k in ["xPixels", "yPixels"] for v in ("min", "max"))
        if tick == 90:
            assert speed > .015
        elif tick:
            assert speed > .2, (tick, velocity)
        else:
            assert speed < .01, velocity
        rows.append(dict(tick=tick, time=clip["time"], lod=lod, bounds=bounds, maxPositionError=error,
                         inputs=native["rows"], maxVelocity=speed, evidence=report,
                         projected=data["visibility"]["projected"], captures=data["captures"]))
        print("Shape frame", tick, "LOD", lod, "max position error", error, "velocity", speed, flush=True)
    assert rows[2]["projected"] > 1.2 * rows[0]["projected"], rows
    assert client("run.inspect", run=setup["run"]) == before
    tiles = [dict(artifact=r["captures"][key], label=label + f' / {r["time"]:.2f} s')
             for key, label in [("presented", "WebGPU"), ("isolated-normals", "World normals"),
                                ("isolated-wireframe", "Deformed mesh"), ("isolated-velocity", "Velocity")]
             for r in rows[:3]]
    sheet = client("view.sheet", tiles=tiles, columns=3, tileWidth=360, requestKey="report")
    (out / "sheet.png").write_bytes(binary(client, sheet["image"]))
    return dict(frames=rows, sheet=sheet["image"])


def check(opt, out):
    client = Client(opt.engine.resolve(), out / "state")
    client.env.pop("ENGINE_SOCKET", None)
    setup_path = out / "setup.json"
    if opt.resume:
        setup = json.loads(setup_path.read_text())
        client.session = setup["session"]
    else:
        setup = author(client, out)
        setup_path.write_text(json.dumps(setup, indent=2))
    result = dict(setup=setup)
    if not opt.native_only:
        result.update(capture(client, out, setup))
    (out / "proof.json").write_text(json.dumps(result, indent=2))
    print(out / "proof.json")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--native-only", action="store_true")
    opt = parser.parse_args()
    with workplace(opt.out, "morph-") as out:
        check(opt, out)


if __name__ == "__main__":
    main()
