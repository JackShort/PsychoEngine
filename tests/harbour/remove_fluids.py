"""Compare pristine core controls with the same scene after a running gas volume is removed."""
from pathlib import Path
import argparse
import os
import json
import shutil
import sys

from compose import ROOT,gb,assemble
from suite import verify

BASE=gb.sdk_root()
sys.path.insert(0,str(BASE/"scripts"))
from author import with_libraries

CONTROL="""
function step(f){
  f.state.ticks=f.tick
  f.state.water=f.hits.pond||null
  // volume
  return {weather:{rain:.32,wind:1.42},
          queries:{pond:{type:"water",point:[2.2,-.21,-.2]}}}
}
return {step}
"""
VOLUME="""
  const m=f.extension("fluids").methods
  if(f.tick===1){
    m.create("room",{mode:3,solver:2,region:7,resolution:[4,4,4],center:[0,1.25,.45],
                    size:[1.45,1.5,1.25],initialConcentration:.7,initialHeat:1})
    m.material("still",{region:7,buoyancy:0,cooling:0,dissipation:0})
    m.radiator("stove",{region:7,enabled:true,ambientK:300,fullHeatK:1600,areaPerM3:.002,emissivity:.75})
  }
  if(f.tick===2){
    for(const name of ["room","still","stove"])if(!f.results[name].accepted)throw Error(name)
  }
  if(f.tick>1)f.state.light=m.radiation({region:7})
"""
def prepare(p):
    source=with_libraries(BASE/"tests/fixtures/particles.psy")
    return p.call("script.run",source=source,input=dict(gameplay=CONTROL),
                  requestKey="fixture")["result"]["revision"]
def change(p, revision, script, tag):
    ops=[dict(op="script.set",id="game",source=script)]
    return p.call("scene.patch",base=revision,ops=ops,requestKey=tag)["revision"]

def measure(p, rev, folder, name):
    active=name=="active"
    inventory=p.call("plugin.inspect")
    assert not inventory["providers"]
    assert [r["id"] for r in inventory["plugins"]]==(["fluids"] if active else [])
    source=p.call("particles.inspect",revision=rev,seconds=4)
    particles={k:source[k] for k in ("active","drops")}
    assert particles==dict(active=256,drops=272)
    args=dict(revision=rev)
    sky=p.call("sky.inspect",**args,seconds=2,directions=[[0,1,0]])
    water=p.call("water.sample",**args,tick=120,points=[[2.2,0,-.2]])
    for record in (sky,water):
        record.pop("revision",None)
    d=p.export(rev,tag=name)
    web=folder/name/"web"
    shutil.copytree(d,web)
    manifest={str(f.relative_to(web)):gb.sha(f.read_bytes()) for f in sorted(web.rglob("*")) if f.is_file()}
    run=p.call("run.start",build=p.build,requestKey=name)["run"]
    tick=0
    rows=[]
    for t in (2,17,48,91,162):
        data=p.call("run.step",run=run,ticks=t-tick,expectedTick=tick,requestKey=name+str(t))
        assert data["tick"]==t,data.get("error")
        tick=t
        s=p.call("play.inspect",run=run)["state"]
        assert s["ticks"]==t and s["water"]["height"]>-.05
        if active:
            assert s["light"]["published"] and s["light"]["lumens"]>0
        rows.append(dict(tick=t,digest=data["digest"],state=s))
    p.call("run.stop",run=run,expectedTick=tick,requestKey=name+"stop")
    report=dict(build=p.build,particles=particles,files=manifest,rows=rows,water=water,sky=sky)
    gb.write(folder/name/"control.json",report)
    print(name,p.build,len(manifest),rows[-1]["digest"],flush=True)
    return report


def compare(folder,pin):
    folder.mkdir(parents=True,exist_ok=False)
    sdk=verify(BASE,pin)
    with gb.sandbox() as p:
        pristine=measure(p,prepare(p),folder,"core")
    with gb.sandbox() as p:
        prepare(p)
        lock=assemble.package_inputs(p,"fluids")
        assert "lights.write" in lock["allow"]["fluids"]
        installed=assemble.install(p,["fluids"])
        rev=change(p,installed,CONTROL.replace("// volume",VOLUME),"volume")
        hot=measure(p,rev,folder,"active")
        assert hot["build"]!=pristine["build"]
        unbound=change(p,rev,CONTROL,"unlink")
        after=p.call("plugin.package.remove",base=unbound,id="fluids",requestKey="remove")["revision"]
        assert p.call("plugin.package.list")["count"]==0 and not p.call("plugin.tools")["rows"]
        clean=measure(p,after,folder,"removed")
    different=[k for k in pristine if pristine[k]!=clean[k]]
    if different:
        raise AssertionError("Core controls changed on removal "+str(different))
    assert pristine["particles"]==hot["particles"] and pristine["water"]==hot["water"]
    assert sdk==verify(BASE,pin)
    summary=dict(sdk=sdk,sha256=lock["sha256"],files=len(clean["files"]),steps=len(clean["rows"]),
                 matched=sorted(pristine),released=clean["build"],active=hot["build"])
    gb.write(folder/"verified.json",summary)
    print("PASS",summary)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("folder",type=Path)
    cli.add_argument("--pin",required=True)
    args=cli.parse_args()
    compare(args.folder.resolve(),args.pin)
