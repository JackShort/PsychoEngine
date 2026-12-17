"""Rig-bound camera and layered pose proof using a generated character.

Author via public tools, query prepared source matrices independently, then
compare the measured lantern position with the moving emission in the film.
No private media, scene edits after publishing, or reference image needed.
"""
import argparse
import copy
import json
from hashlib import sha256
import struct
import math
from pathlib import Path
from tempfile import TemporaryDirectory

from film_deformation import read_exr
from gpu_fixture import Client, await_build, digest, key, root
from model_characters import start, wardrobe

W, H = 400, 224
BASE = [0, .206, 0]
RATES = (24, 60)
BINDINGS = {
    "grip": dict(socket="grip"),
    "lamp": dict(node="socket.grip"),
    "wrist": dict(role="hand.L"),
    "reach": dict(role="hand.R"),
    "face": dict(role="head"),
}
PARAMS = dict(width=W, height=H, subjects=list(BINDINGS), measures=["screenBounds", "focus"])


def author(c, out):
    revision = start(c, out, None)
    profile, parts, _, _ = wardrobe(None)
    made = c("models.assemble", base=revision, id="guide", source="walker",
             profile=profile, parts=parts, requestKey=key())
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465865")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source="""
function step(f){
  return {actors:{pilot:{clip:"wave", seconds:f.tick/60}}, state:{n:f.tick}}
}
return {step}"""),
        dict(op="create", id="pilot", at=BASE, components={
            "Driver": {}, "Visual": dict(kind="model", asset="guide", clip="wave")}),
        dict(op="create", id="wall", at=[0, 2.2, -2.3], components={
            "Visual": dict(kind="box", size=[14, 4.8, .25], color="#344d60", roughness=.81)}),
        dict(op="create", id="plinth", at=[0, .1, 0], components={
            "Visual": dict(kind="cylinder", size=[2.1, .212, 2.1], color="#3e5870", segments=60)}),
    ]
    revision = c("scene.patch", base=made["revision"], ops=ops, requestKey=key())["revision"]
    job = c("build.create", revision=revision, requestKey=key())
    published = await_build(c, job)
    assert published["state"] == "succeeded", published
    build = published["result"]["build"]
    assert c("build.verify", build=build)["verified"] > 0
    player = next((out/"project"/".engine"/"builds"/build).rglob("player_bg.wasm"))
    return dict(build=build, revision=revision, playerSha256=digest(player), model=made["details"]["digest"])


def seq(rate):
    bindings = {id:dict(entity="pilot", rig=rig) for id, rig in BINDINGS.items()}
    bindings["lamp"]["offset"] = [0, -.226, 0]  # actual center of the glowing drum
    def shot(id, first, stop, pilot=None, tick=0):
        return dict(id=id, range=[first,stop], startTick=tick, speed=0, muteEvents=True,
                    focusOn="lamp", actors={"pilot":pilot} if pilot else {},
                    tracks=dict(eye=[0, 1.42, 4.5], target=[0, 1.20, 0], focalMm=40))
    def wave(**pose):
        return dict(clip="wave", tracks=dict(seconds=.62),
                    **(dict(pose=dict(inherit=False, **pose)) if pose else {}))
    weight = dict(keys=[dict(frame=0,value=0),dict(frame=2,value=1)])
    lift = dict(node="role:lowerArm.L", additive=True,
                rotation=[0,0,math.sin(.26),math.cos(.26)], weight=weight)
    pose = dict(inherit=False, layers=[dict(clip="wave", mask="arm.L", seconds=.62)],
                look=[dict(node="role:head", target=[.8,1.9,4.], limit=.4)],
                joints=[dict(node="arm.R", rotation=[0,0,0,1], afterIk=False),
                        dict(node="role:head", scale=[1.1,1,1.1], additive=True, weight=.6)],
                ik=[dict(root="arm.R", joint="elbow.R", end="wrist.R",
                         target=[-.72,1.47,.062], pole=[-.48,1.1,.68])],
                morphs=[dict(node="part.face.0",target="blinkLeft",weight=.89)])
    take = shot("layer", 3, 4, dict(clip="wave", tracks=dict(seconds=0), pose=pose))
    take.update(follow="face", lookAt="lamp", local=True)
    take["tracks"].update(eye=[-.35,.31,3.1], target=[0,0,0])
    return dict(version=1, title="Passing light", fps=[rate,1], shutter=0,
                bindings=bindings, aspect=[25,14], shots=[
                    shot("lift",0,3,wave(joints=[lift])), take,
                    shot("restore",4,5,wave()), shot("play",5,6,tick=13.5)])

def rowset(c, sample):
    if "rows" in sample:
        return sample["rows"]
    if "pages" in sample:
        return [row for page in sample["pages"] for row in rowset(c, page)]
    return rowset(c, c("artifact.read",id=sample["artifact"])["data"])


def native(c, base, sequence):
    args = dict(build=base["build"], revision=base["revision"], sequence=sequence)
    assert c("sequence.validate", **args)["valid"]
    sample = c("sequence.sample", **args, **PARAMS, range=[0,6])
    rows = rowset(c, sample)
    shots = [r["views"][0] for r in rows]
    subjects = [{v["id"]:v for v in view["subjects"]} for view in shots]
    # Use the prepared asset's animation table, independent of camera sampling.
    def attachment(t):
        return next(row for row in c("models.character", id="guide", table="sockets",
                    clip="wave", seconds=t, limit=64)["rows"] if row["id"]=="grip")
    grip = attachment(.62)
    elbow = next(r for r in c("models.character",id="guide",table="roles",
                 clip="wave",seconds=.62,limit=64)["rows"] if r["id"]=="lowerArm.L")
    axis = [BASE[i]+elbow["position"][i] for i in range(3)]
    def rotate(point,t):
        x,y,z = (v-p for v,p in zip(point,axis))
        co,si = math.cos(t*.52),math.sin(t*.52)
        return [axis[0]+co*x-si*y,axis[1]+si*x+co*y,axis[2]+z]
    def mounted(r, y):
        return [BASE[i]+r["position"][i]+r["matrix"][4+i]*y for i in range(3)]
    def require(actual, expected, tolerance=1e-5):
        delta = math.dist(actual, expected)
        assert delta <= tolerance, (actual, expected, delta)
        return delta
    errors = []
    assert len(rows) == 6, sample.keys()
    for j,t in enumerate((0,.5,1,0,0,0)):
        view, actor = shots[j], subjects[j]
        socket = attachment(13.5/60) if j == 5 else grip
        errors.append(require(actor["grip"]["worldAnchor"],rotate(mounted(socket,0),t)))
        errors.append(require(actor["lamp"]["worldAnchor"],rotate(mounted(socket,-.226),t)))
        assert actor["grip"]["rig"]["index"] == socket["node"]
        assert actor["wrist"]["rig"]["node"] == "wrist.L"
        assert abs(actor["lamp"]["focusErrorMeters"]) < 1e-5
        if j < 5:
            require(actor["wrist"]["worldAnchor"], rotate(subjects[0]["wrist"]["worldAnchor"],t))
        if j == 3:
            require(view["camera"]["target"], actor["lamp"]["worldAnchor"])
            require(actor["lamp"]["anchorPx"],[W/2,H/2])
            require(actor["reach"]["worldAnchor"],[-.72,1.47,.062],.002)
            assert view["camera"]["actors"]["pilot"]["pose"]["morphs"][0]["weight"] > .88
        else:
            assert view["camera"]["eye"] == [0,1.42,4.5]
    assert math.dist(subjects[0]["lamp"]["anchorPx"],subjects[2]["lamp"]["anchorPx"]) > 15
    # Request frames again out of order. Neither the solve nor the FK poses
    # may depend on what frame a previous request happened to evaluate.
    for frame in (5,2,3,0):
        repeat = c("sequence.sample", **args, **PARAMS, frame=frame)
        assert repeat["views"] == rows[frame]["views"]
    vanilla = copy.deepcopy(sequence)
    vanilla["bindings"] = {}
    for shot in vanilla["shots"]:
        for control in ("follow", "lookAt", "focusOn", "local", "actors"):
            shot.pop(control,None)
        shot["tracks"] = copy.deepcopy(sequence["shots"][0]["tracks"])
    unedited = c("sequence.sample", **{**args, "sequence":vanilla}, frame=5)
    assert unedited["stateHash"] == sample["stateHash"] and unedited["eventHash"] == sample["eventHash"]
    return dict(stateHash=sample["stateHash"], eventHash=sample["eventHash"], exactSeeks=True,
                authoritativeStateUnchanged=True, maxSocketErrorM=max(errors)), rows


def rejects(c, base, sequence):
    denied = []
    for label, replacement in [
            ("unknownNode", dict(node="missing")),
            ("unknownRole", dict(role="unknown")),
            ("unknownSocket", dict(socket="missing")),
            ("duplicateSelector", dict(node="arm.L",role="head")),
            ("unknownPart", dict(part="Visual.parts.29", node="head")),
            ("unknownMorph", None), ("badQuaternion", None), ("fixedMatrix", None),
            ("missingMask", None), ("invalidChain", None), ("invalidScale", None)]:
        bad = copy.deepcopy(sequence)
        controls = bad["shots"][1]["actors"]["pilot"]["pose"]
        if replacement:
            bad["bindings"]["lamp"]["rig"] = replacement
        elif label == "fixedMatrix":
            controls["joints"][0]["node"] = "socket.grip"
        elif label == "unknownMorph":
            controls["morphs"][0]["target"] = "missing"
        elif label == "badQuaternion":
            controls["joints"][0]["rotation"] = [0,0,0,0]
        elif label == "missingMask":
            controls["layers"][0]["mask"] = "unknown"
        elif label == "invalidChain":
            controls["ik"][0]["root"] = "arm.L"
        else:
            controls["joints"][1]["scale"] = [1,-1,1]
        try:
            c("sequence.validate",build=base["build"], revision=base["revision"], sequence=bad)
        except RuntimeError as e:
            assert "sequence.validate failed" in str(e) and "panicked" not in str(e), e
            denied.append(label)
        else:
            raise AssertionError(label)
    return denied


def render(c, out, base, sequence, rows):
    plan = c("film.plan", build=base["build"], revision=base["revision"], sequence=sequence,
             preset="review", outputs=["png","exr"], passes=["emission","objectId","motion"],
             temporal=1, spatial=1, warmup=1, requestKey=key(), **PARAMS)
    home = out/"project"/plan["root"]
    print("Rendering", sequence["fps"], plan["id"], flush=True)
    if not (home/"manifest.json").is_file():
        state = await_build(c, c("film.render", plan=plan["id"], requestKey=key()))
        assert state["state"] == "succeeded", state
    assert c("film.verify", plan=plan["id"])["valid"]
    report = c("film.replay", plan=plan["id"], limit=0)
    assert report["valid"] and report["matchesPlan"], report
    motion = []
    measured = []
    [pilot] = [int(k) for k,v in json.loads((home/"ids.json").read_text())["objects"].items() if v=="pilot"]
    for i,row in enumerate(rows):
        record = json.loads((home/f"frames/{i:06}.json").read_text())
        view = row["views"][0]
        actual = record["sample"]["views"][0]
        assert actual["camera"] == view["camera"]
        lamp = next(v for v in view["subjects"] if v["id"]=="lamp")
        assert lamp["worldAnchor"] == next(v for v in actual["subjects"] if v["id"]=="lamp")["worldAnchor"]
        def read(channel):
            name = f"passes/{channel}/{i:06}.exr"
            path = home/name
            assert digest(path) == record["files"][name]["sha256"]
            return read_exr(path,W,H,i,channel)
        ids = read("objectId")["ID"]
        lit = read("emission")
        flow = read("motion")
        # Select the warm amber emitter on the actual rendered character.
        mask = [j for j,r in enumerate(lit["R"]) if ids[j]==pilot and r>.4 and r>lit["G"][j]*1.25]
        assert len(mask)>15, (i,len(mask),max(lit["R"]))
        median = lambda values: sorted(values)[len(values)//2]
        center = [sum(j%W+.5 for j in mask)/len(mask),sum(j//W+.5 for j in mask)/len(mask)]
        delta = math.dist(center,lamp["anchorPx"])
        movement = [median([flow[k][j] for j in mask]) for k in "XY"]
        print(i, "pixels", len(mask), "error", round(delta, 3), "motion", movement, flush=True)
        assert delta < 4., (i,center,lamp["anchorPx"])
        measured.append(dict(frame=i, sampledPx=lamp["anchorPx"], emittedPx=center,
                            pixels=len(mask), motionPx=movement,errorPx=delta,
                            emissionPixelsSha256=sha256(b"".join(struct.pack(f"<{len(ch)}f", *ch)
                                for _,ch in sorted(lit.items()))).hexdigest()))
        if i in (1,2):
            expected = [lamp["anchorPx"][axis]-measured[i-1]["sampledPx"][axis] for axis in (0,1)]
            motion.append(math.dist(expected,movement))
            assert motion[-1] < .8, (expected,movement)
        else:
            assert math.hypot(*movement) < .01, (i,movement)
    assert measured[0]["emittedPx"] == measured[4]["emittedPx"]
    return dict(plan=plan["id"], verified=True, replayed=report["compared"], dimensions=[W,H],
                manifestSha256=digest(home/"manifest.json"), maxMotionErrorPx=max(motion), frames=measured)


def script_check(c,base):
    script=(root/"examples/programs/cinema-attach.psy").read_text()
    request=dict(build=base["build"],entity="pilot",rig=dict(socket="grip"),freeze=True,
                 frames=3,inspect=[0,1,2],actors=seq(24)["shots"][0]["actors"])
    result=c("script.run",source=script,input=request,requestKey=key())["result"]
    rows=c("artifact.read",id=result["measurements"])["data"]["rows"]
    points=[r["views"][0]["subjects"][0] for r in rows]
    assert len(points)==3 and all(p["anchorPx"]==[320,180] for p in points)
    travel=math.dist(points[0]["worldAnchor"],points[-1]["worldAnchor"])
    assert .16 < travel < .22
    recipe = root/"examples/programs/cinema-contact.psy"
    source = dict(build=base["build"], sequence=seq(24), width=W, height=H, range=[0,6])
    mount = dict(to="lamp", distanceMeters=.226, toleranceMeters=.0001)
    mount["from"]="grip"
    reach = {"from":"reach","to":[-.72,1.47,.062],"shot":"layer","toleranceMeters":.002}
    def inspect(checks):
        return c("script.run",source=recipe.read_text(),input=dict(source=source,checks=checks),
                 requestKey=key())["result"]
    actual = inspect([mount,reach])
    assert actual["pass"] and [r["tested"] for r in actual["results"]] == [6,1],actual
    failed = inspect([dict(mount, distanceMeters=.12),dict(reach,shot="unknown")])
    assert not failed["pass"] and failed["results"][0]["failed"] == 6
    assert failed["results"][1]["views"] == 0
    return dict(programSha256=sha256(script.encode()).hexdigest(),centeredFrames=3,travelM=travel,
                contacts=actual["results"],contactProgramSha256=digest(recipe),negativeControl=True)


def verify(out, engine, headless):
    out.mkdir(parents=True,exist_ok=True)
    c = Client(engine.resolve(),out/"state")
    record = out/"setup.json"
    if not record.is_file():
        base = author(c,out)
        record.write_text(json.dumps(dict(source=base,session=c.session)))
    initial = json.loads(record.read_text())
    base, c.session = initial["source"], initial["session"]
    result = dict(engineSha256=digest(engine), source=base, rates={}, authoring=script_check(c,base))
    for rate in RATES:
        sequence = seq(rate)
        checks, rows = native(c,base,sequence)
        if rate == RATES[0]:
            result["rejected"] = rejects(c,base,sequence)
        if not headless:
            checks.update(render(c,out,base,sequence,rows))
        result["rates"][str(rate)] = checks
        (out/"report.json").write_text(json.dumps(result,indent=2)+"\n")
        print(rate, "OK", checks["maxSocketErrorM"], flush=True)
    if not headless:
        first, second = result["rates"].values()
        assert first["frames"] == second["frames"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--out",type=Path)
    parser.add_argument("--headless",action="store_true",help="Run CPU checks without WebGPU")
    args = parser.parse_args()
    if args.out:
        verify(args.out.resolve(),args.engine,args.headless)
    else:
        with TemporaryDirectory() as folder:
            verify(Path(folder),args.engine,args.headless)

