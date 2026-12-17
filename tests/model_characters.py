"""Public character package, expression, socket and clothing acceptance.

The default character, face mesh and props are generated locally. Pass an
already licensed prepared model record to --prepared for a separate check of
socket discovery and skinning. The source directory is never opened as a
session or changed. Browser readback uses tests/model-characters.mjs.
"""
import argparse
import base64
import copy
import json
from math import cos, dist, pi, sin
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

from visual_diagnostics import Client, make_character, root


def screen(path):
    """An original glTF display with a neutral mouth and two oval eyes.

    Smile changes a curved tube. Each blink compresses a different eye into
    a thin arc. The donor is deliberately a rigid, independently prepared
    part with an authored node name and no skin.
    """
    points, shifts, triangles = [], [[], [], []], []

    def patch(width, height, vertex):
        start = len(points)

        for j in range(height + 1):
            for i in range(width + 1):
                u, v = i / width, j / height
                origin = vertex(u, v, -1)
                points.append(origin)
                for k, target in enumerate(shifts):
                    target.append([y - x for x, y in zip(origin, vertex(u, v, k))])
                if i and j:
                    d = start + (width + 1) * j + i
                    c, b, a = d - 1, d - width - 1, d - width - 2
                    triangles.extend([a, b, d, a, d, c])

    for side, sign in enumerate([1, -1]):
        def eye(u, v, shape):
            angle = u * 2 * pi
            x, y, z = sin(angle) * sin(v * pi), -cos(v * pi), cos(angle) * sin(v * pi)
            closed = shape == side + 1
            return [sign * .124 + x * .034,
                    .031 + y * (.006 if closed else .046) + (.010 * (1 - x * x) if closed else 0),
                    .012 * z]
        patch(24, 14, eye)

    def mouth(u, v, target):
        t = 2 * u - 1
        a = v * 2 * pi
        return [.102 * t, -.056 + (.041 * t * t - .023 if target == 0 else 0) +
                .010 * cos(a), -.010 * sin(a)]

    patch(36, 12, mouth)
    raw, views, fields = bytearray(), [], []

    def attribute(rows, indices=False):
        while len(raw) % 4:
            raw.append(0)
        start = len(raw)
        if indices:
            raw.extend(struct.pack("<" + str(len(rows)) + "H", *rows))
        else:
            for v in rows:
                raw.extend(struct.pack("<3f", *v))
        fields.append(dict(bufferView=len(views), componentType=5123 if indices else 5126,
                           type="SCALAR" if indices else "VEC3", count=len(rows)))
        if not indices:
            fields[-1].update(min=list(map(min, zip(*rows))), max=list(map(max, zip(*rows))))
        views.append(dict(buffer=0, byteOffset=start, byteLength=len(raw) - start))
        return len(fields) - 1

    prim = dict(attributes=dict(POSITION=attribute(points)), material=0,
                indices=attribute(triangles, True), targets=[dict(POSITION=attribute(s)) for s in shifts])
    mesh = dict(primitives=[prim], weights=[0, 0, 0],
                extras=dict(targetNames=["smile", "blinkLeft", "blinkRight"]))
    doc = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])],
               nodes=[dict(mesh=0, name="display")], meshes=[mesh], materials=[dict(
                   pbrMetallicRoughness=dict(baseColorFactor=[.22, .92, 1, 1], metallicFactor=.04,
                                            roughnessFactor=.35),
                   emissiveFactor=[.13, .65, .79], doubleSided=True)],
               bufferViews=views, accessors=fields, buffers=[dict(byteLength=len(raw),
                   uri="data:application/octet-stream;base64," + base64.b64encode(raw).decode("ascii"))])
    path.write_text(json.dumps(doc, separators=(",", ":")))


def part(name, pieces, **settings):
    return dict(id=name, geometry=dict(parts=pieces), author="Engine character test",
                license="Original test geometry", distribute=True, settings=settings)


def lantern():
    brass, bronze = "#c98842", "#4d3132"
    pieces = []

    def drum(y, r, h, color, emission=0):
        pieces.append(dict(kind="cylinder", color=color, size=[r, h, r], segments=12,
                           translation=[0, y, 0], emission=emission,
                           metallic=.68 if not emission else 0, roughness=.36))

    drum(-.032, .021, .090, brass)
    drum(-.074, .177, .018, bronze)
    drum(-.092, .219, .027, brass)
    drum(-.119, .201, .035, bronze)
    drum(-.226, .161, .187, "#ffc456", 2.6)
    drum(-.324, .214, .026, brass)
    drum(-.351, .181, .036, bronze)
    drum(-.374, .105, .018, brass)
    for i in range(6):
        a = i * pi / 3
        pieces.append(dict(kind="cylinder", size=[.013, .225, .013], segments=6,
                           color=bronze, metallic=.69, roughness=.31,
                           translation=[.092 * cos(a), -.216, .092 * sin(a)]))
    return part("lantern", pieces, triangles=2000, coarseTriangles=600)


def guide():
    model = make_character()
    model["id"] = "walker"
    settings = model["settings"]
    settings["coarseTriangles"] = 4900
    # Adjacent shell pieces can touch at bind yet have independent
    # mechanical articulation. Only the torso blends along the trunk.
    zones = [dict(pieces=[0,1,2], joints=["hip","spine","neck"]),
             dict(pieces=[3], joints=["neck"]),
             dict(pieces=[4,5,7,8,18,19], joints=["head"]),
             dict(pieces=[6], joints=["hip"])]
    for side, first in [("L",9), ("R",20)]:
        for key, offsets in [("arm",[0,1]), ("elbow",[2,3]), ("wrist",[4]),
                             ("thigh",[5]), ("knee",[6,7]), ("ankle",[8])]:
            zones.append(dict(pieces=[first+x for x in offsets], joints=[key+"."+side]))
    settings["rig"]["zones"] = zones
    channels = []
    for side in ["L", "R"]:
        for bone, pitch in [("thigh", -1.45), ("knee", 1.44), ("arm", -.7)]:
            q = [sin(pitch / 2), 0, 0, cos(pitch / 2)]
            channels.append(dict(node=bone + "." + side, path="rotation", times=[0, .65, 1.8],
                                 values=[[0, 0, 0, 1], q, q]))
    channels.append(dict(node="hip", path="translation", times=[0, .65, 1.8],
                         values=[[0, .78, 0], [0, .50, 0], [0, .50, 0]]))
    settings["animations"].append(dict(name="take-seat", channels=channels))
    settings["markers"] = dict(wave=[dict(name="wave-peak", time=.75)])
    return model


def vest(model):
    # A hollow vest with openings at the waist, neck and shoulders. This
    # exercises garment clearance against a visible, independently skinned
    # torso as well as the mesh and UV authoring interface.
    vertices, uv, indices = [], [], []
    segments = 32
    for i in range(segments+1):
        a = 2*pi*i/segments
        x, z = sin(a), cos(a)
        low, high = .919, 1.292 - .169*x**4
        # Cross section travels up the outside and down the inside.
        rows = [(0,0), (0,.34), (0,.68), (0,1), (.009,1),
                (.009,.68), (.009,.34), (.009,0), (0,0)]
        for j, (inset, t) in enumerate(rows):
            vertices.append([(.294-inset)*x, low+(high-low)*t, (.225-inset)*z])
            uv.append([i/segments, j/8])
            if i and j:
                d = len(vertices)-1
                b,c,a0 = d-1,d-len(rows),d-len(rows)-1
                indices.extend([a0,b,d,a0,d,c])
    pieces = [
        dict(kind="mesh", positions=vertices, uv=uv, indices=indices,
             color="#10678b", roughness=.567),
        dict(kind="box", size=[.31, .144, .027], translation=[0, 1.10, .227],
             color="#12425c", bevel=.12, roughness=.46),
        dict(kind="box", size=[.23, .023, .026], translation=[0, 1.10, .242],
             color="#ffa957", bevel=.09, metallic=.56, roughness=.27),
    ]
    rig = copy.deepcopy(model["settings"]["rig"])
    rig.pop("zones")
    # The fitted shell follows the trunk. Limb joints close to the arm
    # openings may pull fabric outward if included in the auto-rig input.
    rig["joints"] = [j for j in rig["joints"] if j["name"] in ("hip","spine","neck")]
    # Alter exported names while retaining the hierarchy and bind.
    for joint in rig["joints"]:
        joint["name"] = "donor:" + joint["name"]
        if "parent" in joint:
            joint["parent"] = "donor:" + joint["parent"]
    # This small hollow shell needs both sides and its thin hem at startup.
    return part("uniform", pieces, rig=rig, triangles=8000, coarseTriangles=8000)

def start(client, out, prepared):
    project = out / "project"
    template = out / "seed" if prepared else project
    client("project.create", path=str(template), template="blank", requestKey="create")
    if prepared:
        # Read only a single, licensed, already-prepared project asset.
        shutil.copytree(template, project, ignore=shutil.ignore_patterns(".engine"))
        record = prepared.resolve()
        asset = json.loads(record.read_text())
        assert record.name.endswith(".asset.json") and asset["format"] == "model"
        assert asset["source"] == f'assets/data/{asset["digest"]}.model'
        (project / "assets/data").mkdir(parents=True, exist_ok=True)
        shutil.copyfile(record, project / "assets" / record.name)
        shutil.copyfile(record.parent.parent / asset["source"], project / asset["source"])
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    revision = opened["revision"]
    if prepared:
        source = record.name.removesuffix(".asset.json")
        model = dict(id="walker", source=source,
                     settings=dict(triangles=68000, coarseTriangles=11600, locomotion=True))
        work = [model, lantern()]
    else:
        display = project / "assets/display.gltf"
        display.parent.mkdir(parents=True, exist_ok=True)
        screen(display)
        imported = client("asset.import", id="display", path="assets/display.gltf",
                          author="Engine character test", license="Original test geometry",
                          distribute=True, settings=dict(visual=True, triangles=5000, coarseTriangles=290),
                          base=revision, requestKey="display")
        assert imported["details"]["report"]["morphTargets"] == 3
        revision = imported["revision"]
        model = guide()
        work = [model, lantern(), vest(model)]
    for args in work:
        revision = client("models.prepare", base=revision, requestKey=args["id"], **args)["revision"]
    return revision


def wardrobe(prepared):
    profile = dict(sockets=dict(
        grip=dict(role="hand.L", offset=[0, -.119, .026], accepts=["lantern"])))
    item = dict(asset="lantern", socket="grip", kind="lantern", fit=dict(height=[1.5, 2.1]))
    parts = dict(light=dict(options=[{**item, "fit": dict(height=[.5, 1.1])}, item]))
    need = dict(roles=["head", "hand.L"], accepts=["lantern"], parts=["light"])
    if prepared:
        profile["actions"] = dict(stroll="walk_inplace")
        need["actions"] = ["stroll"]
        return profile, parts, need, "walk_inplace"
    profile.update(actions=dict(sit="take-seat", greet="wave"),
                   expressions=dict(wink=[dict(node="part.face.0", target="blinkLeft", weight=1)]),
                   regions=dict(oldEyes=[7, 18], oldTrim=[1, 2], torso=[0], headphones=[8, 19]),
                   materials=dict(headphones=dict(color="#ff8637", metallic=.36)))
    profile["sockets"]["visor"] = dict(role="head", offset=[0, .076, .316],
                                      accepts=["face"])
    parts["face"] = dict(asset="display", socket="visor", kind="face", hide=["oldEyes"],
                         maxCrossingTriangles=0)
    parts["jacket"] = dict(asset="uniform", hide=["oldTrim"],
                           fit=dict(height=[1.88, 2.02], shoulderSpan=[.62, .68]))
    need.update(actions=["sit"], expressions=["smile", "wink"])
    return profile, parts, need, "wave"


def dress(client, out, revision, prepared):
    profile, parts, need, clip = wardrobe(prepared)
    library = (root / "examples/programs/lib/characters.psy").read_text()
    calibration = None
    if prepared:
        calibration = client("script.run", source=library+"\nreturn await calibrateSocket(ctx.input)",
            input=dict(id="walker",role="hand.L", anchors=["index_03_l","middle_03_l"],
                       pose=dict(clip=clip,seconds=.62), fraction=1.04,
                       accepts=["lantern"],direction=[0,-1,0]),requestKey="calibrate")["result"]
        profile["sockets"]["grip"] = calibration["socket"]
    initial = profile["sockets"]["grip"]
    contact = client("script.run", source=library+"\nreturn await seatAttachment(ctx.input)",
        input=dict(id="walker", socket=initial, item=parts["light"]["options"][-1],
                   axis=initial["offset"] if prepared else [0,-1,0],
                   reach=.060, poses=[dict(clip=clip, seconds=t) for t in [.62,1.3]],
                   levels=["coarse","fine"], steps=7, reserve=.00125 if prepared else 0),
        requestKey="fit-grip")["result"]
    assert contact["initialCrossings"] > 0 and contact["precision"] < .0005
    profile["sockets"]["grip"] = contact["socket"]
    args = dict(id="walker", profile=profile, parts=parts)
    before = client("models.character", **args, table="fit", clip=clip, seconds=.62)
    assert before["preview"] and before["compatible"], before["issues"]
    assert all(row["complete"] for row in before["rows"])
    summary = before["summary"]
    assert summary["quality"]["sharedRig"]
    pick = next(v for v in summary["choices"] if v["slot"] == "light")
    assert pick["selected"] == "lantern" and "height" in pick["rejected"][0]["reason"]
    if not prepared:
        assert summary["hiddenBodyPieces"] == [1, 2, 7, 18]
        assert summary["parts"]["jacket"]["alignment"]["weightedJoints"] > 0
        assert summary["parts"]["face"]["alignment"]["morphNodes"][0]["controls"] == 3
        for lod in ["coarse", "fine"]:
            assert summary["parts"]["face"]["alignment"]["bindFit"][lod]["crossingPairs"] == 0
    else:
        assert .01 > abs(summary["measurements"]["values"]["height"] - 1.86)
    slot = dict(id="guide", source="walker", profile=profile, parts=parts)
    dry = client("models.assemble", **slot, base=revision, dryRun=True)
    assert dry["details"]["digest"] == summary["proposedDigest"]
    assert client("models.cast")["registered"] == 0
    # Assembly, discovery and a posed socket via Psychoscript.
    request = dict(source="""
        const a = await call("models.assemble", {...ctx.input.slot,base:ctx.revision,requestKey:"dress"})
        const query={revision:a.revision,requires:ctx.input.need}
        const who = await call("models.cast",query)
        const pose = await call("models.character",{
           revision:a.revision,id:who.rows[0].id,clip:ctx.input.clip,seconds:0.62,table:"sockets",limit:64
        })
        return {revision:a.revision,digest:a.details.digest,query:who,joints:pose.rows}
    """, input=dict(slot=slot, need=need, clip=clip), requestKey="wardrobe")
    response = client("script.run", **request)
    assert client("script.run", **request) == response
    made = response["result"]
    assert made["digest"] == summary["proposedDigest"]
    assert made["query"]["matching"] == 1
    assert made["query"]["rows"][0]["matchingSockets"] == ["grip"]
    written = client("models.character", id="guide", table="sockets", clip=clip, seconds=.62, limit=64)
    if prepared:
        match = next(v for v in written["rows"] if v["id"]=="grip")
        assert abs(dist(match["position"],calibration["anchor"]) - contact["outward"]) < 1e-5
        assert dist(match["matrix"][4:7],[0,1,0]) < 1e-5
    assert not written["preview"] and written["digest"] == made["digest"]
    assert {s["id"] for s in written["rows"]} == {s["id"] for s in made["joints"]}
    # The same socket through the MCP adapter.
    rpc = {"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {
        "name": "models_character", "arguments": dict(session=client.session, id="guide",
                table="sockets", clip=clip, seconds=.62, limit=64)}}
    proc = subprocess.run([client.binary, "mcp", "--tools", "models"], env=client.env, cwd=root,
                          input=json.dumps(rpc) + "\n", text=True, capture_output=True, timeout=30, check=True)
    rpc_pose = json.loads(proc.stdout)["result"]["structuredContent"]
    assert rpc_pose["rows"] == written["rows"]
    for s in written["rows"]:
        scripted = next(x for x in made["joints"] if x["id"] == s["id"])
        assert dist(scripted["position"], s["position"]) < 1e-5
    # Verify the same pose on a second model with a detached lamp. Both
    # packages contain all sockets, even unused ones, and keep clip clocks.
    unlit = client("models.assemble", source="guide", id="without-light", parts=dict(light=None),
                   base=made["revision"], requestKey="detach")
    assert unlit["details"]["digest"] != made["digest"]
    restored = client("models.assemble", source="without-light", id="relit", parts=dict(light=parts["light"]),
                      base=unlit["revision"], requestKey="reattach")
    assert restored["details"]["digest"] == made["digest"]
    matching = client("models.cast", requires=need, includeRejected=True)
    assert matching["registered"] == 3 and matching["matching"] == 2
    compatibility = client("models.compatibility", id="guide", replacement="without-light")
    assert compatibility["compatible"], compatibility
    # The content of a rejected option cannot make a cast member compatible.
    impossible = client("models.character", id="guide", parts=dict(test=dict(
        asset="lantern", socket="grip", kind="flute")))
    assert not impossible["compatible"] and impossible["issues"][0]["slot"] == "test"
    records = dict(assembly=written["summary"], choices=summary["choices"], fit=before["rows"],
                   digest=made["digest"], cast=matching, denied=impossible["issues"],
                   scriptAndMcp=True, detachAndRestore=True, calibration=calibration, contact=contact)
    if prepared:
        first = client("models.match", id="walker", query=dict(velocity=[0, 0, 1.23]))
        second = client("models.match", id="guide", query=dict(velocity=[0, 0, 1.23]))
        for field in ("frame", "clip", "contacts", "reason", "jump"):
            assert first["match"][field] == second["match"][field]
        records["matching"] = second["match"]
    else:
        module = client("models.character", id="guide", parts=dict(face=None), table="controls")
        assert module["compatible"] and module["total"] == 0
        assert "wink" in module["summary"]["skeleton"]["inactiveExpressions"]
        palette = client("models.character", id="guide", table="regions", limit=100)
        tinted = [r for r in palette["rows"] if "headphones" in r["regions"]]
        assert len(tinted) == 2 and all(abs(r["material"]["metallic"]-.36)<1e-5 for r in tinted)
        for level in ["coarse", "fine"]:
            face = client("models.character", id="guide", table="controls", action="sit", seconds=.81,
                          lod=level, expressions=dict(smile=.83, wink=.4))
            values = client("models.pose", id="guide", table="morphs", clip="take-seat",
                            lod=level, seconds=.81, animation=face["pose"]["animation"])
            assert face["pose"]["layers"] == 2 and values["total"] == 3
            assert dist([r["weight"] for r in values["rows"]], [.83, .4, 0]) < 1e-6
        records["expressionSample"] = face["rows"]
    (out / "character.json").write_text(json.dumps(records, indent=2))
    return restored["revision"], clip


def scene(client, revision, clip, prepared):
    if prepared:
        behavior = """
function step(f){
  return {actors:{pilot:{clip:"walk_inplace",seconds:f.tick/60}},state:{n:f.tick}}
}
return {step}
"""
    else:
        behavior = """
function step(f){
  const t=f.tick
  const smile=t>=7 && t<87 ? .95 : 0
  const blink=(t>=12 && t<16) || (t>=71 && t<77) ? 1 : 0
  const layers=[
    {clip:"expression.smile",additive:true,speed:0,weight:smile},
    {clip:"expression.blink",additive:true,speed:0,weight:blink}
  ]
  const actor=t>=88
    ? {clip:"take-seat",seconds:(t-88)/16,animation:{layers}}
    : {clip:"wave",seconds:t<16 ? .05 : (t-16)/60,animation:{layers}}
  return {actors:{pilot:actor},state:{n:t}}
}
return {step}
"""
    stand = [
        dict(kind="cylinder", size=[2.19, .155, 2.19], color="#1b2939", roughness=.37, segments=80),
        dict(kind="cylinder", size=[2.12, .041, 2.12], translation=[0, .089, 0],
             color="#3e586a", roughness=.46, segments=80),
        dict(kind="torus", size=[2.165, 1., 2.165], translation=[0, .058, 0],
             color="#cf8055", roughness=.29, metallic=.6, tube=.008, segments=80),
    ]
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465865")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=behavior),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[.96, 1.62, 4.75])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 1.14, 0], fov=34)),
        dict(op="create", id="floor", at=[0, .015, 0], components={
            "Visual": dict(kind="plane", size=[24, 1, 24], color="#26374a", roughness=.61)}),
        dict(op="create", id="plinth", at=[0, .095, 0], components={"Visual": dict(parts=stand)}),
        dict(op="create", id="wall", at=[0, 2.63, -2.14], components={
            "Visual": dict(kind="box", size=[14, 5.5, .14], color="#344d60", roughness=.81)}),
        dict(op="create", id="pilot", at=[0, .206, 0], components={
            "Driver": {}, "Visual": dict(kind="model", asset="guide", clip=clip)}),
    ]
    revision = client("scene.patch", base=revision, ops=ops, requestKey="scene")["revision"]
    job = client("build.create", revision=revision, requestKey="build")["id"]
    done = client("job.wait", job=job, timeoutMs=120000)
    assert done["state"] == "succeeded", done
    build = done["result"]["build"]
    assert client("build.verify", build=build)["verified"] > 0
    if not prepared:
        exported = client("export.web", build=build, path="dist/guide", requestKey="export")
        assert exported["build"] == build
    return build


def native(client, build, prepared, out):
    run = client("run.start", build=build, requestKey="start")["run"]
    previous, samples, checks = 0, {}, []
    for tick in [1, 9, 14, 24, 42, 61, 78, 99]:
        frame = client("run.step", run=run, expectedTick=previous, ticks=tick-previous,
                       requestKey="step-" + str(tick))
        previous = tick
        assert frame["tick"] == tick
        actor = client("play.actors", run=run, id="pilot")["rows"][0]
        args = dict(id="guide", clip=actor["clip"], seconds=actor["seconds"], looping=True,
                    animation=dict(layers=(actor.get("animation") or {}).get("layers", [])))
        sample = client("models.character", **args, table="sockets", limit=64)
        checks.append(args)
        pose = sample["pose"]
        assert pose["unresolvedTargets"] == pose["missingClips"] == 0
        sockets = {s["id"]: s["matrix"] for s in sample["rows"]}
        assert "grip" in sockets and "head" in sockets
        morphs = client("models.pose", **args, table="morphs")["rows"]
        check = dict(digest=frame["digest"], clip=actor["clip"], seconds=actor["seconds"],
                     translation=actor["translation"], sockets=sockets,
                     morphs={m["target"]: m["weight"] for m in morphs})
        samples[str(tick)] = check
        if tick == 42:
            saved = client("run.snapshot", run=run, expectedTick=tick, requestKey="save")
    restored = client("run.restore", run=run, expectedTick=previous, snapshot=saved["snapshot"],
                      requestKey="restore")
    assert restored["digest"] == samples["42"]["digest"]
    resumed = client("run.step", run=run, expectedTick=42, ticks=57, requestKey="resume")
    assert resumed["digest"] == samples["99"]["digest"]
    library = (root / "examples/programs/lib/characters.psy").read_text()
    review = client("script.run", source=library+'\nreturn await sampleOutfit({id:"guide"},ctx.input.poses)',
                    input=dict(poses=checks), requestKey="clearance")["result"]
    (out/"clearance.json").write_text(json.dumps(review, indent=2))
    assert review["complete"] and len(review["rows"]) == len(checks)*2*(1 if prepared else 3)
    print("Clearance per slot", review["maxima"], flush=True)
    assert review["pass"] and not any(review["maxima"].values())
    if not prepared:
        assert samples["1"]["sockets"] == samples["9"]["sockets"] == samples["14"]["sockets"]
        assert samples["1"]["morphs"]["smile"] == 0
        assert samples["9"]["morphs"]["smile"] > .94
        assert samples["14"]["morphs"]["blinkLeft"] == 1
        assert samples["99"]["clip"] == "take-seat"
        assert samples["99"]["sockets"]["pelvis"][13] < samples["1"]["sockets"]["pelvis"][13]-.22
    return samples


def fixed_clearance(client, out, prepared):
    """Inspect every 60 Hz sample and both geometry levels without rendering."""
    library = (root / "examples/programs/lib/characters.psy").read_text()
    query = client("models.character", id="guide", table="actions", limit=240)
    clips = {r["clip"]: r["seconds"] for r in query["rows"]}
    result = dict(id="guide", digest=query["digest"], fps=60, clips={})
    for name in (["walk_inplace"] if prepared else ["wave","take-seat"]):
        frames = round(clips[name]*60)+1
        stats = dict(poses=frames,rows=0,total=0,intersections=0,worst=0,failures=[])
        for start in range(0,frames,16):
            poses = [dict(clip=name,seconds=i/60) for i in range(start,min(start+16,frames))]
            if not prepared:
                for i, pose in enumerate(poses):
                    pose["expressions"] = dict(smile=i/15., blink=(i%3)/2.)
            response = client("script.run", source=library+'\nreturn await sampleOutfit({id:"guide"},ctx.input.poses)',
                              input=dict(poses=poses), requestKey=f'fixed-fit-{name}-{start}')["result"]
            assert response["complete"]
            for row in response["rows"]:
                stats["rows"] += 1
                stats["total"] += row["tested"]
                if row["crossings"]:
                    stats["intersections"] += 1
                    stats["worst"] = max(stats["worst"],row["crossings"])
                    stats["failures"].append(row)
        result["clips"][name] = stats
        print(name, frames, "poses, max crossing triangles", stats["worst"], flush=True)
    (out/"fixed.json").write_text(json.dumps(result,indent=2))
    for stats in result["clips"].values():
        assert stats["rows"] == stats["poses"]*2*(1 if prepared else 3)
        assert stats["total"] > 0 and not stats["failures"]


def stable_replacement(client, out):
    """Edit only the private test branch after sealing its game."""
    revision = client("session.attach")["revision"]
    before = client("models.character", id="guide", table="parts")
    initial = client("models.cast", requires=dict(parts=["light"]))
    assert initial["matching"] == 2
    partial = client("models.compatibility", id="guide", replacement="relit", mode="materials")
    assert any(v["code"] == "character_recipe_removed" for v in partial["warnings"])
    unlit = client("models.replace", base=revision, id="guide", replacement="without-light",
                   requestKey="remove-held-item")
    middle = client("models.character", id="guide", table="parts")
    assert middle["compatible"] and not middle["preview"]
    assert "light" not in middle["summary"]["parts"]
    assert client("models.cast", requires=dict(parts=["light"]))["matching"] == 1
    restored = client("models.replace", base=unlit["revision"], id="guide", replacement="relit",
                      requestKey="restore-held-item")
    after = client("models.character", id="guide", table="parts")
    assert before["digest"] != middle["digest"] and before["digest"] == after["digest"]
    assert before["rows"] == after["rows"]
    assert client("models.cast", requires=dict(parts=["light"]))["matching"] == 2
    data = dict(asset="guide", digests=[before["digest"],middle["digest"],after["digest"]],
                casting=[2,1,2], partialWarnings=partial["warnings"],
                revisions=[revision,unlit["revision"],restored["revision"]])
    (out/"replacements.json").write_text(json.dumps(data, indent=2))
    print("Stable ID replacement and restoration passed", flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/debug/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--prepared", type=Path, help="Local prepared witch record with applicable rights")
    parser.add_argument("--author-only", action="store_true")
    parser.add_argument("--sweep", action="store_true", help="Sample all three interactions at 60 Hz")
    args = parser.parse_args()
    out = args.out.resolve() if args.out else Path(tempfile.mkdtemp(prefix="characters-"))
    out.mkdir(parents=True, exist_ok=True)
    print("Character fixture", out, flush=True)
    client = Client(args.engine.resolve(), out / "state")
    client.env.pop("ENGINE_SOCKET", None)
    prepared = args.prepared is not None
    revision = start(client, out, args.prepared)
    revision, clip = dress(client, out, revision, prepared)
    print("Character authoring and compatibility passed", flush=True)
    if args.sweep:
        fixed_clearance(client, out, prepared)
    if not args.author_only:
        build = scene(client, revision, clip, prepared)
        samples = native(client, build, prepared, out)
        setup = dict(build=build, prepared=prepared, samples=samples)
        (out / "setup.json").write_text(json.dumps(setup, indent=2))
        print("Build", build, "native checkpoints", len(samples), flush=True)
        stable_replacement(client, out)


if __name__ == "__main__":
    main()

