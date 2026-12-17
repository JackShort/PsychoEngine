"""A paused, modified stand survives two cell changes. Exercise overflow too."""
from habitat import Path, ROOT, guestbuild, save
from build import PERMISSIONS
import argparse

SCENE=r"""
const play={state:{samples:{}},controls:{move:false,look:false,actions:[]},sdk:{version:1}}
const ops=Object.entries(play).map(([k,v])=>({op:"game.set",field:"play."+k,value:v}))
ops.push({op:"terrain.configure",value:{form:"flat",water:"dry"}},
  {op:"create",id:"focus",at:[0,2,0],components:{Driver:{},Visual:{kind:"sphere"}}})
const samples=[],refs=[]
for(const [j,key] of ["hill","lake","moor"].entries()){
  const ids=[]
  for(let i=0;i<(j===2?1:ctx.input.count);i++){
    const id=key+i,x=(i%12)*4,z=Math.floor(i/12)*4
    ids.push(id)
    if(i===0||i===ctx.input.count-1)refs.push(id)
    ops.push({op:"create",id,tags:[key],at:[x,0,z],components:{
      Extensions:{vegetation:{Plot:{stable:1000+j*500+i,guild:j+1,initial:.62}}}
    }})
  }
  samples.push([ids[0],ids[ids.length-1]])
}
const src="const rows="+JSON.stringify(samples)+"\n"+`
function step(f){
 const s=f.state,m=f.extension("vegetation").methods
 const out={state:s}
 if(f.tick===1)m.calendar("site",{day:151,days:6,interval:1})
 if(f.tick===2){
    m.disturb("trample",{center:[0,0],radius:3,amount:.27})
    m.sow("sow",{center:[0,0],radius:2,amount:.94,guild:4})
 }
 if(f.tick===4)m.calendar("pause",{day:163,days:0,interval:1})
 if(f.tick===6||f.tick===12||f.tick===18){
    out.level={to:f.tick===6?"lake":f.tick===12?"hill":"moor",
               carry:{extensions:["vegetation"],state:["samples"]}}
 }
 if([2,6,12,18,24].includes(f.tick)){
    const ids=rows[["hill","lake","moor"].indexOf(f.level.id)]
    s.samples[f.tick]={records:m.progress({}),cell:f.level.id,
      plants:ids.map(plot=>[m.phenotype({plot}),m.plant({plot})])}
 }
 return out
}
return {step}
`
ops.push({op:"script.set",id:"game",source:src})
ops.push({op:"level.configure",value:{
  version:1,initial:"hill",leadTicks:2,shared:["camera","focus"],references:refs,
  scenes:{hill:{tags:["hill"]},lake:{tags:["lake"]},moor:{tags:["moor"]}},
  cells:{size:64,focus:"focus",origins:{hill:[0,0,0],lake:[1,0,0],moor:[2,0,0]}}
}})
return (await call("scene.patch",{base:ctx.revision,ops,requestKey:ctx.task+"/edits"})).revision
"""

def run(folder,count):
    folder.mkdir(parents=True)
    p=guestbuild.Project(folder,"dormancy")
    p.call("plugin.package.install",base=p.base,path=str(ROOT),
           allow={"vegetation":sorted(PERMISSIONS)},requestKey="install")
    rev=p.call("script.run",source=SCENE,input=dict(count=count),requestKey="cells")["result"]
    r=p.call("run.start",revision=rev,seat=0,requestKey="start")["run"]
    first=p.call("run.step",run=r,expectedTick=0,ticks=12,requestKey="travel")
    assert first["tick"]==12,first.get("failure")
    snap=p.call("run.snapshot",run=r,expectedTick=12,requestKey="save")["snapshot"]
    step=p.call("run.step",run=r,expectedTick=12,ticks=6,requestKey="back")
    assert step["tick"]==18,step.get("failure")
    samples=p.call("play.inspect",run=r)["state"]["samples"]
    save(folder/"travel.json",dict(revision=rev,samples=samples,digest=step["digest"]))
    start,before,away,back=[samples[str(t)] for t in (2,6,12,18)]
    assert before["plants"][0][1]["seedBank"][3]>.5
    assert before["plants"][0][1]["health"]<start["plants"][0][1]["health"]
    assert before["plants"][0][0]["ageDays"]>start["plants"][0][0]["ageDays"]
    assert away["plants"][0][0]["stable"]==1500
    for row in (before,away,back):
        assert row["records"]["paused"] and row["records"]["elapsedDays"]==12
    for (a,c),(b,d) in zip(before["plants"],back["plants"]):
        assert {**a,"tick":b["tick"]}==b and c==d,(a,b,c,d)
    assert before["records"]["dormant"]==0
    assert away["records"]["dormant"]==back["records"]["dormant"]==count
    p.call("run.restore",run=r,expectedTick=18,snapshot=snap,requestKey="rewind")
    repeat=p.call("run.step",run=r,expectedTick=12,ticks=6,requestKey="replay")
    assert step["digest"]==repeat["digest"]
    assert p.call("play.inspect",run=r)["state"]["samples"]==samples
    step=p.call("run.step",run=r,expectedTick=18,ticks=6,requestKey="moor")
    if count==128:
        assert step["tick"]==step["failure"]["lastValidTick"]==19
        assert "returned status 25" in step["failure"]["message"]
        assert p.call("play.inspect",run=r)["state"]["samples"]==samples
    else:
        assert step["tick"]==24
        new=p.call("play.inspect",run=r)["state"]["samples"]["24"]
        assert new["plants"][0][0]["stable"]==2000
        assert new["records"]["dormant"]==2*count
    print(count,step["tick"],step.get("failure"))
    save(folder/"moor.json",step)

if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("out",type=Path)
    folder=ap.parse_args().out.resolve()
    for size in (3,128):
        run(folder/str(size),size)
