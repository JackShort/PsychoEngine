"""Removal with installed structural dependencies and independent core controls."""
import argparse
from game import *

FIXTURE="""
begin("Silt", "Independent core controls",
  {sun:[-.6,.46,-.52],wind:.6,vegetation:0},
  {state:{ticks:0},sdk:{version:1},controls:{move:false,look:false}},
  [4.2,2.3,6.5],[0,.75,0],47,{form:"flat",water:"dry"})
entity("forge",[-1.3,.22,0],{Emitter:{kind:"embers",rate:68,color:"#ff8731",simulation:{
 capacity:42,lifetime:3,seed:74,velocity:[0,1.8,0],spread:[.51,.88,.62],radius:[.043,.02],
 acceleration:[0,-4.8,0],wind:.12,drag:.14,collision:{floor:.05,restitution:.65}}}})
shape("ball",[1.6,2.5,0],{kind:"sphere",size:[.8,.8,.8],color:"#b7814f",segments:24},
 {Driver:{},Body:{kind:"dynamic",shape:{type:"sphere",radius:.4},restitution:.36}})
shape("worker",[-2.6,.9,1.65],{kind:"box",size:[.4,1.55,.39],bevel:.075,color:"#487086"},
 {Driver:{},Body:{kind:"kinematic",shape:{type:"capsule",radius:.3,halfHeight:.6}}})
ops.push({op:"navigation.configure",value:{bounds:[-4,-3,4,3],cell:.5}})
return await assemble()
"""
CORE="""
function step(f) {
 const actors={}
 f.state.ticks=f.tick
 if(f.tick<=35)actors.worker={navigate:{to:[2.25,0,1.75],speed:3.8}}
 return {actors}
}
return {step}
"""
EXTENSION="""
 const x=f.extension("destruction")
 destructionStep(f,collection,actors,x)
 if(f.tick===7)x.methods.detach("break",{target:collection.target,revision:collection.revision,
                                    request:1,group:2,cause:90})
 f.state.active=x.methods.inspect({target:collection.target}).active
"""
def activate(p,b):
    head=assemble.install(p,["destruction"])
    controller=b["controller"]
    game="const collection="+json.dumps(controller,separators=(",",":"))+"\n"
    game+=(AUTHOR/"runtime.psy").read_text()+"\n"+CORE.replace(" return {actors}",EXTENSION+" return {actors}")
    for actor in b["actors"].values():
        actor["visual"]=dict(kind="box",size=[x*2 for x in actor["body"]["shape"]["halfExtents"]],
                              color="#b4936d")
    data=dict(target=controller["target"],actors=b["actors"],records=b["records"],source=game)
    code=(p.binary.parent/"examples/programs/lib/scene.psy").read_text()
    code+="\n"+(AUTHOR/"create.psy").read_text()+"""
ops.length=0
const wall=ctx.input
destructionCreate(wall)
ops.push(...destructionMount(wall),{op:"script.set",id:"game",source:wall.source})
return await assemble()
"""
    result=p.call("script.run",source=code,input=data,requestKey="active")["result"]
    assert result["revision"]!=head
    return result["revision"]


def uninstall(p,b,rev):
    # Remove only this fixture's dependencies. Other controls, bodies and
    # emitters are never reconstructed.
    actions=[dict(op="script.set",id="game",source="const installed={}\n"+CORE)]
    actions.extend(dict(op="remove",entity=k) for k in [*b["actors"],b["controller"]["target"]])
    unbound=p.call("scene.patch",base=rev,ops=actions,requestKey="unlink")["revision"]
    empty=p.call("plugin.package.remove",base=unbound,id="destruction",requestKey="remove")
    assert not p.call("plugin.inspect")["plugins"]
    assert not p.call("plugin.package.list")["count"]
    return empty["revision"]
def sample(p,b,rev,label,folder):
    active=label=="active"
    particles=p.call("particles.inspect",revision=rev,seconds=3.)
    assert particles["active"]==42 and particles["drops"]>0
    info=dict(active=particles["active"],drops=particles["drops"])
    build=None
    args=dict(revision=rev)
    if folder:
        stage=p.export(rev,tag=label)
        build=p.build
        web=folder/label/"web"
        shutil.copytree(stage,web)
        args=dict(build=build)
    run=p.call("run.start",**args,requestKey=label+"-play")["run"]
    checkpoints=[]
    t=0
    for end in [1,7,8,12,18,30,48,68]:
        row=step(p,run,t,end,key=label)
        t=end
        observed=bodies(p,run)
        assert set(observed)=={"worker","ball",*(b["actors"] if active else [])},list(observed)
        if active:verify_owners(b,observed)
        row["ball"]=observed["ball"]["translation"]
        row["worker"]=observed["worker"]["translation"]
        row["owners"]=sorted(k for k,a in observed.items() if a["enabled"])
        checkpoints.append(row)
    assert row["ball"][1]<1. and row["worker"][0]>-1.6,row
    if active:assert row["state"]["active"]==1
    check=p.call("play.inspect",run=run)
    assert bool(check.get("extensions"))==active
    nav=p.call("navigation.query",run=run,query=dict(type="route",**{"from":[-2.25,0.,-1.75],"to":[2.25,0.,-1.75]}))
    assert nav["reachable"] and nav.pop("run")==run and nav.pop("revision")==rev
    hits=p.call("physics.query",run=run,query=dict(type="ray",origin=[1.6,4,0],
                      direction=[0,-1,0],distance=6))["hits"]
    assert hits and hits[0]["id"]=="ball"
    p.call("run.stop",run=run,expectedTick=t,requestKey=label+"-stop")
    if folder:
        route(p,folder/label,rev,checkpoints,dict(active=active,ids=list(observed),captures=[8,18,68]))
    return dict(checkpoints=checkpoints,navigation=nav,physics=hits,particles=info,build=build)
def test(folder=None):
    records={}
    with gb.sandbox() as p:
        b=panel()
        rev=assemble.script(p,[],FIXTURE,CORE)
        for label in ["core","active","removed"]:
            if label=="active":
                rev=activate(p,b)
            if label=="removed":
                rev=uninstall(p,b,rev)
            records[label]=sample(p,b,rev,label,folder)
            print(label,records[label]["checkpoints"][-1]["digest"],records[label]["particles"],flush=True)
    if folder:gb.write(folder/"removal.json",records)
    for k,v in records["core"].items():
        assert v==records["removed"][k],(k,str(v)[:230],str(records["removed"][k])[:230])
    assert records["active"]["particles"]==records["core"]["particles"]
    return records


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--out",type=Path)
    test(args.parse_args().out)
