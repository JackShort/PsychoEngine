"""Measure shot lighting in the engine's own scene-linear passes and integer masks."""
import argparse
import copy
import json
import math
import os
from pathlib import Path
import statistics
from tempfile import TemporaryDirectory

from film_deformation import read_exr
from gpu_fixture import Client, await_build, digest, key, root


def author(c,project):
    c("project.create",path=str(project),template="blank",requestKey=key())
    opened=c("session.open",project=str(project),requestKey=key())
    c.session=opened["session"]
    ops=[
        dict(op="game.set",field="play",value=dict(state={})),
        dict(op="script.set",id="game",source="""
function step(f) {
  return {actors:{hero:{translation:[4+f.tick*.027,1.55,4]}},
    camera:{eye:[4,1.55,9.6],target:[4,1.55,4],fov:44}}
}
return {step}"""),
        dict(op="terrain.configure",value=dict(form="flat",water="dry")),
    ]
    def place(name,point,**components):
        ops.append(dict(op="create",id=name,at=point,components=components))
    def box(size):
        return dict(kind="box",size=size,color="#969082",bevel=.07)
    place("hero",[4,1.55,4],Driver={},Visual=dict(kind="sphere",color="#756759",
                                                  size=[1.95]*3,segments=40))
    place("card",[4,1.9,2],Visual=box([8,4,.3]))
    place("west",[-80,1.55,4],Visual=box([1.95,1.95,.6]))
    place("east",[80,1.55,4],Visual=box([1.95,1.95,.6]))
    place("practical",[2.34,2.02,5.2],Light=dict(color="#ffa971",lumens=330,radius=5,shadow="map"))
    # One light cluster cell filled to its limit of 32 lamps, far from the subject.
    for i in range(32):
        place(f"source{i}",[36,1.1+.025*i,4],Light=dict(color="#ffdba3",lumens=3,radius=1))
    revision=c("scene.patch",base=opened["revision"],ops=ops,requestKey=key())["revision"]
    job=await_build(c,c("build.create",revision=revision,requestKey=key()),600)
    assert job["state"]=="succeeded",job
    build=job["result"]["build"]
    assert c("build.verify",build=build)["verified"]>0
    return dict(build=build,revision=revision)


def curve(*items):
    return dict(keys=[dict(frame=f,value=v) for f,v in items])


def chambers():
    lamps=dict(
        key=dict(follow="hero",lookAt="hero",local=True,tracks=dict(
            position=[1.7,.5,1.6],linearRgb=curve((0,[.5,.7,1]),(3,[1,.76,.42])),
            inner=16,outer=32,lumens=curve((0,0),(3,260)),radius=4)),
        rim=dict(cameraRelative=True,color="#79bdff",tracks=dict(position=[-2,1.2,6.1],lumens=220,radius=4)),
        fade=dict(source="practical",tracks=dict(dimmer=curve((0,1),(3,0)))))
    shots=[dict(id="hero",range=[0,4],startTick=2,camera="game",lights=lamps)]
    for i,x in enumerate([-80,80]):
        shots.append(dict(id="outlier"+str(i),range=[4+i,5+i],startTick=2,speed=0,muteEvents=True,
            tracks={"eye":[x,1.55,9.6],"target":[x,1.55,4],"focalMm":27},
            lights={"edge":dict(tracks={"position":[x,1.55,5.5],"radius":2,"lumens":340})}))
    return dict(version=1,title="Practical lights",aspect=[8,5],fps=[24,1],shutter=210,shots=shots)


def baseline(seq):
    seq=copy.deepcopy(seq)
    for shot in seq["shots"]:
        shot.pop("lights",None)
    return seq
def journey(scale):
    def shot(i,name,tick):
        lit=dict(
            glint=dict(follow="face",lookAt="face",color="#ffe2bf",tracks=dict(
                position=[1.25,.54,1.55],target=[.03,-.46,.04],lumens=62*scale,radius=3.8,
                inner=17,outer=32)),
            edge=dict(follow="face",lookAt="face",color="#8ccfff",tracks=dict(
                position=[-1.6,.95,-.68],target=[-.06,-.38,0],lumens=165*scale,radius=3.8,
                inner=16,outer=29)))
        return dict(id=name,camera="game",range=[i,i+1],startTick=tick,focusOn="face",lights=lit)
    return dict(version=1,title="Character keys",fps=[24,1],shutter=180,aspect=[16,9],
        bindings=dict(face=dict(entity="witch",rig=dict(node="head"))),
        shots=[shot(0,"door",297),shot(1,"summit",302),shot(2,"beacon",402)])


def reject(c,stage,lamps):
    seq=dict(chambers(),shots=[dict(id="error",range=[0,1],startTick=2,camera="game",lights=lamps)])
    try:
        c("sequence.validate",**stage,sequence=seq)
    except RuntimeError as e:
        text=str(e).lower()
        assert any(s in text for s in ("light","fixture","dimmer","source","binding")),e
        return True
    raise AssertionError("invalid lighting was accepted")


def negatives(c,stage):
    track=dict(position=[2,3,4],lumens=440)
    invalid=[
      dict(source="absent",tracks=dict(dimmer=0)),
      dict(source="practical",tracks=dict(dimmer=-.1)),
      dict(source="practical",tracks=dict(lumens=3)),
      dict(cameraRelative=True,follow="hero",tracks=track),
      dict(color="#bad",tracks=track),
      dict(color="#fff333",tracks=dict(**track,linearRgb=[1,1,1])),
      dict(tracks=dict(**track,target=[2,3,4])),
      dict(tracks=dict(**track,target=[0,0,0],inner=42,outer=36)),
      dict(tracks=dict(**track,linearRgb=[1,1,1.1])),
      dict(tracks=dict(**track,scattering=4.1)),
      dict(tracks=dict(position=[0,0,0])),
      dict(tracks=dict(**track,radius=0)),
      dict(tracks=dict(**track,bad=1)),
      dict(tracks=dict(position=2,lumens=1)),
      dict(local=True,tracks=track),
    ]
    dim=dict(source="practical",tracks=dict(dimmer=.5))
    cases=[dict(test=v) for v in invalid]+[dict(a=dim,b=dim),
           {f"cue{i}":dict(tracks=track) for i in range(9)}]
    return sum(reject(c,stage,item) for item in cases)


def sample_rows(c,stage,seq,settings):
    request={**stage, "sequence":seq,"range":[0,seq["shots"][-1]["range"][1]],
             "subjects":settings["subjects"],"width":settings["width"],"height":settings["height"]}
    result=c("sequence.sample",**request)
    return result.get("rows") or c("artifact.read",id=result["artifact"])["data"]["rows"]


def confirm_poses(c,stage,seq,settings,game):
    views=[row["views"][0] for row in sample_rows(c,stage,seq,settings)]
    records=[]
    for index,row in enumerate(views):
        camera=row["camera"]
        source=seq["shots"][index if game else max(0,index-3)]
        lights=camera["lighting"]["filmLights"]
        assert {lamp["id"] for lamp in lights}==set(source["lights"])
        if not game and index>=4:
            continue
        actor=row["subjects"][0]
        origin=actor["worldAnchor"]
        for lamp in lights:
            src=source["lights"][lamp["id"]]
            tracks=src["tracks"]
            if lamp["mode"]=="dim":
                assert abs(lamp["dimmer"]-(1-index/3))<1e-7
                continue
            base=origin if src.get("follow") else camera["eye"]
            delta=tracks["position"][:]
            if src.get("cameraRelative"):
                delta[2]*=-1
            point=[a+b for a,b in zip(base,delta)]
            assert math.dist(point,lamp["position"])<1e-5
            if "lookAt" in src:
                to=[a+b-x for a,b,x in zip(origin,tracks.get("target",[0,0,0]),point)]
                length=math.hypot(*to)
                assert math.dist([v/length for v in to],lamp["spot"]["direction"])<1e-6
                if not game:
                    assert abs(lamp["lumens"]-index*260/3)<1e-6
                    assert abs(lamp["linearRgb"][0]-(.5+index/6))<1e-6
        records.append(dict(frame=index,tick=camera["tick"],position=origin,cues=lights))
    return records

def pin(c,stage,seq,settings):
    return c("film.plan",**stage,sequence=seq,**settings,requestKey=key())


def temporal_contract(c,stage):
    # Both views use the same local ID in the dissolve, but independent rigs.
    # A tilted camera turns local +X into world +Y. A yawed actor turns +X
    # into world -Z. A finite lens changes the eye for each spatial sample.
    q=math.sqrt(.5)
    roll=dict(eye=[4,1.5,9],target=[4,1.5,4],roll=math.pi/2,focusMeters=3,aperture=1)
    actor=dict(tracks=dict(translation=[6,1,3],rotation=[0,q,0,q]))
    cue=dict(cameraRelative=True,tracks=dict(position=[1,.5,2],radius=7,lumens=25))
    lamp=dict(local=True,follow="hero",tracks=dict(position=[1,0,0],radius=3,lumens=80))
    seq=dict(version=1,fps=[24,1],aspect=[8,5],shutter=360,shots=[
        dict(id="eye",range=[0,3],startTick=12,speed=-1,muteEvents=True,
             tracks=roll,lights=dict(key=cue)),
        dict(id="actor",range=[1,4],startTick=4,dissolve=2,speed=0,muteEvents=True,
             camera="game",actors=dict(hero=actor),lights=dict(key=lamp))])
    fmt=dict(width=320,height=200,outputs=["png"],frames=[1],temporal=3,spatial=4,samplingSeed=19)
    plan=pin(c,stage,seq,fmt)
    sample=c("film.schedule",plan=plan["id"],frame=1)
    assert abs(sample["weightSum"]-1)<1e-9
    out={"plan":plan["id"],"schedule":sample["schedule"]}
    for name,expected,weight in [("eye",[3.5,2.5,7],.75),("actor",[6,1,2],.25)]:
        rows=[row for row in sample["rows"] if row["shot"]==name]
        assert len(rows)==12
        assert abs(sum(r["weight"] for r in rows)-weight)<1e-9
        assert len({tuple(row["camera"]["eye"]) for row in rows})>1
        assert len({row["tick"] for row in rows})==(3 if name=="eye" else 1)
        for row in rows:
            [resolved]=row["camera"]["filmLights"]
            assert resolved["id"]=="key" and math.dist(resolved["position"],expected)<1e-6,resolved
        out[name]=dict(samples=len(rows),position=expected,weight=weight)

    # The keys are legal at the frame centers but an outgoing tangent
    # drives the dimmer out of bounds within the open shutter.
    bad=copy.deepcopy(seq)
    bad["shots"][0]["lights"]=dict(flicker=dict(source="practical",tracks={"dimmer":{
        "interpolation":"cubic","keys":[dict(frame=0,value=1,outTangent=3),
                                         dict(frame=1,value=1)]}}))
    try:
        pin(c,stage,bad,dict(fmt,frames=[0]))
    except RuntimeError as e:
        assert "dimmer" in str(e) or "flicker" in str(e),e
        out["rejectedShutterOvershoot"]=True
    else:
        raise AssertionError("accepted a dimmer above one at a shutter sample")
    return out


def deliver(c,project,plan,expect_failure=False):
    home=project/plan["root"]
    if not (home/"manifest.json").exists():
        print("Rendering",plan["id"],flush=True)
        job=await_build(c,c("film.render",plan=plan["id"],requestKey=key()),1200)
        if expect_failure:
            assert job["state"]=="failed" and "tile limit" in str(job),job
            assert not (home/"manifest.json").exists()
            return None
        assert job["state"]=="succeeded",str(job)[:1250]
    assert not expect_failure
    assert c("film.verify",plan=plan["id"])["valid"]
    replay=c("film.replay",plan=plan["id"],limit=0)
    assert replay["valid"] and replay["matchesPlan"] and replay["matchesLedger"]
    return home


def plane(home,i,channel,w,h):
    d=home/("exr" if channel=="beauty" else "passes/"+channel)
    return read_exr(d/f"{i:06}.exr",w,h,i,channel,canonical=True)


def gray(home,i,name,w,h,pixels):
    image=plane(home,i,name,w,h)
    return [.2126*image["R"][k]+.7152*image["G"][k]+.0722*image["B"][k] for k in pixels]


def stats(values):
    return dict(mean=statistics.mean(values),median=statistics.median(values),
                p95=statistics.quantiles(values,n=20)[18],
                aboveOne=sum(v>=1 for v in values)/len(values))


def same_exposure(c,old,new,i,receipt):
    schedules=[c("film.schedule",plan=plan["id"],frame=i) for plan in (old,new)]
    assert all(row["matchesReceipt"] for row in schedules)
    a,b=[row["rows"] for row in schedules]
    assert len(a)==len(b)
    sequence=[]
    for raw,edited in zip(a,b):
        cues=edited["camera"].pop("filmLights")
        assert raw==edited,"light controls changed camera, jitter, or replay state"
        sequence.append(cues)
    actual=receipt["reports"]["beauty"]["lastSampleLights"]
    assert actual["tick"]==b[-1]["tick"] and actual["shot"]==b[-1]["shot"]
    for entry in sequence[-1]:
        if entry["mode"]=="dim":
            [light]=[s for s in actual["sources"] if s["id"]==entry["source"]]
            # The test scene practical is a 330-lumen point source.
            assert abs(light["intensity"]-entry["dimmer"]*330*.0159)<1e-5
        else:
            [light]=[s for s in actual["sources"] if s.get("filmLight")==entry["id"]]
            assert math.dist(light["position"],entry["position"])<1e-5
            assert math.dist(light["linearRgb"],entry["linearRgb"])<1e-6
            assert abs(light["radius"]-entry["radius"])<1e-6
            spot=entry.get("spot")
            if spot:
                assert light["kind"]=="spot"
                assert math.dist(light["direction"],spot["direction"])<1e-6
            else:
                assert light["kind"]=="point"
    return dict(samples=len(a),matched=True,schedules=[s["schedule"] for s in schedules])


def compare(c,old,new,project,settings,game):
    assert old["plan"]!=new["plan"]
    for k in ("build","take","stateHash","eventHash","samplingSeed","frames"):
        assert old[k]==new[k],k
    before,after=[deliver(c,project,plan) for plan in (old,new)]
    w,h=settings["width"],settings["height"]
    comparisons=[]
    for i in range(old["frames"]):
        def row(folder):
            return json.loads((folder/f"frames/{i:06}.json").read_text())
        a,b=row(before),row(after)
        optical=[]
        for r in (a,b):
            fields=copy.deepcopy(r["sample"]["views"][0]["camera"])
            fields["lighting"].pop("filmLights",None)
            optical.append(fields)
        assert optical[0]==optical[1]
        ids=plane(before,i,"objectId",w,h)["ID"]
        other=plane(after,i,"objectId",w,h)["ID"]
        assert ids==other
        portion=b["sample"]["views"][0]
        if game or i<4:
            subject=portion["subjects"][0]
            tags=set(subject["tags"])
            label=subject["id"]
        else:
            label=["west","east"][i-4]
            mapping=json.loads((after/"ids.json").read_text())["objects"]
            tags={int(k) for k,v in mapping.items() if v==label}
        pixels=[ix for ix,t in enumerate(ids) if t in tags]
        assert len(pixels)>1100,(i,label,len(pixels))
        record=dict(frame=i,level=optical[0].get("level"),target=label,pixels=len(pixels),idPixelsMatch=True)
        for channel in ("beauty","direct","indirect"):
            prior=gray(before,i,channel,w,h,pixels)
            post=gray(after,i,channel,w,h,pixels)
            record[channel]=dict(before=stats(prior),after=stats(post),
                                 meanChange=statistics.mean(abs(x-y) for x,y in zip(prior,post)))
        report=b["reports"]["beauty"]
        assert report["lighting"]["lightOverflow"]==0
        last=report["lastSampleLights"]
        for rendered in b["reports"].values():
            assert rendered["lastSampleLights"]["shot"]==portion["shot"]
        fixtures=[v["filmLight"] for v in last["sources"] if "filmLight" in v]
        assert fixtures
        record["fixtures"]=fixtures
        record["exposure"]=same_exposure(c,old,new,i,b)
        if not game and i<4:
            [practical]=[v for v in last["sources"] if v["id"]=="practical"]
            # The practical, the 32 lamps of the full cell and two fixtures.
            assert len(last["sources"])==35
            record["practical"]=practical["intensity"]
            maps=last["shadows"]
            expected=6 if practical["intensity"]>0 else 0
            assert maps["requests"]==expected
            assert bool(maps["assignments"])==bool(expected)
            assert all(v["source"]=="practical" and v["index"]==practical["index"]
                       for v in maps["assignments"])
            record["shadowFaces"]=dict(requests=expected,assigned=len(maps["assignments"]))
        record["beforePng"]=digest(before/f"png/{i:06}.png")
        record["afterPng"]=digest(after/f"png/{i:06}.png")
        assert record["beforePng"]!=record["afterPng"]
        print("Measured",i,label,len(pixels),record["beauty"],flush=True)
        comparisons.append(record)
    return dict(before=digest(before/"manifest.json"),after=digest(after/"manifest.json"),frames=comparisons)

def overlap(c,project,stage):
    def shot(index,x,dim=False):
        lamps=dict(key=dict(tracks=dict(position=[x,1.4,4],lumens=120,radius=1)))
        if dim:
            lamps["vacate"]=dict(source="source7",tracks=dict(dimmer=0))
        return dict(id=f"test{index}",camera="game",range=[index,index+1],startTick=3,
                    speed=0,muteEvents=True,lights=lamps)
    seq=dict(version=1,aspect=[8,5],fps=[24,1],shots=[shot(0,39.5),shot(1,36,True)])
    fmt=dict(width=240,height=150,preset="preview",outputs=["png"],passes=[],temporal=2,spatial=1,warmup=0)
    plan=pin(c,stage,seq,fmt)
    home=deliver(c,project,plan)
    def lights(i):
        return json.loads((home/f"frames/{i:06}.json").read_text())["reports"]["beauty"]["lighting"]
    partial,ok=lights(0),lights(1)
    assert partial["lightOverflow"]==1 and partial["partialLightSlots"]==[33],partial
    assert not partial["omittedLightSlots"]
    assert partial["partialFixtureWarnings"]==[dict(firstSample=0,shot="test0",light="key",count=2)]
    assert ok["lightOverflow"]==0 and not ok.get("partialFixtureWarnings")
    overflow="/reports/beauty/lighting/lightOverflow"
    warning="/reports/beauty/lighting/partialFixtureWarnings/0/count"
    check=c("film.metrics",plan=plan["id"],fields=[overflow,warning],limit=2,
            test=dict(field=warning,op="gt",value=0))
    assert check["matches"]==dict(count=1,ranges=[[0,1]],more=False)
    assert [r["values"][warning] for r in check["rows"]]==[2,None]
    assert [r["values"][overflow] for r in check["rows"]]==[1,0]
    blocked=pin(c,stage,dict(seq,shots=[shot(0,36)]),fmt)
    deliver(c,project,blocked,expect_failure=True)
    return dict(plan=plan["id"],partial=partial["partialFixtureWarnings"],priorityMaintained=True,
                releasedByDimmer=True,refusedOmission=True,warningRanges=check["matches"]["ranges"])


def verify(out,engine,headless,game,scale):
    out.mkdir(parents=True,exist_ok=True)
    c=Client(engine.resolve(),out/"state")
    project=(out/"project").resolve()
    assert project.is_relative_to(out) and not project.is_relative_to(root/"examples")
    report=dict(engineSha256=digest(engine))
    if game:
        opened=c("session.open",project=str(project),requestKey=key())
        c.session=opened["session"]
        source=dict(build=game,take="ascent")
        seq=journey(scale)
        settings=dict(width=640,height=360,subjects=["face"])
    else:
        setup=out/"setup.json"
        if not setup.is_file():
            setup.write_text(json.dumps(dict(source=author(c,project),session=c.session)))
        data=json.loads(setup.read_text())
        c.session=data["session"]
        source=dict(build=data["source"]["build"],revision=data["source"]["revision"])
        seq=chambers()
        settings=dict(width=320,height=200,subjects=["hero"])
        report["refusals"]=negatives(c,source)
        report["temporal"]=temporal_contract(c,source)
    settings.update(preset="review",temporal=3,spatial=1,warmup=5,rays=64,samplingSeed=194,
                    outputs=["png","exr"],passes=["objectId","direct","indirect"])
    report["anchors"]=confirm_poses(c,source,seq,settings,game)
    old,new=[pin(c,source,v,settings) for v in (baseline(seq),seq)]
    report.update(build=source["build"],take=new["take"],replay=new["stateHash"],
                  base=old["id"],directed=new["id"],samplingSeed=new["samplingSeed"])
    params=json.loads((project/new["root"]/"plan.json").read_text())
    report["renderer"]=params["renderer"]["sha256"]
    print("Paired",old["id"],new["id"],flush=True)
    if not game:
        recipe=root/"examples/programs/cinema-lighting.psy"
        params=dict(**source,sequence=baseline(seq),settings=settings,shot="hero",subject="hero")
        proof=c("script.run",source=recipe.read_text(),input=params,requestKey=key())["result"]
        assert proof["take"]==old["take"] and proof["stateHash"]==old["stateHash"]
        assert [r["fixture"]["lumens"] for r in proof["endpoints"]]==[42,86],proof
        report["psychoscript"]=proof
    file=out/(f"lights-{scale:g}.json" if game else "lights.json")
    file.write_text(json.dumps(report,indent=2)+"\n")
    if not headless:
        report["comparison"]=compare(c,old,new,project,settings,game)
        file.write_text(json.dumps(report,indent=2)+"\n")
        frames=report["comparison"]["frames"]
        assert max(v["indirect"]["meanChange"] for v in frames)>.00001
        if game:
            for i in (1,2):
                beauty=frames[i]["beauty"]
                assert beauty["after"]["median"]>beauty["before"]["median"]*1.10
        else:
            assert all(v["direct"]["meanChange"]>.0001 for v in frames)
            east,west=[v["direct"]["meanChange"] for v in frames[-2:]]
            assert abs(east-west)<.015*max(east,west)
            intensity=[v["practical"] for v in frames[:4]]
            assert all(a>b for a,b in zip(intensity,intensity[1:]))
            assert intensity[-1]==0.
            report["overlap"]=overlap(c,project,source)
    file.write_text(json.dumps(report,indent=2)+"\n")
    print("Passed",file,flush=True)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--engine",type=Path,default=root/"target/release/engine")
    cli.add_argument("--out",type=Path)
    cli.add_argument("--headless",action="store_true")
    cli.add_argument("--witchlight",help="Witchlight build from a private project at OUT/project")
    cli.add_argument("--scale",type=float,default=1.)
    a=cli.parse_args()
    if a.out:
        verify(a.out.resolve(),a.engine,a.headless,a.witchlight,a.scale)
    else:
        assert not a.witchlight
        with TemporaryDirectory() as temp:
            verify(Path(temp),a.engine,a.headless,None,a.scale)

