"""Run only against a public SDK with measureDraw on runtime.query and runtime.capture."""
import argparse
import hashlib
import json
import os
from pathlib import Path

from birth import prepare, script, save_image
from project import Project, build, key, with_libraries, write


SCENE="""// @use scene
field("play.sdk",{version:1,actorView:"none"})
field("play.state",{handle:0,flow:0,radius:ctx.input.radius})
field("play.extensionRequirements",{vfx:{abi:2,input:true,methods:{
  play:"command",set:"command",inspect:"query",value:"query",stats:"query",particle:"query"
}}})
setting("Transform","translation",[0,1,3])
setting("Camera","target",[0,1,0])
shape("back",[0,1,-1],{kind:"box",size:[10,6,.1],color:"#111226",bevel:.01})
ops.push({op:"terrain.configure",value:{form:"void",water:"dry"}},
    {op:"script.set",id:"game",source:ctx.input.gameplay})
return await call("scene.patch",{ops,base:ctx.revision,requestKey:ctx.task+"/stage"})
"""

GAME="""return {step(f){
  const m=f.extension("vfx").methods
  if(f.tick===1)m.play("start",{request:1,seed:31,position:[0,0,0],owner:null})
  if(f.results.start){
    if(f.results.start.status!==1)throw Error("start failed")
    f.state.handle=f.results.start.handle
  }
  if(f.tick===31)m.set("radius",{handle:f.state.handle,param:f.state.radius,value:[.65,0,0,0]})
  if(f.results.radius){
    if(f.results.radius.status!==1)throw Error("radius edit failed")
    f.state.flow=1
  }
}}"""


def stage(p):
    prepare(p)
    design=json.loads((p.out/"design.json").read_bytes())
    # Re-import a portable, editable asset through ordinary public calls.
    portable=json.loads((p.out/"portable.json").read_bytes())
    plan=p.cook("create",dict(effect=portable))
    assert plan["report"]["digest"]==design["digest"]
    p.bind(plan)
    scene=p.out/"live.psy"
    scene.write_text(SCENE)
    settings=dict(radius=plan["report"]["parameters"][0]["key"],gameplay=GAME)
    p.rev=script(p,with_libraries(scene),settings)["revision"]
    public=build(p.client,p.path,p.rev,p.client("plugin.inspect"))
    if p.sdk:
        host=p.sdk
    else:
        home=Path(os.environ["ENGINE_HOME"])
        host=dict(development=True,player=hashlib.sha256((home/"target/client/player_bg.wasm").read_bytes()).hexdigest())
    assert public["playerSha256"]==host["player"]
    game=dict(release=p.release,source=design["digest"],**host,**public)
    write(p.out/"build.json",game)
    print("Prepared",game["build"],flush=True)


def native(p):
    game=json.loads((p.out/"build.json").read_bytes())
    design=json.loads((p.out/"design.json").read_bytes())
    effect=design["effect"]
    assert game["revision"]==p.rev and game["release"]==p.release
    c=p.client
    run=c("run.start",build=game["build"],seat=0,requestKey=key())["run"]
    tick=0
    records=[]
    try:
        for end in (30,31,60):
            tick=c("run.step",run=run,ticks=end-tick,expectedTick=tick,requestKey=key())["tick"]
            assert tick==end
            request=p.cook("inspect",dict(effect=effect,particles=4,start=58))["report"]["query"]
            q=c("play.inspect",run=run,extensionQueries=request["extensionQueries"])["extensionQueries"]
            assert q["tick"]==tick
            records.append(q)
            # Rows 58 and 59 were born just before the radius edit. Rows
            # 60 and 61 are born on the same tick that gameplay sends it.
            for j,item in enumerate(q["rows"]):
                label=effect["emitters"][j//5]["id"]
                v=item["value"]
                if item["method"]=="stats":
                    assert v["live"]==tick*2 and v["birthLimited"]==v["customErrors"]==0
                    continue
                i=item["args"]["index"]
                if i>=tick*2:
                    assert v["status"]==5
                    continue
                assert v["ordinal"]==i and v["born"]==i//2+1
                args=dict(effect=effect,emitter=label,ordinal=i,seed=31,
                          params={"radius":.65} if i>=60 else {})
                expected=p.cook("previewBirth",args)["report"]["birthSample"]["result"]
                for field in ("position","previous","tint","velocity"):
                    assert max(abs(x-y) for x,y in zip(expected[field],v[field]))<1e-5
                assert abs(expected["lanes"][0]-v["attributes"][0])<1e-5
        write(p.out/"native.json",dict(game=game,records=records))
        print("Verified 20 live particle rows across ticks 30, 31 and 60")
    finally:
        c("run.stop",run=run,expectedTick=tick,requestKey=key())


def live(p,profile):
    game=json.loads((p.out/"build.json").read_bytes())
    assert game["revision"]==p.rev and game["release"]==p.release
    code=(p.package/"examples/probe-live.psy").read_text()
    c=p.client
    def act(op,**args):
        return c("runtime."+op,requestKey=key(),**args)
    instance=act("open",build=game["build"],profile=profile,controls=True,width=640,height=360)["instance"]
    try:
        reader=act("attach",instance=instance)["attachment"]
        control=act("attach",instance=instance,access="control")["attachment"]
        act("input",attachment=control,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=670)])
        for _ in range(20):
            state=c("runtime.query",attachment=reader,parts=["gameplay"])
            if state["stamp"]["tick"]>=40:break
            act("input",attachment=control,actions=[dict(type="wait",ms=140)])
        else:raise AssertionError("The live game did not start")
        handle=state["gameplay"]["state"]["handle"]
        assert handle
        act("detach",attachment=control)
        common=dict(document="rosette",handle=handle,parameters=["radius"])
        samples=[]
        for label,measure,capture in [("query","glow",False),("capture","radiant",True),("clear",None,False)]:
            args=dict(common,attachment=reader,capture=capture)
            if measure:args["measureDraw"]=measure
            sample=script(p,code,args)
            write(p.out/f"{profile}-{label}.json",sample)
            result=sample["profile"]
            stamp=sample["stamp"]
            observed=result["observed"]
            assert result["instance"]==instance and result["inputBuild"]==game["build"]
            assert result["inputRevision"]==game["revision"] and sample["source"]==game["source"]
            assert result["tick"]==stamp["tick"] and result["frame"]==stamp["gpuFrame"]
            assert sample["flow"]==1 and sample["handle"]==handle
            assert abs(observed["parameters"]["radius"]["value"]["value"][0]-.65)<1e-5
            assert all(q["customErrors"]==q["birthLimited"]==0 for q in observed["emitters"].values())
            assert result["counters"]["total"]["live"]==sum(q["live"] for q in observed["emitters"].values())
            optional=[s for s in result["graph"]["passes"] if s["name"].endswith(("Hits","Raw"))]
            assert len(optional)==8 and all(not s["executed"] and s["draw"]["submittedInstances"]==0 for s in optional)
            coverage=result["drawCoverage"]
            if measure:
                assert coverage["pass"]==measure and coverage["positiveWeight"]["pixels"]>0
                assert coverage["frame"]==stamp["gpuFrame"] and coverage["tick"]==stamp["tick"]
                assert coverage["positiveWeight"]["fragments"]<=coverage["depthPassed"]["fragments"]
            else:
                assert "unavailable" in coverage
            if capture:
                mask=coverage["image"]
                link=c("artifact.read",id=mask,bytes=1)["metadata"]
                assert link["output"]==sample["artifact"] and link["presentation"]["gpuFrame"]==stamp["gpuFrame"]
                save_image(p,f"{profile}-coverage.png",mask,coverage["sha256"])
                save_image(p,f"{profile}-color.png",sample["artifact"],link["color"])
            else:assert not coverage.get("image")
            samples.append(dict(label=label,stamp=stamp,coverage=coverage))
            print(profile,label,stamp["tick"],stamp["gpuFrame"],coverage.get("positiveWeight",{}).get("pixels"),flush=True)
            if label=="query":
                act("detach",attachment=reader)
                reader=act("attach",instance=instance)["attachment"]
        assert samples[-1]["stamp"]["gpuFrame"]>samples[0]["stamp"]["gpuFrame"]
        assert c("session.attach")["revision"]==p.rev
        write(p.out/f"{profile}-results.json",dict(build=game,profile=profile,instance=instance,samples=samples))
    finally:
        act("close",instance=instance)


if __name__=="__main__":
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("mode",choices=["stage","native","live"])
    ap.add_argument("package",type=Path)
    ap.add_argument("out",type=Path)
    ap.add_argument("profile",choices=["standard","compact","both"],nargs="?",default="standard")
    ap.add_argument("--engine",type=Path,help="Local development CLI when VFX_SDK is unset")
    args=ap.parse_args()
    p=Project(args.package,args.out,args.engine)
    if args.mode=="stage":stage(p)
    elif args.mode=="native":native(p)
    elif args.profile=="both":
        for profile in ("standard","compact"):live(p,profile)
    else:live(p,args.profile)
