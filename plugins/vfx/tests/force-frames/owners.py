"""Compare a shared effect at two positions before and during a rigid turn."""
import argparse
import hashlib
import json
import math
import sys
from pathlib import Path

here=Path(__file__).resolve().parent
sys.path.insert(0,str(here.parent))
from project import Project,artifact_bytes,key,with_libraries,build,write

def delta(a,b):
    return [x-y for x,y in zip(a,b)]

def check(pair):
    tick=pair["tick"]
    progress=min(1,max(0,(tick-80)/30))
    angle=progress*math.pi/3
    left,right=pair["left"],pair["right"]
    assert left["ordinal"]==right["ordinal"] and left["born"]==right["born"]
    assert pair["dropped"]==0 and pair["live"]>0
    assert math.dist(left["center"],[-1.5,0,0])<1e-6
    assert math.dist(right["center"],[1.5,.38*progress,0])<1e-5
    x,y,z=delta(left["position"],left["center"])
    expected=[x*math.cos(angle)+z*math.sin(angle),y,-x*math.sin(angle)+z*math.cos(angle)]
    return math.dist(expected,delta(right["position"],right["center"]))

def prove(p,mode):
    c=p.client
    if mode=="instance":
        about=p.cook("describe",dict(topic="motion"))["report"]["details"]["frames"]["example"]
        assert about["operation"]=="script.run"
        proof=c("script.run",source=about["source"],input={},requestKey=key())["result"]
        assert c("session.attach")["revision"]==p.rev
        write(p.out/"preview.json",proof)
        effect=proof["effect"]
    else:
        effect=p.cook("read",dict(preset="portal"))["report"]["source"]
    for emitter in effect["emitters"]:
        emitter["space"]="local"
        emitter["capacity"]*=2
        if mode=="world":
            for m in emitter.get("update",[]):
                if m["type"] in {"vortex","orbit","gravity","attract","repel"}:
                    m["frame"]="world"
    plan=p.cook("inspect",dict(effect=effect))
    config=hashlib.sha256(artifact_bytes(c,plan["files"]["config"]["id"])).hexdigest()
    result=c("script.run",source=with_libraries(here/"owners.psy"),input=dict(effect=effect,
                gameplay=(here/"owners.game.psy").read_text()),requestKey=key())["result"]
    assert result["digest"]==plan["report"]["digest"]
    p.rev=result["revision"]
    write(p.out/"scene.json",dict(effect=effect,**result))
    sealed=build(c,p.path,p.rev,c("plugin.inspect"))
    bid=sealed["build"]
    path=f"dist/{bid}"
    c("export.web",build=bid,path=path,requestKey=key())
    run=c("run.start",build=bid,seat=0,requestKey=key())["run"]
    tick=0
    report=dict(**sealed,export=str(p.path/path),mode=mode,source=result["digest"],
                compiled=config,release=p.release,commits=[],samples=[])
    try:
        for to in (1,2,26,72,92,112,121):
            step=c("run.step",run=run,expectedTick=tick,ticks=to-tick,requestKey=key())
            tick=step["tick"]
            assert tick==to,step.get("error")
            report["commits"].append([tick,step["digest"]])
            if to in (26,72,92,112):
                pair=c("play.inspect",run=run)["state"]["pair"]
                write(p.out/f"tick-{tick}.json",pair)
                assert pair["tick"]==to-1
                report["samples"].append(dict(**pair,errorM=check(pair)))
        report["seed"]=c("run.recording",run=run)["recording"]["seed"]
        for to in (72,112,1,121):
            step=c("run.seek",run=run,tick=to,expectedTick=tick,requestKey=key())
            tick=step["tick"]
            assert [tick,step["digest"]] in report["commits"] and tick==to
    finally:
        c("run.stop",run=run,expectedTick=tick,requestKey=key())
    errors=[r["errorM"] for r in report["samples"]]
    print(mode,p.release[:12],bid,"position error (m)",errors)
    if mode=="instance":
        assert max(errors)<.0001
    else:
        assert errors[0]>1
    return write(p.out/"native.json",report)

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package",type=Path)
    parser.add_argument("output",type=Path)
    parser.add_argument("mode",choices=["default","world","instance"])
    args=parser.parse_args()
    if args.output.exists():parser.error("Choose a new output directory")
    prove(Project(args.package,args.output),args.mode)
