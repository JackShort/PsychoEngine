"""Run one fixed cloth solve while the engine switches two model representations."""
from pathlib import Path
import argparse
import json
import shutil
from copy import deepcopy
from installed_mesh import gb, run
from mesh import prepare_lods
from fabric import prepare
from topology import FabricError
import assemble

SCENE="""
begin("Variable detail","Two projected cloth streams, one surface",
   {sun:[-.4,.5,-.7],vegetation:0,rain:0,clouds:.18},
   {sdk:{version:1},state:{},controls:{move:false,look:false}},
   [2.8,1.7,4.9],[0,1.5,0],45)
const current=await assemble()
const release=await call("plugin.package.install",{...ctx.input.releases[0],
          base:current.revision,requestKey:ctx.task+"/mount"})
return {revision:release.revision}
"""
GAME="""
function step(f) {
 const x=f.extension("cloth").methods
 if(f.tick>1) {
   const b=x.budget({target:"hanging"})
   f.state.mass=b.mass
   f.state.force=x.inspect({target:"hanging"}).reaction
 }
 return {camera:{eye:[1.3,1.55,4.35],target:[0,1.5,0],fov:42}}
}
return {step}
"""


def prepare_pair(fine,coarse):
    top=max(row["restPosition"][1] for row in fine["vertices"])
    rail=[row["streamIndex"] for row in fine["vertices"]
          if abs(row["restPosition"][1]-top)<.001]
    data=prepare_lods(fine,coarse,slot=1,selection=dict(groups={"rail":rail}),
        material={"preset":"cotton"},attachments=[dict(id="bar",group="rail")],
        solver=dict(iterations=1,substeps=1),fabric=dict(kind=2,width=2.4,height=1.8,
            terrain=False,wind=[.5,0,3.1],climate=[0,0,0],advection=0))
    report=data["report"]
    assert max(report["mapping"]["maxRestErrorM"],report["coarseMapping"]["maxRestErrorM"])<=.001
    assert data["records"]["Surface"]["vertices"]==49
    assert data["records"]["Render"]["vertices"]==79
    assert sorted(data["records"]["Scatter"]["map"][:79])==list(range(79))
    assert data["deformation"]["fine"]["first"]==512+30
    assert data["deformation"]["coarse"]["first"]==512
    assert data["report"]["streamVertices"]==79
    cases=[]
    for code,mutate in [
        ("lod.identity",lambda d:d["cooked"].update(pin="stale")),
        ("lod.capacity",lambda d:d.update(streamCount=512)),
        ("lod.rim",lambda d:d["vertices"][0]["restPosition"].__setitem__(2,.05)),
    ]:
        corrupt=deepcopy(coarse)
        mutate(corrupt)
        try:
            prepare_lods(fine,corrupt,slot=0)
        except FabricError as e:
            assert e.diagnostic["code"]==code,e.diagnostic
            cases.append(e.diagnostic)
        else:
            raise AssertionError(code)
    return data,cases


def prove(out):
    out.mkdir(exist_ok=True,parents=True)
    with gb.sandbox() as p:
        _,fine,coarse=run(p)
        asset,rejected=prepare_pair(fine,coarse)
        gb.write(out/"projection.json",{k:v for k,v in asset.items() if k!="records"})
        gb.write(out/"refused.json",rejected)
        revision=assemble.script(p,["cloth"],SCENE,GAME)
        visual=dict(kind="model",asset="mantle",deformation=asset["deformation"],
                    shading=dict(family="fabric",weight=.7,roughness=.42))
        components=dict(Driver={},Visual=visual,Extensions=dict(cloth=asset["records"]))
        scene=p.call("scene.patch",base=revision,requestKey="sheet-placement",ops=[
            dict(op="create",id="hanging",at=[0,2.4,0],components=components)])
        rev=scene["revision"]
        inspection=p.call("plugin.deformation.inspect",revision=rev,plugin="cloth")
        assert inspection["bound"]==1
        assert inspection["rows"][0]["binding"]==asset["deformation"]
        gb.write(out/"media.json",inspection)
        web=p.export(rev)
        shutil.copytree(web,out/"web")
        active=p.call("run.start",build=p.build,seat=0,requestKey="start")["run"]
        samples=[]
        t=0
        for at in (8,32,64):
            row=p.call("run.step",run=active,ticks=at-t,expectedTick=t,requestKey="at-"+str(at))
            assert row["tick"]==at,row
            t=at
            state=p.call("play.inspect",run=active)["state"]
            assert abs(state["mass"]-asset["report"]["massKg"])<1e-5,state
            samples.append(dict(digest=row["digest"],tick=at,state=state))
        p.call("run.stop",run=active,expectedTick=t,requestKey="done")
        gb.write(out/"lod.json",dict(build=p.build,spec=asset["deformation"],revision=rev,samples=samples))
        print(asset["report"]["coarseMapping"],samples[-1])


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("out",type=Path)
    prove(args.parse_args().out.resolve())
