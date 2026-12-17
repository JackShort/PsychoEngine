"""Measure private emitter draws, comparing hardware depth and alpha on Core 212."""
import argparse
import hashlib
import json
from pathlib import Path
from project import Project, PLUGIN, artifact_bytes, key, write, with_libraries


def effect():
    def row(name, at, count, width, tint, blend="alpha", velocity=(0,0,0)):
        return dict(id=name,capacity=count,shape=dict(type="point",at=at),
                    spawn=dict(bursts=[dict(time=0,count=count)]),
                    init=dict(life=2,width=width,tint=tint,velocity=velocity),
                    render=[dict(type="sprite",blend=blend,emissive=True)])
    spray=row("spray",[.09,1,0],3,.72,[.15,.8,1.6,.34],velocity=[-.75,.1,0])
    spray["presentation"]=dict(id="expand",version=1,stage="presentation",inputs={"gain":{"param":"gain"}},
        source="function expand(p,inputs,dt){return {size:p.size*inputs.gain}}",writes=["size"])
    foam=row("foam",[-.5,.92,0],2,.47,[.25,1,.5,.45])
    foam["render"].append(dict(type="distortion"))
    return dict(schema=1,id="gauges",quality="fixed",
        params=dict(gain=dict(type="number",min=.25,max=2,default=.85)),
        emitters=[spray,row("lamp",[-.85,1.18,.04],2,.6,[2,.28,.05,.5],"add"),
                  row("hidden",[.55,1,.1],1,.24,[1,1,1,1]),
                  row("transparent",[-1,.7,0],1,.38,[1,0,.3,0]),
                  foam,
                  dict(id="strand",capacity=36,shape=dict(type="point",at=[-1.14,.55,.1]),
                       spawn=dict(rate=60),init=dict(life=1,width=.09,tint=[1,.32,.15,.7],velocity=[1.7,0,0]),
                       render=[dict(type="ribbon",blend="alpha",emissive=True)])])


def request(profile, emitter="spray", draw="sprite", limit=3, reduced=False):
    return dict(wholeDraw=True,settings=dict(effect=effect(),profile=profile,target=[0,1,0],vfov=44,
                              seconds=[.1,.35],distancesM=[4,6],resolution=[320,180],warmup=1),
                emitter=emitter,draw=draw,rowLimit=limit,reducedFlash=reduced,
                edits=[dict(tick=9,param="gain",value=1.37)])


def prepare(p):
    if not (p.out/"scene.json").exists():
        script=with_libraries(PLUGIN/"tests/visibility-scene.psy")
        stage=p.client("script.run",source=script,requestKey=key())["result"]
        p.rev=stage["revision"]
        write(p.out/"scene.json",stage)
    assert p.rev==json.loads((p.out/"scene.json").read_text())["revision"]
    probe=dict(version=1,draw="sprite",emitter="spray")
    plan=p.cook("visibility",dict(effect=effect(),probe=probe),save="plan")
    assert plan["report"]["probe"]["index"]==0
    source=p.cook("describe",dict(topic="visibility"))["report"]["details"]["source"]
    assert source==(p.package/"examples/visibility.psy").read_text()


def smoke(p, profile):
    program=(PLUGIN/"examples/visibility.psy").read_text()
    try:
        data=p.client("script.run",source=program,input=request(profile),requestKey=key())["result"]
    except RuntimeError:
        # Save one complete device response when validating a new SDK's packet layout.
        probe=program.split("const plain=await")[0]
        retry=probe+'return await studioApi.render.sweep({...measured,measureDraw:{plugin:"vfx",pass:hit}})'
        sample=p.client("script.run",source=retry,input=request(profile),requestKey=key())["result"]
        write(p.out/f"{profile}-probe.json",sample)
        raise
    write(p.out/f"{profile}-smoke.json",data)
    print([(r["tick"],r["coverage"]["positiveWeight"]["pixels"],r["visible"]) for r in data["shots"]])


def sweep(p,profile):
    program=p.cook("describe",dict(topic="visibility"))["report"]["details"]["source"]
    assert program==(p.package/"examples/visibility.psy").read_text()
    cases=[
        ("spray","sprite",3,False),("foam","sprite",2,False),("lamp","glow",2,False),
        ("hidden","sprite",0,False),("transparent","sprite",0,False),
        ("strand","trail",1,False),("spray","sprite",2,True)]
    active=p.client("plugin.documents")["rows"]
    for emitter, draw, limit, reduced in cases:
        inputs=request(profile,emitter,draw,limit,reduced)
        name=emitter+("-reduced" if reduced else "")
        data=p.client("script.run",source=program,input=inputs,requestKey=key())["result"]
        assert data["profile"]["quality"]==profile and data["revision"]==p.rev
        assert data["input"]["committed"] is False
        assert len(data["shots"])==4
        write(p.out/f"{profile}-{name}.json",data)
        print(profile,name,[(s["tick"],s["coverage"]["positiveWeight"]["pixels"],s["depthRejectedPositive"])
                            for s in data["shots"]],flush=True)
    assert p.client("session.attach")["revision"]==p.rev
    assert p.client("plugin.documents")["rows"]==active


def check_profile(p,profile):
    def read(name):
        return json.loads((p.out/f"{profile}-{name}.json").read_text())
    names=["spray","foam","lamp","hidden","transparent","strand","spray-reduced"]
    captures={name:read(name) for name in names}
    verify={}
    for name, capture in captures.items():
        rows=[]
        for i,row in enumerate(capture["shots"]):
            hit, raw = row["coverage"], row["withoutDepth"]
            pcounts=hit["positiveWeight"]
            control=row["control"]
            assert row["sha256"]==control["sha256"]
            assert control["sightWords"]==[0]*8
            assert control["diagnosticInstances"]==0 or "unavailable" in control["diagnosticInstances"]
            assert row["tick"]==hit["tick"]==raw["tick"] and row["frame"]==hit["frame"]
            assert row["live"]==row["queries"][0]["live"]
            assert row["indices"][0] is not None
            if isinstance(row["submittedInstances"],int):
                assert row["submittedInstances"]==max(1,row["live"])*(3 if capture["draw"]=="sprite" else 1)
            else:assert "unavailable" in row["submittedInstances"]
            if isinstance(row["diagnosticInstances"],int):
                assert row["diagnosticInstances"]==12*max(1,row["live"])
            else:assert "unavailable" in row["diagnosticInstances"]
            assert all(r["id"]==row["queries"][r["particle"]+1]["id"] for r in row["rows"])
            assert pcounts["fragments"]<=hit["depthPassed"]["fragments"] and not pcounts["lowerBound"]
            assert row["depthRejectedPositive"]==raw["positiveWeight"]["fragments"]-pcounts["fragments"]
            assert hit["bytes"]==4*hit["size"][0]*hit["size"][1]
            if name=="spray":
                assert row["visible"]==dict(count=3,exact=True)
                assert pcounts["fragments"]==3*pcounts["pixels"] and pcounts["peak"]==3
                assert pcounts["overlap"]==pcounts["pixels"]>0
                assert row["estimatedQuadPixels"]!=pcounts["pixels"]
            if name=="spray-reduced":
                assert row["visible"]["tested"]==2 and row["visible"]["minimum"]==2
                assert row["visible"]["maximum"]==3 and "unavailable" in row["visible"]
            if name in ("hidden","transparent"):
                assert row["live"]==1 and row["visible"]==dict(count=0,exact=True)
                assert pcounts["pixels"]==0 and pcounts["mean"] is None
            if name=="hidden":
                assert row["depthRejectedPositive"]>0 and row["centerDepthPassed"]==0
            if name=="transparent":
                assert row["depthRejectedPositive"]==0 and row["candidates"]==0
            if name in ("lamp","foam"):
                assert row["visible"]==dict(count=2,exact=True) and pcounts["pixels"]>0
                if name=="lamp":assert pcounts["fragments"]==2*pcounts["pixels"]
                else:
                    assert pcounts["fragments"]>2*pcounts["pixels"]
                    assert pcounts["fragments"]<hit["depthPassed"]["fragments"]
            if name=="strand":
                assert capture["unit"]=="outgoing segment" and pcounts["fragments"]>0
                assert row["visible"]["tested"]==1 and "unavailable" in row["visible"]
            if name in ("lamp","strand"):
                for channel in ("depthPassed","positiveWeight"):
                    assert hit[channel]==row["wholeDraw"][channel]
            for kind,item in [("color",row),("before",raw),("hits",hit)]:
                raw_bytes=artifact_bytes(p.client,item["image"],"image/png")
                assert hashlib.sha256(raw_bytes).hexdigest()==item["sha256"]
                (p.out/f"{profile}-{name}-{i}-{kind}.png").write_bytes(raw_bytes)
            rows.append(dict(tick=row["tick"],frame=row["frame"],visible=row["visible"],live=row["live"],
                             depthRejected=row["depthRejectedPositive"],projected=row["estimatedQuadPixels"],
                             centerPassed=row["centerDepthPassed"],pixels=pcounts["pixels"],
                             writes=pcounts["fragments"],peak=pcounts["peak"],mean=pcounts["mean"],
                             timing=row["timing"],sha256=row["sha256"]))
        verify[name]=rows
    # The actual mixed sprite pass contains two contributing and two masked emitters.
    for i,shot in enumerate(captures["spray"]["shots"]):
        mixed=shot["wholeDraw"]
        for channel in ("positiveWeight","depthPassed"):
            total=sum(captures[name]["shots"][i]["coverage"][channel]["fragments"]
                      for name in ("spray","foam","hidden","transparent"))
            assert total==mixed[channel]["fragments"]
        for name in names[:-1]:
            assert shot["sha256"]==captures[name]["shots"][i]["sha256"]
    spray=verify["spray"]
    assert spray[0]["centerPassed"]==0 and spray[0]["depthRejected"]>0 and spray[0]["visible"]["count"]==3
    assert spray[2]["centerPassed"]==3 and spray[2]["pixels"]>spray[0]["pixels"]
    assert verify["spray-reduced"][2]["pixels"]<spray[2]["pixels"]
    assert spray[0]["pixels"]!=spray[1]["pixels"]
    assert spray[2]["sha256"]!=verify["spray-reduced"][2]["sha256"]
    # A whole-draw attachment is never silently treated as one emitter's measurement.
    coverage=captures["spray"]["shots"][0]["coverage"]
    observation=dict(tick=coverage["tick"],frame=coverage["frame"],coverage=coverage)
    report=p.cook("profile",dict(effect=effect(),observation=observation))["report"]["diagnostics"]
    assert report["drawCoverage"]["positiveWeight"]==coverage["positiveWeight"]
    observation["frame"]+=1
    try:p.cook("profile",dict(effect=effect(),observation=observation))
    except RuntimeError as e:assert "tick and frame" in str(e)
    else:raise AssertionError("accepted stale draw receipt")
    write(p.out/f"{profile}-summary.json",dict(profile=profile,release=p.release,**p.sdk,
          device=captures["spray"]["device"],cases=verify,source=captures["spray"]["source"]))
    print("Verified",profile,len(names)*4,"emitter observations, color, depth, scans, masks and whole draws")


def pressure(args):
    """No browser. Isolated, disposable projects for measuring guest cost."""
    if not args.baseline:
        raise ValueError("pressure requires --baseline pointing to the preceding package")
    pulse=dict(id="pulse",capacity=2048,init=dict(life=1),render=[dict(type="sprite")],
               spawn=dict(bursts=[dict(time=0,count=2048)]))
    doc=dict(schema=1,id="full",emitters=[pulse])
    report={}
    for label,pkg,selector in [("prior",args.baseline,None),("plain",args.package,None),
                               ("group",args.package,{}),("last",args.package,{"particle":2047})]:
        p=Project(pkg,args.out/f"load-{label}")
        req=dict(effect=doc)
        if selector is not None:req["probe"]=dict(version=1,emitter="pulse",draw="sprite",**selector)
        plan=p.cook("create" if selector is None else "visibility",req)
        config=artifact_bytes(p.client,plan["files"]["config"]["id"])
        receipt=p.out/"setup.json"
        if not receipt.exists():write(receipt,p.bind(plan))
        assert json.loads(receipt.read_bytes())["revision"]==p.rev
        play=dict(tick=1,method="play",args=dict(request=1,seed=7))
        guest=p.client("plugin.run",id="vfx",case=dict(ticks=3,calls=[play]))["report"]
        write(p.out/"guest.json",guest)
        channels=guest["channels"]
        assert channels["particles"]["used"]==2048*64
        size=channels.get("sight",{}).get("used",0)
        assert size==dict(prior=0,plain=0,group=8192,last=4)[label]
        if label=="last":assert channels["sight"]["preview"]==[0,8,0,0]
        report[label]=dict(release=p.release,fuel=[h["postPhysics"]["fuel"] for h in guest["hooks"]],
                           bytes=size,config=hashlib.sha256(config).hexdigest(),
                           particles=channels["particles"]["digest"],
                           reservations=plan["report"]["budget"]["graph"]["reservations"])
    assert report["plain"]["config"]==report["prior"]["config"]
    assert len({v["particles"] for v in report.values()})==1
    write(args.out/"pressure.json",report)
    print("Fuel",{k:v["fuel"] for k,v in report.items()})


if __name__=="__main__":
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("mode",choices=["prepare","smoke","sweep","verify","pressure"])
    ap.add_argument("package",type=Path)
    ap.add_argument("out",type=Path)
    ap.add_argument("profile",choices=["compact","standard"],nargs="?",default="standard")
    ap.add_argument("--baseline",type=Path)
    args=ap.parse_args()
    if args.mode=="pressure":
        pressure(args)
        raise SystemExit
    p=Project(args.package,args.out)
    if args.mode=="prepare":
        prepare(p)
    elif args.mode=="verify":
        check_profile(p,args.profile)
    else:
        try:
            (smoke if args.mode=="smoke" else sweep)(p,args.profile)
        finally:
            p.client("render.close")
