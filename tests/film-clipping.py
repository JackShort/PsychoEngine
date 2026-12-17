"""Physical camera planes, clipping, visibility and GPU depth over public film APIs."""
import argparse
import copy
import json
import math
from pathlib import Path
from film_deformation import read_exr
from gpu_fixture import Client, await_build, digest, key, root


# The guest uses only the public graph ABI. Half 1 reports opaque axial
# metres, composed radial metres and the sampled clip Z. Half 2 reports
# the near and far planes recovered independently from the inverse.
PROBE = """
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
@fragment fn fs_main(@builtin(position) p:vec4f)->@location(0) vec4f {
    let q=textureLoad(image,vec2i(p.xy),0);
    let z=textureLoad(deviceZ,vec2i(p.xy),0);
    let uv=p.xy*oe.screen.zw;
    let at=oe.inverseClip*vec4f((uv-.5)*vec2f(2.,-2.),z,1.);
    let axial=1./at.w;
    if uv.x<.5{return vec4f(axial,q.w,z,q.w);}
    let n=1./oe.inverseClip[3].w;
    let far=1./(oe.inverseClip[3].w+oe.inverseClip[2].w);
    let ray=oe_ray(uv);
    return vec4f(n,far,dot(ray,normalize(at.xyz/at.w-oe.eye.xyz)),q.a);
}
"""
W, H = 256,160
FMT = dict(width=W,height=H,preset="review",spatial=1,temporal=1,warmup=1,rays=32,
           outputs=["png","exr"],passes=["depth","motion","objectId","atmosphere"],samplingSeed=14)
HEAD = dict(version=1,aspect=[8,5],fps=[24,1],shutter=0)
STACK = ["cap","gate","dial","wall"]


def graph():
    stage = dict(id="inspect",stage="post",vertices=3,depth="none",source=PROBE,
                 bindings=[dict(resource="@scene",name="image"),dict(resource="@depth",name="deviceZ")])
    gpu = dict(abi=1,budget=dict(bytes=1024,invocations=0,vertices=3),passes=[stage])
    grants = ["gpu.frame","gpu.render","gpu.scene"]
    manifest = dict(abi=2,version="1.0.0",profile="simulation-v2",targets=["web","headless"],
                    imports=[],capabilities=grants,simulation=dict(stateBytes=0),gpu=gpu,
                    limits=dict(fuel=0,memoryPages=0,hostCalls=0,outputs=0))
    return dict(id="probe",manifest=manifest,grants=grants)


def create(c, out):
    file = out/"stage.json"
    if file.exists():
        state = json.loads(file.read_text())
        c.session = state["session"]
        return state
    game = out/"game"
    c("project.create",path=str(game),template="blank",requestKey=key())
    start = c("session.open",project=str(game),requestKey=key())
    c.session = start["session"]
    sea = dict(form="flat",elevation=-2,water="sea",waterColor="#175477",
               hydrology={"bodies":[dict(id="water",kind="ocean",height=0,drag=6)]})
    ops = [
        dict(op="game.set", field="play", value=dict(state={})),
        dict(op="script.set",id="game",source="""
return {step(f){return {camera:{eye:[0,2,0],target:[0,2,-5],fov:36}}}}
"""),
        dict(op="terrain.configure",value=sea),
    ]
    for name,at,size,rgb in [
        ("cap",[0,2,-.045],[.023,.016,.018],"#7ed0b0"),
        ("gate",[0,2,-.75],[.34,.203,.08],"#b84029"),
        ("dial",[0,2,-3],[1.6,.79,.1],"#ecc554"),
        ("wall",[0,2,-10],[7.7,4,.2],"#2358a1"),
        ("island",[25,10,-4],[18,12,1],"#f5cd82")]:
        part = dict(kind="box",size=size,color=rgb,emission=.45)
        # Scene root heights are relative to the authored ground.
        at[1] -= sea["elevation"]
        ops.append(dict(op="create",id=name,at=at,components=dict(Visual=part)))
    first = c("scene.patch",base=start["revision"],ops=ops,requestKey=key())["revision"]
    second = c("plugin.install",base=first,requestKey=key(),**graph())["revision"]
    state = dict(session=c.session)
    for k,r in (("clean",first),("plugin",second)):
        job = await_build(c,c("build.create",revision=r,requestKey=key()),600)
        assert job["state"] == "succeeded", str(job)[:1600]
        build = job["result"]["build"]
        assert c("build.verify",build=build)["verified"] > 0
        state[k] = dict(build=build,revision=r)
    file.write_text(json.dumps(state,indent=2))
    return state


def curve(*values):
    return dict(keys=[dict(frame=i,value=v) for i,v in enumerate(values)])


def shot(name, i, eye, target, near=None, far=None, **kw):
    tracks=dict(eye=eye,target=target,**kw)
    if near is not None:
        tracks["nearMeters"]=near
    if far is not None:
        tracks["farMeters"]=far
    return dict(id=name,range=[i,i+1],startTick=2,speed=0,muteEvents=True,tracks=tracks)


def sequence(legacy=False):
    comp = ([0,2,0],[0,2,-5])
    sea = ([-10,2,0],[-10,-2,0])
    tele = ([25,10,560],[25,10,-4])
    if legacy:
        return dict(HEAD,shots=[shot("default",0,*comp),shot("water",1,*sea),
                                shot("far",2,*tele,focalMm=164)])
    first = shot("change",0,*comp,near=curve(.012,.07,.81,3.2,3.2,.75),
                 far=curve(12,12,12,12,7,12),focusMeters=curve(.045,1,3,10,10,.75))
    first["range"] = [0,6]
    return dict(HEAD,shots=[
        first,shot("tele",6,*tele,near=1,far=700,focalMm=164),
        shot("horizon",7,*tele,near=1,far=520,focalMm=164),
        shot("ocean",8,*sea,near=.15,far=10),
        shot("below",9,*sea,near=2.5,far=10),
        shot("empty",10,*sea,near=.2,far=1.5)
    ])


def pin(c, state, seq, **fmt):
    return c("film.plan",**state,sequence=seq,**dict(FMT,**fmt),requestKey=key())


def deliver(c, out, p):
    folder = out/"game"/p["root"]
    if not (folder/"manifest.json").is_file():
        print("Rendering", p["id"], flush=True)
        job = await_build(c, c("film.render", plan=p["id"], requestKey=key()), 800)
        assert job["state"] == "succeeded", str(job)[:1800]
    assert c("film.verify", plan=p["id"])["valid"]
    replay = c("film.replay", plan=p["id"], limit=0)
    assert replay["valid"] and replay["matchesPlan"] and replay["matchesLedger"]
    return folder


def plane(home,i,channel):
    file = home/("exr" if channel=="beauty" else "passes/"+channel)/f"{i:06}.exr"
    return read_exr(file,W,H,i,channel,canonical=True)


def baseline(c, out, state, gpu):
    p = pin(c,state,sequence(True))
    result = dict(plan=p["id"], build=p["build"], take=p["take"])
    result["schedules"] = [c("film.schedule", plan=p["id"], frame=i)["schedule"] for i in range(3)]
    if gpu:
        home = deliver(c,out,p)
        result["frames"] = []
        for i in range(3):
            row = json.loads((home/f"frames/{i:06}.json").read_text())
            result["frames"].append({k:v["sha256"] for k,v in row["files"].items()})
    return result



def compare_legacy(c, before, now):
    comparison=c("film.compare",left=before["plan"],right=now["plan"],mode="pixels",decode=True)
    assert comparison["sameTake"] and comparison["sameLightingBudget"]
    result={k:comparison[k] for k in ("left","right","match","sameRenderer","sameTake",
                                      "sameReportedDevice","sameLightingBudget")}
    # A new shader binary necessarily changes renderer identity. Keep that
    # fact beside the independent decoded pixel checks, even when they pass.
    result["frames"]=[]
    assert len(comparison["rows"])==3
    for row in comparison["rows"]:
        assert row["match"] and row["samePoseAndTime"]
        channels=row["channels"]
        assert all(ch["match"] and ch["sameSchedule"] for ch in channels.values())
        assert all(channels[k]["equalFiles"] for k in ("objectId","motion","depth"))
        assert channels["png"]["p99Absolute8"]<=1
        assert all(channels[k]["rmse"]<=.0025 for k in ("beauty","atmosphere"))
        result["frames"].append(dict(frame=row["frame"],samePoseAndTime=row["samePoseAndTime"],
             match=row["match"],channels={k:{a:b for a,b in v.items() if a not in ("left","right")}
             for k,v in channels.items()}))
    return result


def expect_error(call, *args, needle, **kw):
    try:
        call(*args,**kw)
    except RuntimeError as e:
        assert needle.lower() in str(e).lower(), e
        return True
    raise AssertionError(("accepted",args,kw))


def contracts(c,state,legacy=None):
    seq = sequence()
    assert c("sequence.validate", **state, sequence=seq)["valid"]
    target = dict(nearMeters=.81,farMeters=12)
    count = 0
    for n,f,reason in [(.009,1,"nearMeters"),(.2,.2,"nearMeters"),(2,.3,"nearMeters"),
                       (3,3.0001,"nearMeters"),(1,12000,"farMeters"),(.01,1001,"100000")]:
        bad = copy.deepcopy(seq)
        bad["shots"][0]["tracks"].update(nearMeters=n,farMeters=f)
        count += expect_error(c,"sequence.validate",**state,sequence=bad,needle=reason)
    # Both centre keys are legal. A cubic tangent makes near > far inside
    # frame zero's exposure. The plan must fail before a GPU job can start.
    pulse = dict(HEAD,shots=[dict(id="bad",range=[0,2],startTick=1,camera="game",
                 tracks=dict(nearMeters=dict(interpolation="cubic",keys=[
                     dict(frame=0,value=1,outTangent=14), dict(frame=1,value=1)]),farMeters=2))])
    pulse["shutter"]=360
    assert c("sequence.validate",**state,sequence=pulse)["valid"]
    count += expect_error(pin,c,state,pulse,needle="nearMeters",frame=0,temporal=8)
    count += expect_error(c,"film.direct",**state,action="estimate",
                          camera=dict(eye=[0,2,0],target=[0,2,-5],nearMeters=.1),
                          nearMeters=.2,requestKey=key(),needle="more than once")
    cursor = seq["shots"][0]
    test = dict(HEAD, shots=[dict(cursor,range=[0,1],tracks=dict(
        eye=[0,2,0],target=[0,2,-5],nearMeters=.012,farMeters=12), focusOn="cap")])
    macro = c("sequence.sample",**state,sequence=test,frame=0)["rows"][0]["views"][0]["camera"]
    assert abs(macro["focusMeters"]-.045)<1e-5
    assert not macro["focusOutsideClip"]
    if legacy:
        old = c.env.get("ENGINE_CINEMA_CLIENT")
        try:
            c.env["ENGINE_CINEMA_CLIENT"]=str(legacy.resolve())
            count += expect_error(pin,c,state,test,needle="filmClipVersion")
        finally:
            if old:
                c.env["ENGINE_CINEMA_CLIENT"]=old
            else:
                c.env.pop("ENGINE_CINEMA_CLIENT",None)
    # The same authored limits must constrain the two-subject rail solver.
    rail = dict(id="fit",range=[0,2],camera="game",startTick=1,
                tracks=dict(nearMeters=1.2,farMeters=curve(14,9)),
                framing=dict(subjects=["gate","wall"],offsets=[0,0,2],locks=["lens"]))
    rows = c("sequence.sample",**state,sequence=dict(HEAD,shots=[rail]),range=[0,2],
             width=W,height=H,measures=["composition"])["rows"]
    good, blocked = [r["views"][0] for r in rows]
    fit = good["camera"]["framing"]
    assert fit["feasible"] and abs(fit["offsetMeters"][2]-.49) < 1e-4, fit
    assert not blocked["camera"]["framing"]["feasible"], blocked
    [wall] = [v for v in blocked["subjects"] if v["id"]=="wall"]
    assert "far" in wall["composition"]["violations"]
    # Sample a zoomed cut with animated planes and perfect stillness.
    ramp = dict(HEAD,shots=[dict(id="pull",range=[0,2],startTick=4,camera="game",
                speed=0,muteEvents=True,tracks=dict(nearMeters=curve(.1,.9),farMeters=curve(18,22)))])
    ramp["shutter"]=360
    p=pin(c,state,ramp,temporal=8,spatial=2)
    samples=c("film.schedule",plan=p["id"],frame=0)["rows"]
    assert len(samples)==16
    for i,row in enumerate(samples):
        u=max(0.,(i//2+.5)/8-.5)
        assert math.dist(row["camera"]["filmClip"],[.1+.8*u,18+4*u])<1e-10
    script = (root/"examples/programs/cinema-clipping.psy").read_text()
    checked = c("script.run",source=script,input=dict(state,subjects=["gate","dial"],
                eye=[0,2,0],target=[0,2,-5],**target),requestKey=key())["result"]
    assert checked["planes"]==[.81,12]
    assert checked["subjects"]=={"gate":"beforeNear","dial":"inside"}
    return dict(refusals=count,macroFocus=macro["focusMeters"],railOffset=fit["offsetMeters"],
                clippingPreventedFit=True,shutterPlan=p["id"],samples=len(samples),psychoscript=checked)


def sight_checks(c, state):
    # Neither front nor back corners survive this slab. Its visible extent
    # comes solely from intersections with the twelve edges of the box.
    seq=dict(HEAD,shots=[
        shot("cut",0,[0,2,0],[0,2,-5],near=.74,far=.76),
        shot("oblique",1,[0,2,0],[0,2,-5],near=.5,far=30),
        shot("eye",2,[0,2,-.045],[0,2,-5],near=.4,far=12),
        shot("legacy",3,[0,2,0],[0,2,-5])
    ])
    proof={}
    for mode in ["meshClearance","clearance"]:
        report=c("sequence.sample",**state,sequence=seq,width=W,height=H,range=[0,4],
                 subjects=["gate","wall","cap","island"],measures=["composition",mode,"obstruction"])
        rows=report.get("rows") or c("artifact.read",id=report["artifact"])["data"]["rows"]
        cut,oblique,eye,legacy=[{s["id"]:s for s in r["views"][0]["subjects"]} for r in rows]
        gate=cut["gate"]
        assert gate["depthClip"]=="both" and gate["status"]=="projected"
        assert gate["sightLine"]["status"]=="clear"
        assert gate["physicalSightLine"]["blocker"]=="cap"
        width=gate["depthBoundsPx"][2]-gate["depthBoundsPx"][0]
        full=gate["boundsPx"][2]-gate["boundsPx"][0]
        assert abs(width/full - .71/.74)<1e-6
        wall=oblique["wall"]
        assert wall["sightLine"]["blocker"]=="gate" and wall["physicalSightLine"]["blocker"]=="cap"
        assert abs(wall["sightLine"]["firstHitMeters"]-.71)<1e-5
        assert abs(wall["physicalSightLine"]["firstHitMeters"]-.036)<1e-5
        distant=oblique["island"]
        assert math.isclose(distant["sightLine"]["startMeters"],.5*math.hypot(25,8,4)/4)
        assert eye["cap"]["depthBounds"] is None and eye["cap"]["status"]=="offscreen"
        assert legacy["gate"]["sightLine"]["blocker"]=="cap"
        assert "physicalSightLine" not in legacy["gate"] and "depthBounds" not in legacy["gate"]
        proof[mode]=dict(visibleGate=gate["sightLine"],physicalGate=gate["physicalSightLine"],
             visibleWall=wall["sightLine"],physicalWall=wall["physicalSightLine"],
             obliqueNearMeters=.5,obliqueStartMeters=distant["sightLine"]["startMeters"],
             fullWidthPx=full,depthWidthPx=width,legacyGate=legacy["gate"]["sightLine"])
    return proof


def schedule(c,state):
    p=pin(c,state,sequence(),subjects=[*STACK,"island"],measures=["visibility","meshClearance"])
    rows=c("sequence.sample",**state,sequence=sequence(),width=W,height=H,range=[0,11],
           subjects=[*STACK,"island"],measures=["composition","meshClearance"])
    sample=rows.get("rows") or c("artifact.read",id=rows["artifact"])["data"]["rows"]
    data=[]
    for r in sample:
        i=r["frame"]
        v=r["views"][0]
        cam=v["camera"]
        row=c("film.schedule",plan=p["id"],frame=i)["rows"][0]
        planes=[cam["nearMeters"],cam["farMeters"]]
        assert planes==row["camera"]["filmClip"]
        near=v["clearance"]["nearPlane"]
        assert near["meters"]==planes[0]
        clipped={s["id"]:s.get("depthClip") for s in v["subjects"]}
        by_id={s["id"]:s for s in v["subjects"]}
        if i in range(4):
            subject=by_id[STACK[i]]
            assert subject["sightLine"]["status"]=="clear"
            if i:
                assert subject["physicalSightLine"]["blocker"]=="cap"
                assert by_id[STACK[i-1]]["sightLine"]["status"]=="beforeNear"
        if i==4:
            assert by_id["wall"]["sightLine"]["status"]=="beyondFar"
        if i==5:
            assert by_id["gate"]["sightLine"]["status"]=="clear"
        data.append(dict(frame=i,planes=planes,depthClip=clipped,
                         nearBlockers=near["blockers"],focusOutside=cam["focusOutsideClip"]))
    assert data[0]["depthClip"]["cap"]=="inside"
    assert data[1]["depthClip"]["cap"]=="beforeNear"
    assert data[2]["depthClip"]["gate"]=="beforeNear"
    assert data[3]["depthClip"]["dial"]=="beforeNear"
    assert data[4]["depthClip"]["wall"]=="beyondFar" and data[4]["focusOutside"]
    assert "gate" in data[5]["nearBlockers"] and data[5]["depthClip"]["gate"]=="near"
    assert data[6]["depthClip"]["island"]=="inside"
    assert data[7]["depthClip"]["island"]=="beyondFar"
    return p,data


def actual(c,out,p,details):
    folder = deliver(c,out,p)
    tags=json.loads((folder/"ids.json").read_text())["objects"]
    center = H//2*W+W//2
    table=[("cap",.036),("gate",.71),("dial",2.95),("wall",9.9),("background",0),
           (None,None),("island",563.5),("background",0),("terrain",4),("terrain",4),("background",0)]
    for i,(name,z) in enumerate(table):
        info = json.loads((folder/f"frames/{i:06}.json").read_text())
        ids = plane(folder,i,"objectId")["ID"]
        tag = tags[str(ids[center])]
        depth = plane(folder,i,"depth")["Z"][center]
        vel = plane(folder,i,"motion")
        motion = math.hypot(vel["X"][center],vel["Y"][center])
        mist = plane(folder,i,"atmosphere")
        color = plane(folder,i,"beauty")
        visibility = {s["id"]:s["visibility"] for s in info["sample"]["views"][0]["subjects"]}
        row=details[i]
        row.update(center=tag,depth=depth,motion=motion,sha=digest(folder/f"png/{i:06}.png"),
                   light=[color[k][center] for k in "RGB"],fog=[mist[k][center] for k in "RGB"])
        if name is not None:
            assert tag==name and abs(depth-z)<max(.0001,.0012*z), row
            assert motion<.001, row
        if name in visibility:
            mask = visibility[name]
            assert mask["status"]=="visible" and mask["visiblePixels"]==ids.count(ids[center]), (i,name,mask)
            row["visiblePixels"] = mask["visiblePixels"]
        for key,value in row["depthClip"].items():
            if value in ("beforeNear","beyondFar"):
                mask=visibility[key]
                assert mask["isolatedPixels"]==0 and mask["visibleFraction"] is None,mask
    assert math.dist(details[8]["light"],details[9]["light"])>.01
    assert math.dist(details[8]["fog"],details[9]["fog"])<.0001
    assert min(details[6]["fog"])>0
    return dict(manifest=digest(folder/"manifest.json"),frames=details)


def plugin_probe(c, out, state):
    stable=[0,1,2,3,4,6,7,8,9,10]
    p=pin(c,state,sequence(),frames=stable,passes=[])
    folder=deliver(c,out,p)
    centers=[.036,.71,2.95,9.9,7,None,563.5,520,4,4,1.5]
    result=[]
    for i in stable:
        source=c("film.schedule",plan=p["id"],frame=i)["rows"][0]["camera"]
        n,f=source["filmClip"]
        expected=centers[i]
        hit=2 if i==8 else expected
        color=plane(folder,i,"beauty")
        k=H//2*W+W//2
        axial,radial,device=[color[ch][k-1] for ch in "RGB"]
        near,far,dot=[color[ch][k] for ch in "RGB"]
        entry=dict(frame=i,range=[n,f],plugin=[near,far],expectedAxial=expected,
                   expectedRadial=hit,axial=axial,radial=radial,device=device,rayDot=dot)
        assert abs(near-n)<.001*n and abs(far-f)<.002*f,entry
        assert abs(axial-expected)<.002*expected,entry
        assert abs(radial-hit)<.002*hit,entry
        z=f/(f-n)*(1-n/expected)
        assert abs(device-z)<.001 and dot>.998,entry
        result.append(entry)
    return dict(build=state["build"],plan=p["id"],frames=result,manifest=digest(folder/"manifest.json"))



def depth_stability(c, out, clean):
    # Fitting a tighter depth range must not change the physical distances
    # used by contact shading, fog or screen-space water reflections.
    comp = ([0,2,0],[0,2,-5])
    sea = ([-10,2,0],[-10,-2,0])
    seq = dict(HEAD,shots=[
        shot("room1",0,*comp,near=.08,far=130),
        shot("room2",1,*comp,near=.52,far=130),
        shot("sea1",2,*sea,near=.08,far=130),
        shot("sea2",3,*sea,near=1.25,far=130),
    ])
    p = pin(c,clean,seq,passes=["depth","objectId","atmosphere"])
    home = deliver(c,out,p)
    results = []
    for i,label in [(0,"contact"),(2,"water")]:
        ids = [plane(home,j,"objectId")["ID"] for j in (i,i+1)]
        dep = [plane(home,j,"depth")["Z"] for j in (i,i+1)]
        assert ids[0]==ids[1] and dep[0]==dep[1],label
        error = {}
        for name in ("beauty","atmosphere"):
            a,b = [plane(home,j,name) for j in (i,i+1)]
            # Exclude the distant sky and horizon. Inspect a 160x120 region.
            pixels = [y*W+x for y in range(20,H-20) for x in range(48,W-48)]
            diff = [abs(a[k][j]-b[k][j]) for k in "RGB" for j in pixels]
            error[name] = dict(rmse=math.sqrt(sum(x*x for x in diff)/len(diff)),peak=max(diff))
        assert error["atmosphere"]["rmse"]<1e-5 and error["beauty"]["rmse"]<.0025, (label,error)
        results.append(dict(kind=label, error=error))
    return dict(plan=p["id"],pairs=results)


def run(args):
    out = args.out.resolve()
    out.mkdir(exist_ok=True,parents=True)
    assert (out/"game").resolve().is_relative_to(out) and not out.is_relative_to(root/"examples")
    c = Client(args.engine.resolve(),out/"state")
    game = create(c,out)
    if args.prepare:
        print(game)
        return
    old = baseline(c,out,game["clean"],not args.headless)
    path = out/"baseline.json"
    if args.baseline_only:
        path.write_text(json.dumps(dict(engine=digest(c.binary),legacy=old),indent=2))
        print("Pinned",path)
        return
    report = dict(engine=digest(c.binary),legacy=old,build=game["clean"]["build"])
    if path.exists():
        original = json.loads(path.read_text())
        for k in ("build","take","schedules"):
            assert old[k] == original["legacy"][k]
        report["reference"] = original["engine"]
        if not args.headless and "frames" in original["legacy"]:
            report["legacyComparison"]=compare_legacy(c,original["legacy"],old)
            report["legacyEqualFrames"] = [
                {k:row[k]==prior[k] for k in row}
                for row,prior in zip(old["frames"],original["legacy"]["frames"])
            ]
    report["contracts"]=contracts(c,game["clean"],args.legacy_player)
    report["sightChecks"]=sight_checks(c,game["clean"])
    output=out/("headless.json" if args.headless else "clipping.json")
    master,details=schedule(c,game["clean"])
    report.update(plan=master["id"],take=master["take"],frames=details)
    output.write_text(json.dumps(report,indent=2)+"\n")
    if not args.headless:
        report.update(actual(c,out,master,details))
        output.write_text(json.dumps(report,indent=2)+"\n")
        report["plugin"]=plugin_probe(c,out,game["plugin"])
        output.write_text(json.dumps(report,indent=2)+"\n")
        report["depthStability"]=depth_stability(c,out,game["clean"])
    output.write_text(json.dumps(report,indent=2)+"\n")
    print("Passed",output)


if __name__=="__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--engine",required=True,type=Path)
    cli.add_argument("--out",required=True,type=Path)
    cli.add_argument("--baseline-only",action="store_true")
    cli.add_argument("--headless",action="store_true")
    cli.add_argument("--prepare",action="store_true")
    cli.add_argument("--legacy-player",type=Path)
    run(cli.parse_args())
