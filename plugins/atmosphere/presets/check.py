"""Validate the weather director, in-game events and acoustic timing with the SDK."""
import argparse
import base64
import hashlib
import io
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import wave

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
SDK = Path(os.environ["ENGINE_HOME"])
sys.path.insert(0, str(ROOT.parents[1]/"tools"))
import guestbuild


def read(name):
    return (HERE/name).read_text()


def preset(name):
    return json.loads(read(name+".json"))


def near(x, y):
    assert abs(x-y) <= 1e-4, (x,y)


def record(p, task_key, **task):
    src = read("library.psy")+"\n"+read("project.psy")
    return p.call("script.run", requestKey=task_key, source=src, input=task)["result"]


def author_checks(p):
    original = preset("harbour")
    record(p,"store",action="save",data=original)
    record(p,"copy",action="copy",name="harbour",to="breeze")
    record(p,"change",action="patch",name="breeze",section="region",fields={"rain":.2})
    record(p,"select",action="select",name="breeze")
    index = record(p,"all",action="list")
    assert index == {"selected":"breeze","presets":[{"name":"breeze","version":2},
                                                   {"name":"harbour","version":1}]}
    assert record(p,"source",action="inspect",name="harbour")==original
    updated = record(p,"edited",action="inspect",tick=601)
    assert updated["region"]["center"]==[0,40,0] and updated["region"]["rain"]==.2
    rev = p.call("session.attach")["revision"]
    invalid = preset("mountain")
    invalid["tracks"][0]["fields"]["shape"]=2
    p.call("script.run", source=read("library.psy")+"\n"+read("project.psy"),
           requestKey="invalid", input=dict(action="save",data=invalid),reject="switchTick")
    assert p.call("session.attach")["revision"]==rev
    proof = p.call("script.run", requestKey="curves", input=dict(a=original,b=preset("mountain")),
        source=read("library.psy")+"""
 const a=weatherCheck(ctx.input.a),b=weatherCheck(ctx.input.b)
 const custom=weatherPatch(a,"region",{rain:0})
 custom.tracks=[
   {section:"region",start:0,ticks:120,ease:"linear",fields:{rain:1}},
   {section:"cloud",start:20,ticks:40,ease:"smoothstep",switchTick:43,fields:{shape:4,density:.29}},
   {section:"region",start:60,ticks:60,ease:"linear",fields:{rain:0}},
   {section:"region",start:78,ticks:0,ease:"cut",fields:{hail:.42}}
 ]
 weatherCheck(custom)
 const region=t=>weatherFrame(custom,t).region
 const cloud=t=>weatherFrame(custom,t).cloud
 const commands=(d,t)=>weatherCommands({tick:t},d,
              {expected:[],layers:1,flashGain:1,effects:63},[0,2,343],{}).commands
 const sound=weatherAudioState()
 const event={point:[0,0,0],soundId:18,tick:90,thunderTick:91}
 const audio={...a.audio,timing:"sample"}
 const first=weatherSound({},sound,event,[0,0,4],audio)
 const twice=weatherSound({},sound,event,[0,0,4],audio)
 const dryRun=sound.pending[0]
 const voice={issued:sound.issued,first,twice,due:dryRun.due,offset:dryRun.offset}
 return {voice,rain:[60,90,120].map(t=>region(t).rain),cut:[77,78].map(t=>region(t).hail),
   shape:[42,43].map(t=>cloud(t).shape),density:cloud(30).density,
   track:[1,601,1201].map(t=>weatherFrame(a,t).region.center[0]),
   wind:[301,601,901].map(t=>weatherFrame(b,t).region.wind),
   initial:commands(a,1).map(c=>c.name),move:commands(a,2),remove:commands(a,1202)}
 """)["result"]
    assert proof["rain"]==[.5,.25,0] and proof["shape"]==[2,4] and proof["cut"]==[.05,.42], proof
    assert proof["voice"]==dict(issued=1,first=True,twice=False,due=90,offset=560),proof
    near(proof["density"],.09+(.29-.09)*.15625)
    assert proof["track"]==[-240,0,240] and proof["wind"]==[[8,0,-3],[0,0,0],[-8,0,3]]
    assert proof["move"]==[{"name":"setRegion","args":{"id":1,"mask":8192,"center":[-239.6,40,0]}}]
    assert proof["remove"]==[{"name":"removeRegion","args":{"id":1}}]
    return dict(book=index,validationRollback=True,curves=proof)


def install(p,direct):
    if direct:
        sys.path.insert(0,str(ROOT))
        import build
        payload=build.build(p,graphics=False,write_files=False)
        return p.call("plugin.install",base=p.base,requestKey="install",**payload)["revision"]
    manifest=json.loads((ROOT/"plugin.json").read_text())
    ops=dict(path=str(ROOT),base=p.base,allow={"atmosphere":manifest["permissions"]})
    p.call("plugin.package.install",dryRun=True,**ops)
    return p.call("plugin.package.install",requestKey="install",**ops)["revision"]


def animate(p, installed, reduced):
    data=preset("harbour")
    data["name"]="test"
    data["configure"].update(resolution=[3,2,3],flashGain=.125 if reduced else 1)
    data["region"].update(center=[0,40,0],rain=0)
    data["strikes"][0].update(issue=10,point=[0,2,0])
    data["tracks"]=[]
    game=read("library.psy")+"\n"+read("proof.game.psy")
    source=(SDK/"examples/programs/lib/scene.psy").read_text()+"""
 const previous=(await call("project.inspect")).game.play
 const state={storm:{},installed:ctx.input.installed,peak:0,duplicate:false}
 begin("Weather proof","Distance and cue timing",{vegetation:0,rain:0},
       {state,sdk:{version:1},plugins:previous.plugins,audio:{graphs:{thunder:ctx.input.sound},reverb:0}},
       [0,2,343],[0,2,0],50)
 shape("quay",[0,0,0],{kind:"box",size:[5,1,5],color:"#c49235"},{Driver:{}})
 return await assemble()
 """
    p.call("script.run",source=source,requestKey="make",input=dict(gameplay=game,
            sound=preset("thunder"),installed=installed))
    rev=record(p,"test",action="save",data=data)["revision"]
    graph=p.call("audio.inspect",revision=rev,bake=True)["graphs"][0]["clip"]
    assert graph["levels"]["clipped"]==0 and 0.02 < graph["levels"]["peak"] < .95
    return rev,graph


def audio(p,run,key):
    rendered=p.call("audio.render",run=run,requestKey=key)
    report=rendered["report"]
    assert report["scheduled"]==1 and report["dropped"]==0 and report["clipped"]==0,report
    v=report["voices"][0]
    assert v["start"]==70*800 and 56000<=report["firstSignal"]<56005 and v["cue"]=="thunder",v
    ref=rendered["artifact"]
    raw=bytearray()
    while len(raw)<ref["bytes"]:
        row=p.call("artifact.read",id=ref["id"],offset=len(raw),bytes=262144)
        raw.extend(base64.b64decode(row["data"]))
    with wave.open(io.BytesIO(raw),"rb") as track:
        assert track.getframerate()==48000 and track.getsampwidth()==2 and track.getnchannels()==2
        assert not any(track.readframes(56000)) and any(track.readframes(16))
    return dict(voice=v,firstSignal=report["firstSignal"],scheduled=1,dropped=0,
                wave=hashlib.sha256(raw).hexdigest(),digest=report["digest"],peak=report["peak"])


def ordered_events(p):
    def cmd(tick,method,**args):
        return dict(tick=tick,method=method,args=args)
    strike=dict(startTick=10,seed=9,listener=[0,2,343],point=[0,2,0],speed=343,cue=1)
    calls=[cmd(1,"configure",resolution=[3,2,3]),
           cmd(2,"strike",id=91,**strike),cmd(3,"strike",id=37,**strike),
           cmd(4,"strike",id=80,startTick=2),
           cmd(12,"events",to=9),cmd(12,"events",to=10),
           cmd(12,"events",to=10,cursor=1),cmd(12,"events",**{"from":11}),
           cmd(12,"branch",id=37,index=0),cmd(12,"branch",id=37,index=1)]
    case=dict(ticks=12,calls=calls,terrain={"form":"flat","water":"dry"})
    def sample():
        r=p.call("plugin.run",id="atmosphere",case=case)["report"]
        return [m["result"] for m in r["methods"]],r["stateDigest"]
    results,digest=sample()
    assert (results,digest)==sample(),"nondeterministic event range"
    configure,a,b,bad,before,first,last,after,branch1,branch2=results
    assert configure["accepted"] and a["accepted"] and b["accepted"],results
    assert not bad["accepted"] and bad["code"]==6,bad
    assert not before["found"] and not after["found"],results
    assert first["id"]==37 and first["next"]==1 and first["more"],first
    assert last["id"]==91 and not last["more"],last
    assert first["tick"]==last["tick"]==10 and first["thunderTick"]==last["thunderTick"]==70
    assert branch1["found"] and branch2["found"] and branch1["branchId"]!=branch2["branchId"]
    return dict(digest=digest,first=first,second=last,
                rejectedPast=bad,emptyBefore=True,emptyAfter=True)


def session(p,installed,reduced,export):
    revision,clip=animate(p,installed,reduced)
    run=p.call("run.start",revision=revision,seat=0,requestKey="start")["run"]
    def step(t,end,key):
        r=p.call("run.step",run=run,expectedTick=t,ticks=end-t,requestKey=key)
        assert r["tick"]==end,r
        return r["digest"]
    if not installed:
        digest=step(0,15,"absent")
        state=p.call("play.inspect",run=run)["state"]
        assert not state["active"] and state["storm"]["rejected"]==0
        assert p.call("audio.render",run=run,requestKey="quiet")["report"]["scheduled"]==0
        return dict(installed=False,digest=digest,clip=clip)
    rows={}
    t=0
    for end in (2,11,34,66,69,70,72,73,96,126,285):
        digest=step(t,end,"run"+str(end))
        state=p.call("play.inspect",run=run)["state"]
        s=state["storm"]
        assert state["active"] and not s["rejected"] and "curveError" not in state,state
        assert s["thunder"]["played"]==int(end>=70),state
        rows[end]=dict(rain=state["rain"],hail=state["hail"],played=s["thunder"]["played"])
        if end==34:
            snapshot=p.call("run.snapshot",run=run,expectedTick=end,requestKey="save")["snapshot"]
        t=end
    assert s["thunder"]["issued"]==1 and not s["thunder"]["late"] and not state["duplicate"]
    assert s["thunder"]["lastTick"]==70 and s["thunder"]["lastOffset"]==0
    event=state["strike"]
    assert event["found"] and event["tick"]==10 and event["thunderTick"]==70,event
    assert event["soundId"]==s["thunder"]["lastId"] and event["cue"]==1
    assert len({event[k] for k in ("branchId","flashId","soundId")})==3
    assert state["first"]["found"] and state["second"]["found"]
    assert state["first"]["branchId"]!=state["second"]["branchId"]
    near(rows[66]["rain"],.5)
    near(rows[96]["rain"],.25)
    near(rows[126]["rain"],0)
    near(rows[72]["hail"],.05)
    near(rows[73]["hail"],.42)
    mix=audio(p,run,"first")
    replay=p.call("run.recording",run=run)["recording"]
    p.call("run.seek",run=run,tick=12,expectedTick=t,requestKey="before")
    back=p.call("run.seek",run=run,tick=t,expectedTick=12,requestKey="after")
    assert back["digest"]==digest and audio(p,run,"seek")==mix
    p.call("run.restore",run=run,snapshot=snapshot,expectedTick=t,requestKey="restore")
    assert step(34,t,"replay")==digest and audio(p,run,"restoreAudio")==mix
    report=dict(digest=digest,mix=mix,clip=clip,rows=rows,peakFlash=state["peak"],
                event=event,branches=[state["first"]["branchId"],state["second"]["branchId"]],
                seekRescheduledOnce=True,snapshotRescheduledOnce=True)
    if export:
        p.call("workspace.sync",base=revision,requestKey="sync")
        dist=p.export(revision)
        base=next(dist.rglob("world.json")).parent
        data=p.temp/"recording.json"
        guestbuild.write(data,replay)
        env=dict(p.env,CLIENT=str(base),TRACE=str(SDK/"target/debug/examples/trace"))
        out=subprocess.run(["node",SDK/"tests/plugins/trace.mjs",base,data],env=env,text=True,
                           capture_output=True,timeout=180)
        assert out.returncode==0 and digest in out.stdout,(out.stdout,out.stderr[-1200:])
        report.update(trace=out.stdout.strip(),build=p.build)
    return report


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--author-only",action="store_true",help="Test project data and absence path")
    parser.add_argument("--direct",action="store_true",help="Compile the CPU guest in scratch")
    parser.add_argument("--export",action="store_true",help="Compare all native and sealed player states")
    parser.add_argument("--report",type=Path)
    args=parser.parse_args()
    results={}
    with guestbuild.sandbox() as p:
        results["directions"]=author_checks(p)
    with guestbuild.sandbox() as p:
        results["absent"]=session(p,False,False,False)
    if not args.author_only:
        for name,reduced in (("standard",False),("reduced",True)):
            with guestbuild.sandbox() as p:
                install(p,args.direct)
                if not reduced:
                    results["pagination"]=ordered_events(p)
                results[name]=session(p,True,reduced,args.export and not reduced)
        a,b=results["standard"],results["reduced"]
        for k in ("id","tick","flashId","branchId","soundId","thunderTick","cue"):
            assert a["event"][k]==b["event"][k]
        assert a["mix"]==b["mix"] and a["branches"]==b["branches"]
        assert a["peakFlash"]>0 and 0<b["peakFlash"]<a["peakFlash"]
        near(b["peakFlash"]/a["peakFlash"],.125)
    if args.report:
        guestbuild.write(args.report,results)
    print(json.dumps(results,indent=2,allow_nan=False))


if __name__=="__main__":
    main()
