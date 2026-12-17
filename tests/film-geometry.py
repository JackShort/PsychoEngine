"""Sealed mesh and signed-time motion proof using only public operations."""
import argparse
import json
import math
from pathlib import Path
from tempfile import TemporaryDirectory

from film_deformation import read_exr
from gpu_fixture import Client, await_build, digest, key, root

W, H, F = 320, 180, 240
SCREEN = dict(width=W,height=H)


def portal():
    # The four rectangles share one indexed part. Its bounds cover the opening.
    positions, indices = [], []
    def rect(x0,y0,x1,y1):
        k = len(positions)
        positions.extend([[x0, y0, 0], [x1, y0, 0], [x1, y1, 0], [x0, y1, 0]])
        indices.extend(k+j for j in (0,1,2,0,2,3))
    rect(-1, -1, -.3125, 1)
    rect(.3125, -1, 1, 1)
    rect(-.3125, .5, .3125, 1)
    rect(-.3125, -1, .3125, -.5)
    panel = dict(kind="mesh", positions=positions, indices=indices, size=[2,1,1], color="#5683aa")
    return dict(kind="group", scale=[1,1.5,1], parts=[panel])


def author(c, out):
    game = out/"project"
    c("project.create",path=str(game),template="blank",requestKey=key())
    opened = c("session.open",project=str(game),requestKey=key())
    c.session = opened["session"]
    ops = [
        dict(op="game.set",field="play",value=dict(state={"ticks":0})),
        dict(op="terrain.configure",value=dict(form="flat", water="dry")),
        dict(op="script.set",id="game",source="""
function step(f){
  return {state:{ticks:f.tick},actors:{panel:{translation:[6.2+f.tick*.045,1.25,0]}}}
}
return {step}"""),
        dict(op="create",id="gate",at=[0,2,0],components={"Visual":portal()}),
        dict(op="create",id="goal",at=[0,2,-2.4],components={
             "Visual":dict(kind="sphere",size=[.34,.34,.34],color="#ffa137",emission=1.4)}),
        dict(op="create",id="echo",at=[-6,2,0],components={"Visual":portal()}),
        dict(op="create",id="arch",at=[30,0,0],components={"Prop":dict(kind="arch")}),
        dict(op="create",id="panel",at=[6.2,1.25,0],components={
             "Driver":{}, "Visual":dict(kind="box",size=[.75,.65,.3],color="#de7d34")}),
    ]
    revision = c("scene.patch",base=opened["revision"],ops=ops,requestKey=key())["revision"]
    job = await_build(c, c("build.create",revision=revision,requestKey=key()))
    assert job["state"]=="succeeded",job
    build = job["result"]["build"]
    assert c("build.verify",build=build)["verified"]>0
    app = next((game/".engine"/"builds"/build).rglob("world.json")).parent
    return dict(build=build,revision=revision,playerSha256=digest(app/"player_bg.wasm"))


def track(*samples):
    return dict(keys=[dict(frame=i,value=v) for i,v in samples])


def approach():
    def cross(name,start,stop,x,y=2):
        eye = track((start,[x,y,1.07]),(stop-1,[x,y,-.93]))
        target = [x,y,-2.4]
        if name=="through":
            eye=track((0,[x,y,3.07]),(1,[x,y,.07]),(2,[x,y,-.93]))
        if name=="surface":
            target=track((3,[0,y,-2.4]),(4,target))
        return dict(id=name,range=[start,stop],tracks=dict(eye=eye,target=target,focalMm=26))
    return dict(version=1, aspect=[16,9],fps=[60,1], shutter=0,
                bindings=dict(beacon=dict(entity="goal",socket="center")),
                shots=[cross("through",0,3,0),cross("surface",3,6,1.25),cross("corner",6,8,.555),
                       cross("margin",8,10,.48),cross("instance",10,12,-6),
                       cross("archway",12,14,30,2)])

def survey(c, source):
    params = dict(build=source["build"], revision=source["revision"], sequence=approach(), subjects=["beacon"], radius=.12, **SCREEN)
    def rows(mode):
        reply = c("sequence.sample", **params, measures=[mode], range=[0,14])
        data = reply.get("rows") or c("artifact.read",id=reply["artifact"])["data"]["rows"]
        return [r["views"][0] for r in data]
    proxy = rows("clearance")
    fine = rows("meshClearance")
    clearance = [v["clearance"] for v in fine]
    sight = [v["subjects"][0]["sightLine"] for v in fine]
    assert proxy[1]["clearance"]["collision"]
    assert proxy[1]["subjects"][0]["sightLine"]["status"]=="blocked"
    for i in (0,1,2,8,9,10,11,12,13):
        assert not clearance[i]["collision"] and not clearance[i]["nearPlane"]["penetrating"], clearance[i]
    assert sight[0]["status"]==sight[1]["status"]=="clear",sight
    assert sight[3]["blocker"]=="gate" and sight[3]["source"]=="triangles"
    assert math.dist(sight[3]["firstHit"],[1.25*2.4/(1.07+2.4),2,0])<1e-6
    assert clearance[4]["nearPlane"]["blockers"]==["gate"]
    assert clearance[4]["blockerSource"]=="triangles"
    assert clearance[4]["blocker"]==clearance[7]["blocker"]=="gate"
    assert abs(clearance[4]["contact"]["frame"]-3.95)<1e-7
    expected = 6+(1.07-math.sqrt(.12**2-.07**2))/2
    assert abs(clearance[7]["contact"]["frame"]-expected)<1e-7
    assert abs(clearance[7]["minimumMeters"]+.05)<1e-7
    assert abs(clearance[1]["minimumMeters"]-(math.hypot(.625,.07)-.12))<1e-6
    assert abs(clearance[9]["minimumMeters"]-.025)<1e-7
    mesh = clearance[0]["mesh"]
    assert mesh["entities"]>=4 and mesh["placedTriangles"]>=mesh["uniqueTriangles"]+8,mesh
    assert mesh["fallbackCounts"].get("driven")==1
    return dict(mesh=mesh, proxyPortalFalsePositive=True, portalClear=sight[1]["status"]=="clear",
                wall=sight[3], impact=clearance[4]["contact"]["frame"], corner=clearance[7]["contact"]["frame"],
                checkedCorner=expected, marginMeters=clearance[9]["minimumMeters"],
                throughArch=not clearance[13]["collision"], testedFrames=len(fine))


def motion():
    def shot(name,start,stop,time,rate):
        return dict(id=name,range=[start,stop],startTick=time,speed=rate,muteEvents=True,tracks=dict(
            eye=[6.2,1.25,4.95],target=[6.2,1.25,0],focalMm=36*F/W))
    held=shot("posed",0,4,7,0)
    held["actors"]={"panel":dict(tracks=dict(translation=track(
        (0,[6.2,1.25,0]),(1,[6.42,1.25,0]),(2,[6.42,1.25,0]),(3,[6.18,1.25,0]))))}
    camera=shot("camera",7,10,12,0)
    camera["tracks"].update(eye=track((7,[6.2,1.25,4.95]),(8,[6.5,1.25,4.95])),
                            target=track((7,[6.2,1.25,0]),(8,[6.5,1.25,0])))
    return dict(version=1, aspect=[16,9],fps=[60,1], shutter=0, shots=[
        held,shot("reverse",4,7,28,-2),camera,shot("forward",10,13,1,1.5)])


def render(c,out,source,sequence,span,passes,**options):
    plan=c("film.plan", build=source["build"], revision=source["revision"], sequence=sequence, range=span,
           outputs=["png","exr"],passes=passes, preset="review", temporal=1,spatial=1,warmup=1,
           requestKey=key(), **SCREEN, **options)
    home = out/"project"/plan["root"]
    print("Rendering",plan["id"],"frames",span,flush=True)
    if not (home/"manifest.json").is_file():
        item=await_build(c,c("film.render",plan=plan["id"],requestKey=key()))
        assert item["state"]=="succeeded",item
    assert c("film.verify",plan=plan["id"])["valid"]
    assert c("film.replay",plan=plan["id"],limit=0)["matchesPlan"]
    return plan["id"],home


def motion_check(c,out,source):
    sequence=motion()
    passes=["motion","objectId","depth"]
    id,home=render(c,out,source,sequence,[0,13],passes)
    # Translation of each visible front face in destination film frames.
    shift = [0,.22,0,-.24,0,-.09,-.09,0,-.3,0,0,.0675,.0675]
    tags=json.loads((home/"ids.json").read_text())["objects"]
    [tag]=[int(k) for k,v in tags.items() if v=="panel"]
    measurements=[]
    for i,meters in enumerate(shift):
        def read(plane):
            return read_exr(home/f"passes/{plane}/{i:06}.exr",W,H,i,plane,canonical=True)
        schedule=c("film.schedule",plan=id,frame=i,channel="motion")
        assert schedule["matchesReceipt"] and (schedule["previous"] is None)==(meters==0.), (i,schedule)
        ids,depth,vel = read("objectId")["ID"],read("depth")["Z"],read("motion")
        pixels=[j for j,v in enumerate(ids) if v==tag and abs(depth[j]-4.8)<.015]
        assert len(pixels)>850,(i,len(pixels))
        expected=meters*F/4.8
        actual=sum(vel["X"][j] for j in pixels)/len(pixels)
        error=max(math.hypot(vel["X"][j]-expected,vel["Y"][j]) for j in pixels)
        assert error<.055,(i,expected,actual,error)
        measurements.append(dict(frame=i,expected=expected,measured=actual,maxError=error,
                                 count=len(pixels),previous=schedule["previous"] is not None))
    single,extract=render(c,out,source,sequence,[5,6],passes)
    path="passes/motion/000005.exr"
    assert read_exr(home/path,W,H,5,"motion",canonical=True)==read_exr(extract/path,W,H,5,"motion",canonical=True)
    assert digest(home/path)==digest(extract/path), "EXR metadata depends on process or selection"
    for product in (home,extract):
        read_exr(product/"exr/000005.exr",W,H,5,"beauty",canonical=True)
    return dict(plan=id,extract=single,extractPixelsMatch=True,frames=measurements,
                extractFileMatches=digest(home/path)==digest(extract/path),canonicalHeaders=True,
                manifestSha256=digest(home/"manifest.json"),motionSha256=digest(home/path))


def aperture_check(c,out,source):
    plan,home=render(c,out,source,approach(),[0,4],["objectId"],subjects=["beacon"],
                     measures=["meshClearance","visibility"],radius=.12)
    [target]=[int(k) for k,v in json.loads((home/"ids.json").read_text())["objects"].items() if v=="goal"]
    counts=[]
    for i in range(4):
        ids=read_exr(home/f"passes/objectId/{i:06}.exr",W,H,i,"objectId")["ID"]
        counts.append(sum(i==target for i in ids))
        row=json.loads((home/f"frames/{i:06}.json").read_text())["sample"]["views"][0]
        assert row["subjects"][0]["sightLine"]["status"]==("blocked" if i==3 else "clear")
    assert min(counts[:3])>30 and counts[3]==0,counts
    return dict(plan=plan,manifestSha256=digest(home/"manifest.json"),visiblePixels=counts)


def verify(out,engine,headless):
    out.mkdir(parents=True,exist_ok=True)
    c=Client(engine.resolve(),out/"state")
    record=out/"setup.json"
    if not record.is_file():
        source=author(c,out)
        record.write_text(json.dumps(dict(source=source,session=c.session)))
    setup=json.loads(record.read_text())
    c.session=setup["session"]
    source=setup["source"]
    result=dict(engineSha256=digest(engine),source=source,geometry=survey(c,source))
    print("Geometry",result["geometry"],flush=True)
    if not headless:
        result["motion"]=motion_check(c,out,source)
        result["aperture"]=aperture_check(c,out,source)
    (out/"report.json").write_text(json.dumps(result,indent=2)+"\n")
    print("Passed",out/"report.json",flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--out",type=Path)
    parser.add_argument("--headless",action="store_true",help="Check analytic geometry without WebGPU")
    args=parser.parse_args()
    if args.out:
        verify(args.out.resolve(),args.engine,args.headless)
    else:
        with TemporaryDirectory() as folder:
            verify(Path(folder),args.engine,args.headless)

