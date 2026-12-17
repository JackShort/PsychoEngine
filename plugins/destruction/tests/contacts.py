"""Same-tick external contacts on one or two panels, in both source orders."""
from game import *
from bridge import block
import argparse
import math

def plates(together=False,scale=10.,floor=0.,reverse=False):
    width=3.6 if together else 1.42
    sections=[]
    anchors=[]
    joins=[]
    for k,x in enumerate([0] if together else [-1,1]):
        base=f"base{k}"
        tile=f"panel{k}"
        sections+=[block(base,[x,.25,0],[width,.5,.42]),
                   block(tile,[x,.93,0],[width,.86,.42])]
        joins.append(dict(id=f"join{k}",first=base,second=tile,normal=[0,1,0],
                          centre=[x,.5,0],area=.2))
        anchors.append(dict(group=base))
    if reverse:sections.reverse();joins.reverse()
    asset,_=prepare(dict(id="rack",regions=sections,anchors=anchors,joins=joins,material="stone"))
    b=binding(asset,mask=1,impulse_scale=scale,impact_radius=2.8,impact_floor=floor)
    return b

GAME="""
function step(f){
 const x=f.extension("destruction"),d=x.methods,s=f.state,t=f.tick
 const {target,revision,bonds}=collection,actors={}
 const swap=destructionStep(f,collection,actors,x)
 if(swap.changing)s.swaps.push({at:t,activated:swap.activated})
 s.info=d.inspect({target})
 s.links=Object.values(bonds).map(bond=>d.connection({target,bond}))
 while(s.cursor<s.info.sequence){
    const e=d.event({target,sequence:++s.cursor})
    if(e.kind===1||e.kind===5||e.kind===4||e.kind===2)s.events.push(e)
 }
 return {actors}
}
return {step}
"""
def sample(p,folder=None,together=False,scale=10.,floor=0.,reverse=False):
    b=plates(together,scale,floor,reverse)
    loads=[["copper",-1,2.5,"#ad6235"],["iron",1,5,"#647995"]]
    if reverse:loads.reverse()
    extra="""
for(const [id,x,mass,color] of LOADS){
 shape(id,[x,2.78,0],{kind:"box",size:[.32,.32,.32],color,bevel:.026},{
       Driver:{},Body:{kind:"dynamic",layer:1,mask:16,shape:{type:"box",
       halfExtents:[.16,.16,.16]},mass,restitution:0}})
}
""".replace("LOADS",json.dumps(loads))
    rev=world(p,b,GAME,extras=extra,state=dict(swaps=[],events=[],cursor=0),
              options=dict(eye=[2,2.2,5],focus=[0,1.25,0]))
    run=start(p,rev,folder)
    t=0
    rows={}
    for end in [1,25,29,30,31,32,33,34,35,37,40,46,52]:
        row=step(p,run,t,end)
        t=end
        row["owners"]=verify_owners(b,bodies(p,run))
        s=row["state"]
        if t==25:save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="pending")["snapshot"]
        rows[t]=row
    print("one" if together else "two",scale,floor,s["swaps"],
          [(e["kind"],e["tick"],round(e["input"],4)) for e in s["events"]],flush=True)
    print([(e["input"],e["weight"],e["retained"]) for e in s["links"]],flush=True)
    return b,rows,run,rev,save
def trial(p,folder,together=False,scale=10.,floor=0.,reverse=False):
    b,rows,run,rev,save=sample(p,folder,together,scale,floor,reverse)
    t=max(rows)
    status=rows[32]["state"]
    contacts=[e for e in status["events"] if e["kind"]==5 and e["tick"]==31]
    assert len(contacts)==2
    assert status["info"]["contacts"]==2
    assert rows[31]["owners"]==rows[32]["owners"]
    assert all(not link["failed"] for link in status["links"])
    joined={}
    # Check the solver's raw total and weighted application separately
    # against actual impulses observed by the core collision callbacks.
    eligible=[]
    for e in contacts:
        if e["input"]>floor and scale>0:eligible.append(e)
    for link in status["links"]:
        inputs=eligible if together else [c for c in eligible if c["point"][0]*link["point"][0]>0]
        total=sum((c["input"]-floor)*scale for c in inputs)
        applied=sum((c["input"]-floor)*scale*max(0,1-math.dist(
                    c["point"],link["point"])/2.8) for c in inputs)
        assert abs(total-link["input"])<.0001
        assert abs(applied-link["retained"])<.0001
        assert abs(total*link["weight"]-applied)<.0001
        assert link["pending"]==(applied>=link["threshold"])
        if inputs:assert link["cause"]==10 and link["at"]==31
        if link["pending"]:joined[link["edge"]]=applied
    assert status["info"]["impacts"]==len(eligible)
    assert status["info"]["loadedBonds"]==len(joined)
    assert not status["info"]["dropped"]
    assert rows[33]["state"]["info"]["pending"]==len(joined)
    s=rows[34]["state"]
    breaks=[e for e in s["events"] if e["kind"]==1]
    assert len(breaks)==len(joined)
    assert all(e["tick"]==33 and e["cause"]==10 for e in breaks)
    assert [e["bond"] for e in breaks]==sorted(e["bond"] for e in breaks)
    assert len(s["swaps"])==int(bool(joined))
    p.call("run.restore",run=run,snapshot=save,expectedTick=t,requestKey="rewind")
    t=25
    for end in [31,32,33,34,52]:
        assert step(p,run,t,end,key="again")["digest"]==rows[end]["digest"]
        t=end
    stop(p,run,t)
    if folder:route(p,folder,rev,list(rows.values()),dict(ids=list(b["actors"]),captures=[25,31,33,37,46]))
    return dict(contacts=contacts,links=status["links"],handoff=s["swaps"],ruptures=breaks)

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    reports={}
    for name,flags in [("separate",{}),("span",dict(together=True)),("reversed",dict(reverse=True)),
                       ("threshold",dict(floor=18.)),("bypass",dict(scale=0.))]:
        folder=args.out/name if args.out and name in ("separate","span") else None
        with gb.sandbox() as p:reports[name]=trial(p,folder,**flags)
    assert reports["separate"]==reports["reversed"]
    assert [len(r["ruptures"]) for r in reports.values()]==[2,1,2,1,0]
    if args.out:gb.write(args.out/"signals.json",reports)
    print("Simultaneous contacts, shared load, order, threshold and disabled passed")
