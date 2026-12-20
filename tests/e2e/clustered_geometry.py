"""Author a deterministic, two-material static relief and test streamed WebGPU cuts.

No external assets, downloads, project edits or authoring service are needed.
With --battle, also run the valley route on a private build of Four Banners.
"""
import argparse
import json
from math import sin, cos, pi
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib

import sys as _sys; from pathlib import Path as _Path; _sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "plugins"))
from motion_roster import copy_project
from skinned_bend import bend
from cutout_lattice import lattice
from visual_diagnostics import Client, binary, root


def relief(path):
    data = bytearray()
    views, accessors, panels = [], [], []

    def view(raw):
        data.extend(bytes((-len(data)) % 4))
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=len(raw)))
        data.extend(raw)
        return len(views)-1

    def attribute(rows, code="f"):
        count = len(rows[0])
        pack = struct.Struct("<" + str(count) + code).pack
        idx = view(b"".join(pack(*row) for row in rows))
        meta = dict(bufferView=idx, componentType=5126 if code == "f" else 5123,
                    count=len(rows), type={1:"SCALAR",2:"VEC2",3:"VEC3"}[count])
        if count == 3:
            meta.update(min=list(map(min, zip(*rows))), max=list(map(max, zip(*rows))))
        accessors.append(meta)
        return len(accessors)-1

    def chunk(key, raw):
        return struct.pack(">I", len(raw)) + key + raw + struct.pack(">I", zlib.crc32(key+raw))

    # Make a UV checker so accidental material swaps or broken texture
    # coordinates at a mixed cut are easy to see in the saved images.
    head = struct.pack(">IIBBBBB", 64, 64, 8, 2, 0, 0, 0)
    pixels = b"".join(bytes([0]) + b"".join(bytes([210 + 40*((x//16+y//16)%2)])*3
                        for x in range(64)) for y in range(64))
    image = view(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))
    cols, rows = 96, 80
    for side in [0, 1]:
        points, uv, ids = [], [], []
        for j in range(rows+1):
            v = j/rows
            for i in range(cols+1):
                u = i/cols
                ripple = (.28*sin(11*u+4*v)*cos(16*v)+.057*sin(70*u+7*v)*cos(56*v))*(1-.71*side)
                points.append((4*(side-1+u), 4*v, ripple*sin(pi*u)*sin(pi*v)))
                uv.append((u*4, v*4))
                if j and i:
                    d = j*(cols+1)+i
                    a = d-cols-2
                    ids.extend([(a,), (a+1,), (d,), (d,), (d-1,), (a,)])
        panels.append(dict(material=side, indices=attribute(ids, "H"), attributes=dict(
            POSITION=attribute(points), TEXCOORD_0=attribute(uv))))
    materials = [dict(name=name, doubleSided=True, pbrMetallicRoughness=dict(
        metallicFactor=.13, roughnessFactor=.43, baseColorFactor=color+[1], baseColorTexture=dict(index=0)))
        for (name, color) in [("copper", [.71,.25,.074]), ("blue", [.042,.267,.38])]]
    model = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
                 meshes=[dict(primitives=panels)], materials=materials, textures=[dict(source=0)],
                 images=[dict(mimeType="image/png", bufferView=image)], bufferViews=views, accessors=accessors,
                 buffers=[dict(byteLength=len(data))])
    blob = json.dumps(model, separators=(",",":")).encode()
    blob += b" "*((-len(blob))%4)
    data.extend(bytes((-len(data)) % 4))
    path.write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28+len(blob)+len(data), len(blob), b"JSON")
                     + blob + struct.pack("<I4s", len(data), b"BIN\0") + data)


MOVER = """const CROWD=%s
function step(f){
  const a=f.tick*.05
  const actors={mover:{translation:[-1+Math.sin(f.tick*.07),4.35,.5],rotation:[0,Math.sin(a/2),0,Math.cos(a/2)]}}
  for(const [id,x,z] of CROWD){
    const b=a+x*.3
    actors[id]={translation:[x+.4*Math.sin(f.tick*.04+z),.25,z],rotation:[0,Math.sin(b/2),0,Math.cos(b/2)]}
  }
  return {actors,state:{n:f.tick}}
}
return {step}"""


def crowd(count):
    """Driven copies in rows behind the scene, for measurement only."""
    return [("crowd%d" % k, -13.5+3*(k%10), -6-3.5*(k//10)) for k in range(count)]


def build(c, stage, revision, key="build"):
    job = c("build.create", revision=revision, requestKey=key)["id"]
    result = c("job.wait", job=job, timeoutMs=180000)
    assert result["state"] == "succeeded", result
    key = result["result"]["build"]
    return dict(build=key, session=c.session, app=str(stage / ".engine" / "builds" / key / ("app-"+key)))


def author(c, out, count=0):
    stage = out / "project"
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    source = stage / "assets/relief.glb"
    source.parent.mkdir(exist_ok=True)
    relief(source)
    imported = c("asset.import", base=opened["revision"], id="relief", path="assets/relief.glb",
                 author="Engine test", license="Original generated fixture", distribute=True, requestKey="import",
                 settings=dict(visual=True, triangles=40000, coarseTriangles=1600,
                               clustered=dict(leafTriangles=128, pixelError=1.25, pageKiB=96)))
    revision = imported["revision"]
    bender = []
    if not count:
        # A skinned tube behind the blocker. Its clip bends the upper part
        # out through the blocker toward the camera, where only bounds
        # posed from its joints keep it in the cut.
        bend(stage / "assets/bend.glb")
        revision = c("asset.import", base=revision, id="bend", path="assets/bend.glb",
                     author="Engine test", license="Original generated fixture", distribute=True, requestKey="import-bend",
                     settings=dict(visual=True, triangles=20000, coarseTriangles=1200,
                                   clustered=dict(leafTriangles=128, pixelError=1.25, pageKiB=96)))["revision"]
        # An alpha-tested sheet well outside the relief views, for the
        # covered-area check from its own camera.
        lattice(stage / "assets/lattice.glb")
        revision = c("asset.import", base=revision, id="lattice", path="assets/lattice.glb",
                     author="Engine test", license="Original generated fixture", distribute=True, requestKey="import-lattice",
                     settings=dict(visual=True, triangles=20000, coarseTriangles=1200,
                                   clustered=dict(leafTriangles=128, pixelError=1.25, pageKiB=96)))["revision"]
        bender = [dict(op="create", id="bender", at=[-3.2,.3,.65],
                       components={"Visual":dict(kind="model", asset="bend", clip="bend")}),
                  dict(op="create", id="lattice", at=[14,.3,0], components={"Visual":dict(kind="model", asset="lattice")})]
    visual = dict(kind="model", asset="relief")
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0), sdk={"version":1})),
        # The mover is a simulation-driven copy of the relief above the ridge.
        # It slides and turns every tick and keeps the shared hierarchy.
        dict(op="script.set", id="game", source=MOVER % json.dumps(crowd(count))),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0,2.25,7.5])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0,2.25,0], fov=45)),
        dict(op="create", id="ridge", at=[0,.25,0], components={"Visual":visual}),
        dict(op="create", id="copy", at=[6.5,.25,-1.2], components={"Visual":dict(**visual, scale=[.55,.81,.6])}),
        dict(op="create", id="mover", at=[-1,4.35,.5],
             components={"Driver":{},"Visual":dict(**visual, scale=[.3,.2,.2])}),
        dict(op="create", id="blocker", at=[-2.5,2.25,1.1],
             components={"Visual":dict(kind="box", size=[2.7,3.1,.25], bevel=.024, color="#30373c")}),
    ] + [dict(op="create", id=id, at=[x,.25,z], components={"Driver":{},"Visual":dict(**visual, scale=[.3,.3,.3])})
         for id,x,z in crowd(count)] + bender
    revision = c("scene.patch", base=revision, ops=ops, requestKey="scene")["revision"]
    state = build(c, stage, revision)
    state["source"] = imported["details"]["report"]
    return state


def conventional(c, out):
    """Rebuild the authored relief with conventional levels for comparison."""
    stage = out / "project"
    base = c("session.attach")["revision"]
    original = c("asset.inspect", revision=base, id="relief", verify=True)
    changed = c("models.refinement", base=base, id="relief", digest=original["asset"]["digest"], mode="off",
                requestKey="conventional")
    revision = changed["revision"]
    for extra in ["bend", "lattice"]:
        if (stage / "assets" / (extra+".glb")).exists():
            asset = c("asset.inspect", revision=revision, id=extra, verify=True)
            revision = c("models.refinement", base=revision, id=extra, digest=asset["asset"]["digest"], mode="off",
                         requestKey="conventional-"+extra)["revision"]
    state = build(c, stage, revision, "build-conventional")
    meta = json.loads((Path(state["app"])/"scenery.json").read_text())
    assert not meta["visuals"].get("hierarchy") and meta["visuals"]["conventional"], meta["visuals"].get("conventional")
    (out/"state-conventional.json").write_text(json.dumps(state, indent=2))
    print("Conventional", state["build"], meta["visuals"]["conventional"], flush=True)


def observe(c,state,out):
    battle = bool(state.get("battle"))
    camera = dict(eye=[-15,4.7,-8.8], target=[-22,3.3,-21], fov=49) if battle else dict(
        eye=[0,2.25,7.5], target=[0,2.25,0], fov=45)
    entity = "arch" if battle else "ridge"
    common = dict(build=state["build"],entity=entity,width=512,height=320)
    header = json.loads((Path(state["app"])/"scenery.json").read_text())
    groups = header["prototypeHierarchy"] if battle else header["visuals"]["hierarchy"]
    pages = sorted({n["geometry"][0] for g in groups for n in g["nodes"]} - {0})
    samples = {}
    for key,hold in [("base",pages),("fine",[])]:
        result = c("view.diagnose",**common,camera=dict(**camera,clusterError=0),delayPages=hold,
                   warmup=2,passes=["color","ids","depth","material","wireframe","cost"],overlays=["bounds"],
                   requestKey="inspect-"+key)
        assert result["verdict"] == "pass" and all(result["unchanged"].values()), str(result)[:700]
        ref = result["refinement"]
        assert ref["valid"] and bool(ref["pageMisses"])==bool(hold)
        info = dict(evidence=result["evidence"],limit=100)
        requested = c("view.records",**info,table="pages")
        required = {p["id"] for p in requested["rows"] if p["request"]=="missing"}
        assert len(required) == ref["pageMisses"] and required.issubset(hold)
        visible = c("view.records",**info,table="clusters",tag=result["subject"]["low"],
                    query="fallback" if hold else "leaf")
        assert visible["total"] and visible["rows"][0]["selected"]
        bounds = c("view.records",**info,table="bounds")["rows"]
        assert bounds and bounds[0]["submittedTriangles"]>0
        samples[key] = dict(stamp=result["frameStamp"],refinement=ref,visibility=result["visibility"],
                            evidence=result["evidence"],bounds=bounds,pages=requested["rows"],
                            draws=result["draws"],selected=visible["total"],sample=visible["rows"][0])
        for channel in ["context-color","isolated-wireframe","context-bounds","context-cost"]:
            (out/(key+"-"+channel+".png")).write_bytes(binary(c,result["captures"][channel]))
    assert samples["base"]["refinement"]["proxies"]==samples["fine"]["refinement"]["proxies"]
    assert samples["base"]["stamp"]["digest"]==samples["fine"]["stamp"]["digest"]
    assert samples["base"]["bounds"][0]["submittedTriangles"]<samples["fine"]["bounds"][0]["submittedTriangles"]
    (out/"agent.json").write_text(json.dumps(samples,indent=2))
    sweep = c("geometry.residency",**common,camera=camera,requestKey="residency")
    (out/"residency.json").write_bytes(binary(c,sweep["evidence"]))
    assert sweep["verdict"]=="pass",sweep
    if battle:
        classic = c("geometry.residency",build=state["build"],width=800,height=500,requestKey="classic-route")
        (out/"classic.json").write_text(json.dumps(classic,indent=2))
        assert classic["verdict"]=="pass",classic
    print("Agent inspection and residency passed",sweep["evidence"])


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine",type=Path, default=root/"target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--prepare", action="store_true")
    parser.add_argument("--battle", type=Path)
    parser.add_argument("--agent",action="store_true")
    parser.add_argument("--agent-only",action="store_true")
    parser.add_argument("--compact",action="store_true")
    parser.add_argument("--crowd",type=int,default=0,
                        help="add this many driven copies behind the relief; use with --prepare --conventional")
    parser.add_argument("--conventional",action="store_true",
                        help="also build the relief with conventional levels for tests/e2e/cluster-measure.mjs")
    args = parser.parse_args()
    out = args.out.resolve() if args.out else Path(tempfile.mkdtemp(dir=root/"target",prefix="cluster-check-"))
    out.mkdir(parents=True,exist_ok=True)
    c = Client(args.engine.resolve(), out/"state")
    state_path = out/"state.json"
    if state_path.exists():
        state = json.loads(state_path.read_text())
        c.session = state["session"]
    elif args.battle:
        stage = out / "battle"
        copy_project(args.battle.resolve(), stage)
        opened = c("session.open", project=str(stage), requestKey="open")
        c.session = opened["session"]
        state = build(c, stage, opened["revision"])
        state["battle"] = True
    else:
        state = author(c,out,args.crowd)
    state_path.write_text(json.dumps(state,indent=2))
    meta = json.loads((Path(state["app"])/"scenery.json").read_text())
    groups = meta.get("prototypeHierarchy",[]) if state.get("battle") else meta["visuals"].get("hierarchy",[])
    print("Prepared", state["build"], len(groups), "groups", len(meta["pages"]), "pages at", out, flush=True)
    assert groups, meta.get("visuals",{}).get("conventional")
    if not state.get("battle"):
        # The moving copy shares the relief's forest instead of demoting it.
        assert not meta["visuals"].get("conventional"), meta["visuals"]["conventional"]
    if args.conventional and not state.get("battle"):
        conventional(c, out)
    if args.prepare:
        return
    if not args.agent_only:
        subprocess.run(["node","tests/e2e/clustered-geometry.mjs",str(out)]+(["--compact"] if args.compact else []),
                       cwd=root,check=True,timeout=180)
    if args.agent or args.agent_only:
        observe(c,state,out)


if __name__=="__main__":
    main()
