"""Inspect entrance-pupil blur and verify it against the public camera schedule."""
import argparse
import json
import math
import runpy
import subprocess
from pathlib import Path
from engine_fixture import Project
from gpu_fixture import Client, digest, key, root

# Reuse the small, independently sealed test scene and GPU probe assets.
fixture = runpy.run_path(str(Path(__file__).with_name("film-clipping.py")))
create, pin, shot, deliver, plane, fail = (fixture[name] for name in
    ("create", "pin", "shot", "deliver", "plane", "expect_error"))
W, H, HEAD = fixture["W"], fixture["H"], fixture["HEAD"]
EYE, AIM = [0, 2, 0], [0, 2, -5]
NAMES = ["gate", "dial", "wall"]


def sub(a, b):
    return [x-y for x, y in zip(a, b)]


def dot(a, b):
    return sum(x*y for x, y in zip(a, b))


def cross(a, b):
    return [a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]]


def unit(v):
    return [x/math.hypot(*v) for x in v]


def projected(camera, point):
    # Reconstruct from the exact player wire record, including the cropped
    # principal point, roll, subpixel offsets and entrance-pupil translation.
    ray = unit(sub(camera["target"], camera["eye"]))
    right = unit(cross(ray, camera.get("filmUp", [0, 1, 0])))
    up = cross(right, ray)
    vec = sub(point, camera["eye"])
    px = (H*.5)/math.tan(math.radians(camera["fov"]*.5))/dot(vec, ray)
    x, y = camera["filmShift"]
    return [W*.5+px*dot(right, vec)+x, H*.5-px*dot(up, vec)-y]


def sample(c, state, seq, **kwargs):
    payload = dict(sequence=seq, width=W, height=H, subjects=NAMES, measures=["depthOfField"], frame=0)
    report = c("sequence.sample", **state, **dict(payload, **kwargs))
    return report, report["views"][0]


def angular(c, state):
    # Matched jitter samples with f/1.25 and f/16. Subtract corresponding
    # projections to isolate pupil translation from pixel filtering.
    wide, narrow = 1.25, 16.
    item = shot("oblique", 0, [.1, 2.1, 0], [-.2, 2, -5], near=.07, far=12,
                focalMm=32, aperture=wide, focusMeters=2.9, roll=.31)
    item["stabilization"] = dict(version=1, mode="worldUp")
    seq = dict(HEAD, crop=[.08, .15, .8, .91], shots=[item])
    options = dict(subjects=NAMES, focusTolerancePx=.75, temporal=2, spatial=8)
    _, view = sample(c, state, seq, focusTolerancePx=.75)
    alternate=Project.mcp(c,"sequence.sample",**state,sequence=seq,subjects=NAMES,frame=0,
                          width=W,height=H,focusTolerancePx=.75,measures=["depthOfField"])
    assert alternate["views"][0]==view
    plan = pin(c, state, seq, **options)
    item["tracks"]["aperture"] = narrow
    other = pin(c, state, seq, **options)
    a, b = [c("film.schedule", plan=p["id"], frame=0) for p in (plan, other)]
    assert len(a["rows"]) == len(b["rows"]) == 16
    pupil = plan["apertureSampling"]
    assert pupil == a["center"]["apertureSampling"]
    assert pupil["mode"] == "integrated" and pupil["samplesPerView"] == 16
    assert pupil["pupilSampled"] and pupil["limitPx"] == .75
    depth = c("film.schedule", plan=plan["id"], frame=0, channel="depth")
    single = depth["center"]["apertureSampling"]
    assert single["mode"] == "geometryReference" and not single["pupilSampled"]
    results = {}
    for s in view["subjects"]:
        px = s["depthOfField"]["diameterPx"]
        seen = []
        for row, other_row in zip(a["rows"], b["rows"]):
            ca, cb = row["camera"], other_row["camera"]
            assert row["seed"] == other_row["seed"]
            pa, pb = [projected(cam, s["worldAnchor"]) for cam in (ca, cb)]
            fraction = math.dist(ca["eye"], view["camera"]["eye"])/(32*.0005/wide)
            assert 0 < fraction <= 1
            estimate = 2*math.dist(pa, pb)/fraction/(1-wide/narrow)
            assert abs(px-estimate) < 1e-8, (s["id"], px, estimate)
            seen.append(estimate)
        results[s["id"]] = dict(predictedPx=px, lowPx=min(seen), highPx=max(seen),
                                maxErrorPx=max(abs(px-v) for v in seen))
    return dict(plans=[plan["id"],other["id"]],mcpMatches=True,projected=results,pupil=pupil,geometry=single,
                field=view["depthOfField"])


def sweep(c,state):
    # Paired near/far anchors over three focal lengths and aperture extremes.
    shots=[]
    for focal in (12,35,144):
        for aperture in (.5,2,16,128):
            for focus in (.045,1.4,400):
                shots.append(shot("lens"+str(len(shots)),len(shots),EYE,AIM,
                     near=.012,far=420,focalMm=focal,aperture=aperture,focusMeters=focus))
    report=c("sequence.sample",**state,sequence=dict(HEAD,shots=shots),width=W,height=H,
             range=[0,len(shots)],subjects=["gate","dial","wall"],measures=["depthOfField"])
    rows=report.get("rows") or c("artifact.read",id=report["artifact"])["data"]["rows"]
    assert len(rows)==len(shots)
    errors=[]
    for row in rows:
        v=row["views"][0]
        tracks=shots[row["frame"]]["tracks"]
        f,n,d=(tracks[key] for key in ("focalMm","aperture","focusMeters"))
        # Independent sensor-width form, without using the engine's FOV.
        k=f*f*W/(36000*n)
        for s in v["subjects"]:
            field=s["depthOfField"]
            expected=k*abs(1/d-1/s["depthMeters"])
            errors.append(abs(expected-field["diameterPx"]))
            assert math.isclose(expected,field["diameterPx"],rel_tol=1e-12)
            assert field["withinLimit"]==(expected<=1)
        for z in v["depthOfField"]["rangeMeters"]:
            if z is not None:
                assert math.isclose(k*abs(1/d-1/z),1,rel_tol=1e-10)
    return dict(lenses=len(rows),anchors=len(errors),maxAbsoluteErrorPx=max(errors))


def limits(c, state):
    seq = dict(HEAD, shots=[shot("range", 0, EYE, AIM, near=.07, far=12, focusMeters=3,
                                 aperture=2, focalMm=35)])
    legacy, plain = sample(c, state, seq, measures=["focus"])
    report, v = sample(c, state, seq)
    assert "depthOfField" not in plain
    assert "depthOfField" not in plain["subjects"][0]
    assert legacy["take"] == report["take"] and legacy["stateHash"] == report["stateHash"]
    assert v["depthOfField"]["limitPx"] == 1
    stats = report["measures"]["depthOfField"]
    assert stats["units"] == "px" and stats["violationFrames"] == 1 and stats["firstViolation"] == 0
    assert math.isclose(stats["worst"], v["subjects"][0]["depthOfField"]["diameterPx"])
    doubles = sample(c,state,seq,width=W*2,height=H*2)[1]
    for a,b in zip(v["subjects"], doubles["subjects"]):
        assert math.isclose(a["depthOfField"]["diameterPx"]*2,b["depthOfField"]["diameterPx"])
    field = v["depthOfField"]
    close, far = field["rangeMeters"]
    assert close < 3 < far and not field["farUnbounded"]
    assert v["subjects"][1]["depthOfField"]["diameterPx"] < 1e-10
    assert 1 <= field["anchors"]["suggestion"]["minimumFNumber"] < 128
    assert field["bounds"]["suggestion"]["minimumFNumber"] > field["anchors"]["suggestion"]["minimumFNumber"]
    for limit in (0,.009,4097):
        fail(sample,c,state,seq,focusTolerancePx=limit,needle="focusTolerancePx")
    impossible = sample(c,state,seq,focusTolerancePx=.01)[1]["depthOfField"]
    assert not impossible["anchors"]["suggestion"]["feasible"]
    deep = sample(c,state,seq,focusTolerancePx=100)[1]["depthOfField"]
    assert deep["farUnbounded"] and deep["rangeMeters"][1] is None and deep["clippedRangeMeters"][1] == 12
    # Clip a sliver of gate, with the center before the near limit. Its
    # surviving edge can have a bound even when the anchor is unavailable.
    seq["shots"][0]["tracks"].update(nearMeters=.76,farMeters=.78)
    cropped = sample(c,state,seq)[1]
    edge = cropped["subjects"][0]["depthOfField"]
    assert edge["reason"] == "beforeNear" and edge["diameterPx"] is None
    assert edge["bounds"]["depthRangeMeters"] == [.76, .78]
    assert cropped["depthOfField"]["anchors"]["suggestion"] is None
    assert cropped["depthOfField"]["bounds"]["included"] == 1
    assert cropped["depthOfField"]["clippedRangeMeters"] is None
    return dict(default=field, summary=stats, impossible=impossible, distant=deep, clipped=edge)


def rack(c, state):
    item = shot("rack",0,EYE,AIM,near=.07,far=12,focalMm=35,aperture=2,
                focusMix=fixture["curve"](0,.5,1))
    item.update(range=[0,3],focusFrom="gate",focusOn="dial")
    seq = dict(HEAD,shots=[item])
    selections = [2,0,1,2]
    report = c("sequence.sample",**state,sequence=seq,width=W,height=H,frames=selections,
               subjects=["gate","dial"],focusTolerancePx=2.4,measures=["depthOfField"])
    summary = report["measures"]["depthOfField"]
    assert summary["violationFrames"] == 2 and report["uniqueFrames"] == 3
    assert summary["measuredFrames"] == 3 and math.isclose(summary["violationSeconds"],2/24)
    assert [r["frame"] for r in report["rows"]] == selections
    assert report["rows"][0]==report["rows"][-1]
    pairs = []
    for row in report["rows"][:3]:
        i = row["frame"]
        v = row["views"][0]
        d = v["camera"]["focusMeters"]
        assert math.isclose(d, [.75,1.2,3][i])
        left,right = [s["depthOfField"] for s in v["subjects"]]
        assert left["withinLimit"]==(i!=2)
        assert right["withinLimit"]==(i!=0)
        if i == 1:
            assert math.isclose(left["diameterPx"],right["diameterPx"])
            assert math.isclose(v["depthOfField"]["anchors"]["suggestion"]["focusMeters"],d)
        pairs.append(dict(frame=i,focusMeters=d,gate=left["diameterPx"],dial=right["diameterPx"]))
    return dict(frames=pairs,summary=summary,violations=report["violations"])


def script(c,state):
    src = (root/"examples/programs/cinema-focus.psy").read_text()
    def inspect(**kw):
        opts=dict(state,subjects=NAMES,eye=EYE,target=AIM,resolution=[W,H],samples=8,
                  limitPx=1,nearMeters=.07,farMeters=12)
        return c("script.run",source=src,input=dict(opts,**kw),requestKey=key())["result"]
    anchors = inspect()
    bounds = inspect(coverBounds=True)
    for fit, member in ((anchors,"anchors"),(bounds,"bounds")):
        assert fit["ready"] and fit["sampling"]["pupilSampled"]
        assert fit["sampling"]["samplesPerView"] == 8
        recommendation = fit["original"][member]["suggestion"]
        assert fit["tracks"]["aperture"] == recommendation["minimumFNumber"]
        assert fit["tracks"]["focusMeters"] == recommendation["focusMeters"]
        assert all(s["focus"]["withinLimit"] for s in fit["subjects"])
    assert not anchors["subjects"][0]["focus"]["bounds"]["withinLimit"]
    assert all(s["focus"]["bounds"]["withinLimit"] for s in bounds["subjects"])
    assert not inspect(subjects=["cap","wall"])["ready"]
    assert not inspect(limitPx=.01)["ready"]
    return dict(anchors=anchors,bounds=bounds)


def edge_plan(c,state):
    # The gate is the only object between the directed planes. Its emitting
    # front face projects to the same central column in both exposures.
    seq = dict(HEAD,shots=[
        shot("sharp",0,EYE,AIM,near=.1,far=1.25,focalMm=35,aperture=1,focusMeters=.71),
        shot("soft",1,EYE,AIM,near=.1,far=1.25,focalMm=35,aperture=1,focusMeters=9.9)])
    base = dict(focusTolerancePx=1.,measures=["depthOfField"],subjects=["gate"],
                passes=["emission","objectId"])
    p = pin(c,state,seq,**base,spatial=16,temporal=1)
    single = pin(c,state,seq,**base)
    single_report = c("film.schedule",plan=single["id"],frame=1)
    mode = single_report["center"]["apertureSampling"]
    assert mode["mode"]=="singlePinhole" and not mode["pupilSampled"]
    assert single["apertureSampling"]==mode
    # Adding review settings cannot perturb the beauty schedule, seed or take.
    plain = pin(c,state,seq,passes=base["passes"])
    assert "apertureSampling" not in plain
    assert c("film.schedule",plan=plain["id"],frame=1)["schedule"]==single_report["schedule"]
    return p,dict(plan=p["id"],pinhole=single["id"],pinholeMode=mode)


def render(c,out,p):
    home = deliver(c,out,p)
    measurements = []
    for i in range(2):
        row = json.loads((home/f"frames/{i:06}.json").read_text())["sample"]
        assert row["apertureSampling"] == p["apertureSampling"]
        focus = row["views"][0]["subjects"][0]["depthOfField"]
        schedule = c("film.schedule",plan=p["id"],frame=i,channel="emission")
        assert schedule["matchesReceipt"] and len(schedule["rows"]) == 16
        # Measure the first edge on a strip through the center. A raster
        # sample hits the box when its center lies between these boundaries.
        candidates = [projected(r["camera"],[0,2+.203*.5,-.71])[1] for r in schedule["rows"]]
        rgb = plane(home,i,"emission")["R"]
        trace = [rgb[y*W+W//2] for y in range(H//2+1)]
        assert trace[-1]>.001 and abs(trace[0])<1e-6
        profile = [x/trace[-1] for x in trace]
        expected = [sum(y+.5>=edge for edge in candidates)/16 for y in range(H//2+1)]
        distance = [abs(a-b) for a,b in zip(profile,expected)]
        width = sum(.01 < v < .99 for v in profile)
        assert max(distance)<.07 and sum(distance)<.18, (i,width,distance)
        span = max(candidates)-min(candidates)
        assert (width<=1 if i==0 else width>=5), (width,i)
        measurements.append(dict(frame=i,focus=focus,first=min(candidates),last=max(candidates),
            sampleSpreadPx=span,transitionPixels=width,profileMaxError=max(distance),
            profileL1=sum(distance),sha256=digest(home/f"png/{i:06}.png")))
    metrics = c("film.metrics",plan=p["id"],subject="gate",
                fields=["defocusPx","boundsDefocusPx","minimumFNumber"],
                test={"field":"defocusPx","op":"gt","value":1})
    assert metrics["committed"]==2
    assert metrics["summary"]["defocusPx"]["max"]["frame"]==1
    assert metrics["summary"]["boundsDefocusPx"]["samples"]==2
    assert metrics["matches"]["ranges"]==[[1,2]]
    for item in measurements:
        i=item["frame"]
        f=item["focus"]
        assert math.isclose(metrics["rows"][i]["values"]["defocusPx"],f["diameterPx"])
        assert math.isclose(metrics["rows"][i]["values"]["boundsDefocusPx"],f["bounds"]["diameterPx"])
    return dict(frames=measurements,metrics=metrics["summary"],manifest=digest(home/"manifest.json"))


def run(args):
    out = args.out.resolve()
    assert (out/"game").resolve().is_relative_to(out) and not out.is_relative_to(root/"examples")
    out.mkdir(exist_ok=True,parents=True)
    c = Client(args.engine.resolve(),out/"state")
    state = create(c,out)["clean"]
    proof = dict(engine=digest(c.binary),build=state["build"],resolution=[W,H])
    for command in ["sequence.sample","film.plan","film.preview","film.direct"]:
        raw = subprocess.check_output([c.binary,"describe",command],cwd=root,env=c.env,timeout=20)
        props = json.loads(raw)["inputSchema"]["properties"]
        assert props["focusTolerancePx"]["minimum"]==.01
        assert "depthOfField" in props["measures"]["description"]
    proof["optics"] = angular(c,state)
    proof["limits"] = limits(c,state)
    proof["sweep"] = sweep(c,state)
    proof["rack"] = rack(c,state)
    proof["script"] = script(c,state)
    p, proof["edge"] = edge_plan(c,state)
    file = out/("focus.json" if args.render else "focus-headless.json")
    if args.render:
        proof["edge"]["render"] = render(c,out,p)
    file.write_text(json.dumps(proof,indent=2)+"\n")
    print("Passed", file)


if __name__=="__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",required=True,type=Path)
    parser.add_argument("--out",required=True,type=Path)
    parser.add_argument("--render",action="store_true",help="Render two 16-sample frames with local WebGPU")
    run(parser.parse_args())
