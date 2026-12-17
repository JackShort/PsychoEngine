"""Deliver an impact after a pause in a real project and replay its Web export in Node."""
from pathlib import Path
import argparse
import subprocess

from birth import script
from project import Project, build, key, with_libraries, write
from response import design, prepare


SCENE="""// @use scene
field("play.sdk",{version:1,actorView:"none"})
field("play.state",{handle:0,spread:ctx.input.spread})
field("play.extensionRequirements",{vfx:{abi:2,input:true,methods:{
  play:"command",pause:"command",set:"command",resume:"command",
  queuedEvent:"query",stats:"query",particle:"query"
}}})
setting("Transform","translation",[0,.7,3])
setting("Camera","target",[0,.7,0])
ops.push({op:"terrain.configure",value:{form:"void",water:"dry"}},
    {op:"script.set",id:"game",source:ctx.input.gameplay})
return await call("scene.patch",{ops,base:ctx.revision,requestKey:ctx.task+"/stage"})
"""


GAME="""return {step(f){
  const m=f.extension("vfx").methods
  const state=f.state
  if(f.tick===1)m.play("start",{request:1,seed:31,position:[0,0,0],owner:null})
  if(f.results.start)state.handle=f.results.start.handle
  for(const name of ["start","hold","narrow","resume","later"]){
    if(f.results[name]&&f.results[name].status!==1)throw Error("command failed "+name)
  }
  if(f.tick===12)m.pause("hold",{handle:state.handle})
  if(f.tick===13)m.set("narrow",{handle:state.handle,param:state.spread,value:[.14,0,0,0]})
  if(f.tick===14)m.resume("resume",{handle:state.handle})
  if(f.tick===15)m.set("later",{handle:state.handle,param:state.spread,value:[.72,0,0,0]})
}}"""


def verify(p):
    prepare(p)
    d=design(p)
    effect=d["effect"]
    made=p.cook("create",dict(effect=effect))
    p.bind(made)
    scene=p.out/"response.psy"
    scene.write_text(SCENE)
    args=dict(gameplay=GAME,spread=made["report"]["parameters"][0]["key"])
    p.rev=script(p,with_libraries(scene),args)["revision"]
    c=p.client
    public=build(c,p.path,p.rev,c("plugin.inspect"))
    bid=public["build"]
    path="dist/"+bid
    c("export.web",build=bid,path=path,requestKey=key())
    write(p.out/"author.json",dict(**public,export=str(p.path/path),release=p.release))
    probes=p.cook("inspect",dict(effect=effect,events=1,emitters=["sparks"],particles=8))
    queries=probes["report"]["query"]["extensionQueries"]
    run=c("run.start",build=bid,seat=0,requestKey=key())["run"]
    t=0
    commits=[]
    try:
        for end in (1,10,11,12,13,14,15,30):
            step=c("run.step",run=run,expectedTick=t,ticks=end-t,requestKey=key())
            t=step["tick"]
            assert t==end
            q=c("play.inspect",run=run,extensionQueries=queries)["extensionQueries"]
            assert q["tick"]==end
            event,stats,*children=[row["value"] for row in q["rows"]]
            commits.append(dict(tick=t,digest=step["digest"],event=event,stats=stats,children=children))
            if 11<=end<=13:
                assert event["status"]==1 and event["emittedTick"]==11 and not stats["live"]
                assert event==dict(commits[2]["event"],tick=t)
            else:
                assert event["groups"]==0 and event["status"]==5
            if end>=14:
                assert stats["delivered"]==stats["live"]==8
                for i,row in enumerate(children):
                    assert row["born"]==14 and row["ordinal"]==i and row["attributes"][0]==6
                    assert row["origin"]==commits[5]["children"][i]["origin"]
                    if i==3:
                        assert row["origin"]==d["variant"]["result"]["position"]
                        assert row["origin"]!=d["trace"]["result"]["position"]
        seed=c("run.recording",run=run)["recording"]["seed"]
    finally:
        c("run.stop",run=run,expectedTick=t,requestKey=key())
    write(p.out/"native.json",dict(seed=seed,commits=commits))
    subprocess.run(["node",Path(__file__).with_suffix(".mjs"),p.out],check=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    args=parser.parse_args()
    verify(Project(args.package,args.out))
