"""Record the native solver once per project, then test solver-free exports and films."""
import argparse
from collections import Counter
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import time

from game import gb, start, stop, world
import asteroid
import bridge
import village
from cache import bake, dependencies, encode, exposure, record, render, sample, timeline, validate
from publish import publish
from solid import Problem
sys.path.append(str(gb.cli().parent/"tests/plugins"))
from film_deformation import read_exr


def scene(p,name):
    if name=="asteroid":
        a,b=asteroid.setup(True,p.call)
        pub=publish(p,a,b["publication"])
        rev=world(p,b,asteroid.GAME,visuals=pub["visuals"],options=dict(eye=[5,5,7],focus=[1.6,3,-1]))
        return a,b,rev,None
    if name=="village":
        slots=dict(limestone=dict(color="#d3c2a4"),keystone=dict(color="#c6a374"),
                   brick=dict(color="#994b32"),clay=dict(color="#a55338"))
        return (*village.scene(p,authored=True),slots)
    return (*bridge.scene(p,authored=True),None)


def shots(name,fps):
    if name=="asteroid":
        close=dict(eye=[1.9,6.08,3.48],target=[1.9,3.23,-1.52],
                   sun=[.24,.76,.58],focalMm=22,exposure=1.25)
        return [
            dict(id="run",startTick=28,frames=fps//4),
            dict(id="split",startTick=57,frames=fps//4),
            dict(id="section",startTick=85,frames=fps//4,tracks=close)
        ]+[dict(id="t"+str(k),frames=1,startTick=k,speed=0,tracks=close if k>=85 else {})
           for k in [32,33,61,62,85,97]]
    # Take the two rates through the same endpoints and then freeze on both
    # sides of each discontinuity. Subject ID, depth and normal must match.
    edits=[dict(id="run",frames=3*fps//2)]
    if name=="bridge":
        edits.extend([dict(id="reverse",startTick=56,frames=fps//4,speed=-1),
                      dict(id="detail",startTick=70,frames=fps//4,speed=.5)])
        keys=[12,50,51,72,73,90]
    else:
        edits.append(dict(id="restore",startTick=285,frames=fps//4))
        keys=[12,13,48,72,293,294]
    return edits+[dict(id="t"+str(k),frames=1,startTick=k,speed=0) for k in keys]


def stale_checks(tape):
    rejected=[]
    for key,value in tape["dependencies"].items():
        replacement=value+1 if isinstance(value,int) else "stale"
        try:
            validate(tape,{key:replacement})
        except Problem as error:
            assert error.diagnostic["code"]=="cache.stale"
            assert error.diagnostic["path"]==key
            rejected.append(key)
        else:
            raise AssertionError("Stale "+key)
    bad={**tape,"end":tape["end"]-1}
    try:
        validate(bad)
    except Problem as error:
        assert error.diagnostic["path"]=="integrity"
        rejected.append("integrity")
    else:
        raise AssertionError("Edited poses accepted")
    return rejected


def schedule_check(cut,delivery):
    # Verify an exposure at a topology boundary via the actual worker graph.
    tape=cut["tape"]
    intro=tape["transitions"][1]["tick"]
    graph=delivery["edit"]
    seq=graph["sequence"]
    frame=math.floor((intro-seq["shots"][0]["startTick"])*seq["fps"][0]/60)
    result=cut["project"].call("film.schedule",plan=delivery["report"]["plan"],
                               frame=frame,channel="beauty",limit=32)
    assert result["matchesReceipt"] and result["total"]==graph["temporal"]
    expected=exposure(tape,seq,frame,graph["temporal"])
    assert len(expected)==len(result["rows"])
    for row,probe in zip(result["rows"],expected):
        assert abs(row["takeTick"]-probe["tick"])<1e-7
        assert abs(row["weight"]-probe["weight"])<1e-6
        assert sorted(probe["poses"])==sorted(tape["frames"][row["tick"]]["poses"])
    return dict(frame=frame,schedule=result["schedule"],samples=[
        dict(tick=v["tick"],active=sorted(v["poses"])) for v in expected])


def color(s):
    # The procedural model cooker converts 8-bit vertex colour to linear
    # values via a square. Albedo is stored as half-float linear RGB.
    return tuple((int(s[i:i+2],16)/255)**2 for i in (1,3,5))


def pixels(image,i):
    return tuple(image[k][i] for k in "RGB")


def inspect(name,cut,delivery):
    """Independently decode signed frame files, never infer pixels from poses."""
    graph=delivery["edit"]
    sequence=graph["sequence"]
    tape=cut["tape"]
    root=delivery["root"]
    receipt=cut["receipt"]
    models=receipt["models"]
    frames=sequence["shots"][-1]["range"][1]
    width,height=graph["width"],graph["height"]
    states=json.loads((root/"states.json").read_text())
    browser=json.loads((cut["folder"]/"browser"/"report.json").read_text())
    assert browser["cache"]==receipt["cache"] and browser["build"]==graph["build"]
    # The worker reconstructs only the prefix required by this edit.
    last=max(s["startTick"]+(s["range"][1]-s["range"][0])*60*max(0,s["speed"])/sequence["fps"][0]
             for s in sequence["shots"])
    required=math.ceil(last)+1
    assert states["tickRate"]==60 and states["digests"]==browser["digests"][:required]
    assert delivery["report"]["replay"]["compared"]==required
    assert delivery["report"]["ledger"]["clipped"]==0
    events=delivery["events"]
    assert events and len({e["id"] for e in events})==len(events)
    expected={e["id"] for e in tape["events"] if e["kind"] in (1,3,4)}
    assert {e["id"] for e in events}==expected,(expected,events)
    ids=json.loads((root/"ids.json").read_text())
    tags={int(k):v for k,v in ids["objects"].items()}
    modelsByTag={id:name for id,name in tags.items() if name in models}
    assert len(modelsByTag)==len(models)
    modelColors={id:[(color(slot["style"]["color"]),slot["inside"])
        for slot in models[n]["slots"]] for id,n in modelsByTag.items()}
    receivers={id for id,n in tags.items() if n in ("east","west","quay","southway")}
    moving={id for id,n in tags.items() if n in tape["ids"]}
    records=[]
    held={}
    shades={}
    interior=lit=0
    observed=set()
    maxMotion=0.
    fps=sequence["fps"][0]
    counts=Counter()
    for frame in range(frames):
        row=json.loads((root/f"frames/{frame:06}.json").read_text())
        view=row["sample"]["views"][0]
        camera=view["camera"]
        tick=camera["tick"]
        shot=next(s for s in sequence["shots"] if s["id"]==view["shot"])
        center=shot["startTick"]+(frame-shot["range"][0]+.5)*60*shot["speed"]/fps
        assert abs(camera["takeTick"]-center)<1e-6
        assert tick==math.ceil(center) and abs(camera["alpha"]-(1+center-tick))<1e-6
        assert row["reports"]["beauty"]["samples"]==graph["temporal"]
        assert row["reports"]["direct"]["samples"]==graph["temporal"]
        poses=tape["frames"][tick]["poses"]
        def channel(key):
            path=("exr" if key=="beauty" else "passes/"+key)+f"/{frame:06}.exr"
            assert gb.sha((root/path).read_bytes())==row["files"][path]["sha256"]
            counts[key]+=1
            return read_exr(root/path,width,height,frame,key)
        objects=channel("objectId")["ID"]
        pixelCounts=Counter(objects)
        sent={tags[k] for k in pixelCounts if k in moving}
        assert sent<=set(poses),(frame,tick,sent,set(poses))
        assert sent.intersection(models),(frame,tick)
        observed.update(sent)
        item=dict(frame=frame,shot=shot["id"],tick=tick,source=center,visible=sorted(sent),
                  pixels={tags[k]:v for k,v in pixelCounts.items() if k in moving})
        records.append(item)
        freeze=shot["speed"]==0
        cutFrame=frame==shot["range"][0]
        audit=freeze or cutFrame or name=="asteroid" or frame%max(1,fps//8)==0
        if not audit:
            continue
        owners=[i for i,tag in enumerate(objects) if tag in modelsByTag]
        depth=channel("depth")["Z"]
        material=channel("materialId")["ID"]
        normal=channel("normal")
        motion=channel("motion")
        direct=channel("direct")
        albedo=channel("albedo")
        assert all(0<depth[i] and ids["materials"][str(material[i])]=="untextured model" for i in owners)
        item.update(front=min(depth[i] for i in owners),back=max(depth[i] for i in owners))
        # Measure the visible source slots directly. All untextured source
        # materials share the renderer's ID 193, so that ID alone proves little.
        inside=[]
        for i in owners:
            rgb=pixels(albedo,i)
            err,section=min((math.dist(rgb,c),inside) for c,inside in modelColors[objects[i]])
            assert err<.008,(frame,tags[objects[i]],rgb,err)
            if section:
                inside.append(i)
        if inside:
            beauty=channel("beauty")
            litCount=sum(max(pixels(beauty,i))>.01 and max(pixels(direct,i))>.0001 for i in inside)
            interior+=len(inside)
            lit+=litCount
            item.update(interior=len(inside),lit=litCount)
        # Guard against spurious motion from a retired pose and ensure that
        # stationary witness surfaces keep registering stable velocities.
        flow=[math.hypot(motion["X"][i],motion["Y"][i])
              for i,id in enumerate(objects) if id in moving]
        item["maxMotion"]=max(flow)
        if cutFrame:
            assert item["maxMotion"]<.06,(frame,item)
        else:
            maxMotion=max(maxMotion,item["maxMotion"])
        if freeze:
            k=str(tick)
            held[k]=[digest_plane(x) for x in (objects,material,depth,*normal.values())]
            if name=="asteroid":
                held[k].extend(digest_plane(albedo[c]) for c in "RGB")
            shades[k]={i:direct["R"][i] for i,id in enumerate(objects)
                       if id in receivers and normal["Y"][i]>.995}
        if shot["id"]=="run" and not cutFrame and receivers:
            item["flowing"]=sum(v>.1 for v in flow)
    shadow=shift=0
    if receivers:
        peak=max(max(v.values(),default=0) for v in shades.values())
        assert peak>.001,peak
        firstShading=shades["12"]
        for tick,m in shades.items():
            dark={i for i,r in m.items() if r<peak*.25}
            shadow=max(shadow,len(dark))
            # Both samples must still belong to the same stationary top
            # receiver, ruling out the silhouette of a moving piece.
            shift=max(shift,sum(1 for i in m.keys()&firstShading.keys()
                    if min(m[i],firstShading[i])<peak*.25 and max(m[i],firstShading[i])>peak*.7))
    return dict(frames=frames,verified=delivery["report"]["verified"],events=events,
                poses=receipt["cache"],checks=counts,observed=sorted(observed),held=held,
                shadow=shadow,shift=shift,motion=maxMotion,interior=interior,lit=lit,records=records,
                schedule=schedule_check(cut,delivery))


def digest_plane(values):
    import array
    return gb.sha(array.array("f",values).tobytes())


def checks(name,cut,rates):
    """Cross-rate comparison at common exposures, independent of sample count."""
    tape=cut["tape"]
    expected={"bridge":[51,73],"village":[13,294],"asteroid":[33,62]}[name]
    assert [v["tick"] for v in tape["transitions"][1:]]==expected
    frames=tape["frames"]
    for tick in expected:
        assert sample(tape,tick-1)==frames[tick-1]["poses"]
        assert sample(tape,tick)==frames[tick]["poses"]
        mid=sample(tape,tick-.5)
        assert mid.keys()==frames[tick]["poses"].keys()
        for key in mid.keys()-frames[tick-1]["poses"].keys():
            assert mid[key]==frames[tick]["poses"][key]
    for report in rates.values():
        assert report["verified"] and report["motion"]>.1
        assert report["checks"]["objectId"]==report["frames"]
        assert report["checks"]["depth"]>=6
        if name=="asteroid":
            assert report["interior"]>50 and report["lit"]>50
        else:
            assert report["shadow"]>5 and report["shift"]>5
            assert any(row.get("flowing",0)>5 for row in report["records"])
        if name=="village":
            assert sum(e["cue"]=="land" for e in report["events"])==1
    if 60 in rates:
        a,b=rates[24],rates[60]
        assert a["events"]==b["events"]
        assert a["held"]==b["held"] and len(a["held"])==6
        assert a["observed"]==b["observed"]
        assert len(a["schedule"]["samples"])==3 and len(b["schedule"]["samples"])==2
        # Motion is pixels per frame. Compare in pixels per second, allowing
        # for the different exposure centers on each discrete film clock.
        assert abs(a["motion"]*24/(b["motion"]*60)-1)<.10
    # Pure sampling cannot emit. Rebuild an edit with a repeated crossing,
    # a freeze and a reverse, then verify one trigger for every unique ID.
    seq,ledger=timeline(cut,fps=60,shots=[
        dict(startTick=0,frames=tape["end"]),
        dict(startTick=tape["end"],frames=2,speed=0),
        dict(startTick=tape["end"],frames=tape["end"],speed=-1),
        dict(startTick=0,frames=tape["end"]*2,speed=.5)])
    ids=[e["id"] for e in ledger]
    expectedIds=[e["id"] for e in tape["events"] if e["kind"] in (1,3,4)]
    assert ids==expectedIds
    for f in (tape["end"]+3,0,1,tape["end"],tape["end"]+3):
        assert len(exposure(tape,seq,f,5))==5
    return dict(duplicatesSuppressed=len(ids),staleRejected=stale_checks(tape),
                frames={fps:r["frames"] for fps,r in rates.items()},
                events=rates[24]["events"],held=len(rates[24]["held"]),verified=True,
                peakPixelsPerSecond={fps:fps*r["motion"] for fps,r in rates.items()})


def exercise(name,folder,webm=False):
    folder.mkdir(parents=True)
    t=time.monotonic()
    with gb.sandbox() as p:
        a,b,revision,materials=scene(p,name)
        run=start(p,revision)
        end=300 if name=="village" else 100
        tape=record(p,a,b,run,revision=revision,end=end,seed=1)
        stop(p,run,end)
        print(name,"recorded through",end,"with",len(tape["events"]),"events",flush=True)
        recorded=time.monotonic()
        validate(tape,dependencies(p,a,b))
        cut=bake(p,a,b,tape,folder,materials=materials)
    staged=time.monotonic()
    print("Independent build",cut["receipt"]["build"],flush=True)
    subprocess.run(["node",Path(__file__).with_suffix(".mjs"),folder],check=True)
    rates={}
    for fps in (24,60):
        out=folder/f"fps{fps}"
        delivered=render(cut,out,fps=fps,shots=shots(name,fps),temporal=3 if fps==24 else 2,
                         sampling_seed=0x0D35C710)
        report=inspect(name,cut,delivered)
        if webm:
            encode(cut,delivered,out)
            subprocess.run(["node",gb.cli().parent/"tests/plugins/cinema-review.mjs",
                            cut["project"].root,delivered["report"]["plan"],out/"review.html"],check=True)
        rates[fps]=report
        gb.write(out/"analysis.json",report)
        print(name,fps,report["frames"],"frames",report["checks"],flush=True)
    result=checks(name,cut,rates)
    result.update(archiveBytes=(folder/"cache.json").stat().st_size,
                  scriptBytes=cut["receipt"]["scriptBytes"],recordSeconds=recorded-t,
                  buildSeconds=staged-recorded,elapsedSeconds=time.monotonic()-t,
                  sdk=gb.sha((gb.cli().parent/"sdk.json").read_bytes()))
    gb.write(folder/"result.json",result)
    print(name,result,flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--scene",choices=["asteroid","bridge","village","all"],default="all")
    parser.add_argument("--webm",action="store_true",help="Also encode and verify local viewing copies")
    args=parser.parse_args()
    selected=["asteroid","bridge","village"] if args.scene=="all" else [args.scene]
    for name in selected:
        exercise(name,args.folder.resolve()/name,args.webm)
