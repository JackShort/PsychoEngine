"""Prepare a garment using public authoring commands and an explicit local body.

The fixture never downloads a model. Its calibration expects a +Z, metre-scale,
human biped with spine_03 and walk_inplace, as in the prepared character test.
Keep output private under target. The source project is only read.
"""
from pathlib import Path
import argparse
import json
from math import sqrt
import shutil
from visual_diagnostics import Client, root

CYCLE = 144
TIMES = [1, 19, 42, 59, 83, 109, 131]
CLIP = "walk_inplace"
PANEL = dict(kind="drape", fabric="silk", width=.364, hem=.798, length=1.082,
             segments=[26, 18], color="#7e233a", pleats=4.12, depth=.026, wrap=.023,
             trail=.218, trim=dict(color="#ddb983", width=.034),
             supports=[dict(a=[0, -.246, .12], b=[0, -.58, .09], radius=.162),
                       dict(a=[0, -.648, .104], b=[0, -.85, .166], radius=.208)],
             motion=dict(name="flutter", seconds=CYCLE/60, samples=20,
                         wind=[.31, .33, -3.26], gust=[4.42, .63, -2.93]))
PART = dict(asset="mantle", socket="collar", kind="cape", clips=dict(flutter="wave-cloth"))


def save(path, data):
    path.write_text(json.dumps(data, indent=2))


def fresh(client, out, record):
    template, project = out / "seed", out / "project"
    client("project.create", path=str(template), template="blank", requestKey="seed")
    shutil.copytree(template, project, ignore=shutil.ignore_patterns(".engine"))
    data = json.loads(record.read_text())
    assert record.name.endswith(".asset.json") and data["format"] == "model"
    assert data["source"] == f'assets/data/{data["digest"]}.model'
    (project / "assets/data").mkdir(parents=True, exist_ok=True)
    shutil.copyfile(record, project / "assets" / record.name)
    shutil.copyfile(record.parent.parent / data["source"], project / data["source"])
    opened = client("session.open", project=str(project), requestKey="open")
    client.session = opened["session"]
    return opened["revision"], record.name.removesuffix(".asset.json")


def mount(client, name):
    profile = dict(sockets=dict(collar=dict(node="spine_03", accepts=["cape"])))
    preview = client("models.character", id=name, table="sockets", limit=64, profile=profile)
    m = next(row["matrix"] for row in preview["rows"] if row["id"] == "collar")
    # The neutral socket is metric and orthogonal. Align its local X and
    # negative Y to fitted right and down using inverse bind rotation.
    scale = sqrt(1 + m[0] + m[5] + m[10]) * 2
    assert scale > .1
    profile["sockets"]["collar"]["rotation"] = [
        (m[9]-m[6])/scale, (m[2]-m[8])/scale, (m[4]-m[1])/scale, .25*scale]
    return profile, m


def locate(profile, m, distance):
    delta = [-m[12], 1.517-m[13], -distance-m[14]]
    profile["sockets"]["collar"]["offset"] = [
        sum(delta[j]*m[4*i+j] for j in range(3)) for i in range(3)]


def pose(tick):
    t = (tick % CYCLE) / 60
    layer = dict(clip="wave-cloth", speed=0, seconds=t, additive=True,
                 weight=1 if tick >= CYCLE else 0)
    return dict(clip=CLIP, seconds=t, looping=True, animation=dict(layers=[layer]))


def author(client, out, revision, body):
    request = dict(id="mantle", geometry=PANEL, author="Engine wardrobe study",
                   license="Original panel, playable fixture permitted", distribute=True,
                   settings=dict(coarseTriangles=214, threshold=121))
    response = client("script.run", source="""
        const item=await call("models.prepare",{...ctx.input,base:ctx.revision,requestKey:"panel"})
        return {revision:item.revision, report:item.details.report.preparation.drape,
          bytes:item.details.bytes, digest:item.details.digest}
    """, input=request, requestKey="create-panel")["result"]
    save(out / "panel.json", response)
    print("Cooked panel", response["bytes"], response["report"]["quality"], flush=True)
    revision = response["revision"]
    profile, matrix = mount(client, body)
    samples = [dict(), pose(1), pose(CYCLE+19), pose(CYCLE+78), pose(CYCLE+129)]
    trials = []
    for mm in range(117, 251, 12):
        locate(profile, matrix, mm/1000)
        rows = []
        for options in samples:
            trial = client("models.character", id=body, table="fit", profile=profile,
                           parts=dict(mantle=PART), **options)
            assert trial["compatible"], trial["summary"]["issues"]
            row = trial["rows"][0]
            assert row["complete"]
            rows.append(row["crossingPartTriangles"])
            if rows[-1]:
                break
        trials.append(dict(distance=mm, crossings=rows))
        print("Collar", mm, rows, flush=True)
        if not any(rows):
            break
    assert not any(rows)
    mm += 4
    locate(profile, matrix, mm/1000)
    slot = dict(id="guide", source=body, profile=profile, parts=dict(mantle=PART))
    proposal = client("models.assemble", base=revision, dryRun=True, **slot)
    item = client("models.assemble", base=revision, requestKey="dress", **slot)
    assert item["details"]["digest"] == proposal["details"]["digest"]
    info = item["details"]["character"]
    assert info["skeleton"]["actions"]["wave-cloth"] == "wave-cloth"
    assert info["parts"]["mantle"]["ignoredClips"] == 0
    piece = info["parts"]["mantle"]["pieces"][0]
    save(out / "calibration.json", dict(trials=trials, fitted=mm, slot=slot, piece=piece))
    return item["revision"], piece


def build(client, revision):
    behavior = """
function step(f){
  const t=(f.tick%144)/60
  const layer={clip:"wave-cloth",speed:0,seconds:t,additive:true,weight:f.tick>=144?1:0}
  return {actors:{pilot:{clip:"walk_inplace",seconds:t,animation:{layers:[layer]}}},state:{n:f.tick}}
}
return {step}
"""
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465865")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=behavior),
        dict(op="component.set", entity="camera", component="Transform",
             value=dict(translation=[-1.15, 1.42, -3.1])),
        dict(op="component.set", entity="camera", component="Camera",
             value=dict(target=[0, 1., 0], fov=37)),
        dict(op="create", id="plinth", at=[0, .02, 0], components={
            "Visual":dict(kind="cylinder",size=[2.8,.15,2.8],segments=96,
                          color="#475566",roughness=.38)}),
        dict(op="create", id="wall", at=[0, 2.63, 2.65], components={
            "Visual":dict(kind="box",size=[32,5.5,.14],color="#2f445c",roughness=.76)}),
        dict(op="create", id="pilot", at=[0, .095, 0], components={
            "Driver":{}, "Visual":dict(kind="model",asset="guide",clip=CLIP)})
    ]
    revision=client("scene.patch",base=revision,ops=ops,requestKey="scene")["revision"]
    job=client("build.create",revision=revision,requestKey="build")["id"]
    state=client("job.wait",job=job,timeoutMs=120000)
    assert state["state"]=="succeeded",state
    return state["result"]["build"]


def geometry(client, args, piece, lod):
    req = dict(args, table="vertices", piece=piece, lod=lod, limit=250)
    result = {}
    while True:
        part = client("models.pose", **req)
        for vertex in part["rows"]:
            result[vertex["index"]] = vertex
        if not part["truncated"]:
            break
        req["cursor"] = part["cursor"]
    assert len(result) == part["total"]
    return result


def native(client, built, piece, out):
    run = client("run.start", build=built, requestKey="reference-run")["run"]
    previous = 0
    checks = {}
    probes = {}
    for tick in TIMES + [t+CYCLE for t in TIMES]:
        frame = client("run.step", run=run, expectedTick=previous, ticks=tick-previous,
                       requestKey=f"run-{tick}")
        previous = tick
        actor = client("play.actors", run=run, id="pilot")["rows"][0]
        assert actor["clip"] == CLIP
        args = dict(id="guide", clip=actor["clip"], seconds=actor["seconds"], looping=True,
                    animation=dict(layers=actor["animation"]["layers"]))
        sample = client("models.character", **args, table="sockets", limit=64)
        assert sample["pose"]["unresolvedTargets"] == sample["pose"]["missingClips"] == 0
        sockets = {r["id"]:r["matrix"] for r in sample["rows"]}
        weight = client("models.pose", **args, table="morphs", limit=250)["rows"]
        morphs = {row["target"]:row["weight"] for row in weight if row["name"]=="part.mantle.0"}
        assert len(morphs) == PANEL["motion"]["samples"]
        assert abs(sum(morphs.values())-int(tick>=CYCLE)) < 1e-5
        item = dict(tick=tick, digest=frame["digest"], translation=actor["translation"],
                    clip=actor["clip"], seconds=actor["seconds"], morphs=morphs,
                    collar=sockets["collar"], fit={})
        for lod in ["fine", "coarse"]:
            fit = client("models.character", **args, table="fit", lod=lod)["rows"][0]
            assert fit["complete"]
            evidence = dict(tested=fit["testedPartTriangles"],crossing=fit["crossingPartTriangles"])
            if tick%CYCLE in [19,59,109]:
                points = geometry(client,args,piece,lod)
                key=(tick%CYCLE,lod)
                if tick < CYCLE:
                    probes[key]=points
                else:
                    pins, hems = [], []
                    for i, p in points.items():
                        v = p["uv"][1]
                        a,b=p["position"], probes[key][i]["position"]
                        d = sqrt(sum((x-y)**2 for x,y in zip(a,b)))
                        if v < 1e-6: pins.append(d)
                        if v > .99999: hems.append(d)
                    assert max(pins)<.00001
                    assert max(hems)>.01
                    evidence.update(pinned=len(pins),peakPin=max(pins),peakHem=max(hems))
            item["fit"][lod]=evidence
        checks[tick]=item
        print("Measured",tick,item["fit"],flush=True)
        save(out / "setup.json",dict(build=built,piece=piece,cycle=CYCLE,samples=checks))
    for tick in TIMES:
        assert checks[tick]["collar"]==checks[tick+CYCLE]["collar"]
    return checks


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prepared",type=Path,required=True)
    parser.add_argument("--out",type=Path,required=True)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    args=parser.parse_args()
    out=args.out.resolve()
    out.mkdir(parents=True,exist_ok=True)
    client=Client(args.engine.resolve(),out/"state")
    client.env.pop("ENGINE_SOCKET",None)
    revision,body=fresh(client,out,args.prepared.resolve())
    revision,piece=author(client,out,revision,body)
    built=build(client,revision)
    checks=native(client,built,piece,out)
    assert all(k["crossing"]==0 for s in checks.values() for k in s["fit"].values())


if __name__=="__main__":
    main()
