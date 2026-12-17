"""Carry a damaged assembly, including a staged handoff, across rebased cells."""
from game import *
import argparse
import math

GRID=dict(size=8,origins=dict(west=[2000000000,3,-1900000000],east=[2000000001,3,-1900000000]))

GAME="""
function step(f){
 const {target,revision}=collection,t=f.tick,x=f.extension("destruction"),s=f.state,d=x.methods
 const actors={},out={actors}
 const cfg=destructionRebase(f,collection,x,grid,s.cursor)
 const swap=destructionStep(f,cfg,actors,x)
 const bond=Object.values(collection.bonds)[0]
 if(t===3)d.apply("load",{target,revision,bond,amount:.12,cause:19,request:1})
 if(t===7)d.detach("split",{target,revision,bond,cause:240,request:2})
 if(t===112)d.restore("repair",{target,revision,request:3})
 if(moving&&[6,32,83,111].includes(t)){
   const to=f.level.id==="east"?"west":"east"
   out.level={to,leadTicks:2,carry:{entities:destructionRoster(cfg),extensions:["destruction"],
                 state:["cursor","swaps","logs"],camera:true,rebase:true}}
 }
 if(swap.changing)s.swaps++
 s.status=d.inspect({target})
 s.cell=f.level.id
 s.link=d.connection({target,bond})
 s.rest=x.read(target,"Collection").rest
 s.repair=f.results.repair||null
 s.lost=!!f.level.pending
 s.marker=f.level.refs.eastStone.status
 if(!f.level.pending&&f.level.entered!==t){
    s.logs=[]
    for(let k=1;k<=s.status.sequence;k++){
       const e=d.event({target,sequence:k})
       const point=destructionShift(e.point,f.level.id,grid.home,grid)
       s.logs.push([e.tick,e.kind,e.id,point])
    }
 }
 return out
}
return {step}
"""


def extras(b):
    names=[b["controller"]["target"],*b["actors"]]
    catalog=dict(version=1,initial="west",leadTicks=2,shared=["camera",*names],
                 references=["eastStone","westStone",*names],cells=dict(GRID,focus=names[0]),
                 scenes=dict(west=dict(roots=["westStone","deck"]),east=dict(roots=["eastStone"])))
    catalog["cells"]["collision"]=dict(tags=["standing"],margin=2,limit=2)
    return """
ops.push({op:"create",id:"deck",tags:["standing"],at:[0,-.25,0],components:{
 Body:{kind:"static",layer:1,shape:{type:"box",halfExtents:[3.6,.25,3]}},
 Visual:{kind:"box",size:[7.2,.5,6],color:"#84705e"}}})
shape("westStone",[0,.7,-2],{kind:"box",size:[1.6,1.4,.3],color:"#79664f"})
shape("eastStone",[-8,.7,-2],{kind:"box",size:[1.6,1.4,.3],color:"#5b7590"})
ops.push({op:"level.configure",value:CATALOG})
""".replace("CATALOG",json.dumps(catalog))
def observe(p,cross,out):
    b=panel("brick",mask=1,effects=dict(floor=0),body=dict(lockRotation=True))
    functions="const grid="+json.dumps(dict(GRID,home="west"))+",moving="+("true" if cross else "false")+"\n"
    functions+=(AUTHOR/"cells.psy").read_text()
    rev=world(p,b,GAME,extras=extras(b),functions=functions,state=dict(cursor={},swaps=0,logs=[]),
              terrain=dict(form="void",water="dry"))
    run=start(p,rev,out)
    t=0
    rows={}
    for end in [1,5,7,8,9,12,25,33,34,35,58,81,85,86,95,112,113,114,120]:
        row=step(p,run,t,end)
        t=end
        players=bodies(p,run)
        row["owners"]=verify_owners(b,players)
        cell=row["state"]["cell"]
        player=players["panel.pin1" if t<8 or t>=113 else "panel.piece2"]
        dx=GRID["size"] if cell=="east" else 0
        row["world"]=[player["translation"][0]+dx,*player["translation"][1:]]
        row["velocity"]=player["velocity"]
        row["sleeping"]=player["sleeping"]
        if t in [7,58,81,85,112,113]:
            print("Move" if cross else "Home",t,cell,row["world"],row["sleeping"],flush=True)
        if t==7:
            save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="pending")["snapshot"]
        rows[t]=row
    assert rows[t]["state"]["swaps"]==2
    assert rows[81]["sleeping"] and rows[85]["sleeping"]
    if cross:
        assert rows[8]["state"]["cell"]=="east" and rows[34]["state"]["cell"]=="west"
        assert rows[9]["state"]["rest"][0]==-GRID["size"] and rows[86]["state"]["rest"][0]==-GRID["size"]
        assert rows[9]["state"]["marker"]=="loaded" and rows[35]["state"]["marker"]=="unloaded"
        p.call("run.restore",run=run,snapshot=save,expectedTick=t,requestKey="rewind")
        t=7
        for end in [9,35,86,114,120]:
            sample=step(p,run,t,end,key="again")
            t=end
            assert sample["digest"]==rows[t]["digest"]
    stop(p,run,t)
    if out:route(p,out,rev,list(rows.values()),dict(ids=list(b["actors"]),captures=[7,9,35,86,114]))
    return rows
def check(folder=None):
    with gb.sandbox() as p:plain=observe(p,False,None)
    with gb.sandbox() as p:across=observe(p,True,folder)
    worst=0.
    for t,a in plain.items():
        b=across[t]
        assert a["owners"]==b["owners"] and a["sleeping"]==b["sleeping"]
        worst=max(worst,math.dist(a["world"],b["world"]),math.dist(a["velocity"],b["velocity"]))
        assert a["state"]["link"]==b["state"]["link"],t
        if t in [12,25,35,86,114,120]:
            x,y=a["state"]["logs"],b["state"]["logs"]
            assert len(x)==len(y)
            for e,f in zip(x,y):
                assert e[:3]==f[:3]
                worst=max(worst,math.dist(e[3],f[3]))
    assert worst<.00001,worst
    assert [e[1] for e in across[120]["state"]["logs"]].count(1)==1
    print("Four adjacent crossings and save replay passed",worst)
    if folder:gb.write(folder/"comparison.json",dict(grid=GRID,worst=worst,home=plain))


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--out",type=Path)
    check(args.parse_args().out)
