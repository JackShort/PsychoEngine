"""A physical gate hands off a confirmed opening to the separate Fluids plugin."""
from game import *
import argparse


CODE="""
function step(f){
 const {target,revision}=collection,actions={},s=f.state
 const extension=f.extension("destruction")
 destructionStep(f,collection,actions,extension)
 if(f.tick===18 || f.tick===26)
    extension.methods.detach("slide",{target,revision,request:1,group:1,cause:214})
 if(f.results.slide)s.ack=f.results.slide
 const panel=f.actors["gate.piece1"]
 s.bottom=panel.translation[1]-1
 s.clear=panel.enabled&&s.bottom< -2.01
 if(f.tick<=18 || s.clear)releaseGate(f)
 if(s.open && f.tick===46){
    const m=f.extension("fluids").methods
    const payload={source:1,destination:2,gate:7,event:s.transferId,
                   stamp:s.gateEvent.tick,volume:0,spill:!!s.gateSpill}
    m.release("repeatTransfer",payload)
    m.release("wrongStamp",{...payload,stamp:payload.stamp+1})
    m.release("wrongVolume",{...payload,volume:1})
    m.release("wrongPolicy",{...payload,spill:!payload.spill})
    m.release("wrongGate",{...payload,gate:8})
 }
 for(const name of ["repeatTransfer","wrongStamp","wrongVolume","wrongPolicy","wrongGate"]){
   const answer=f.results[name]
   if(answer)s[name]=answer
 }
 s.events=extension.methods.inspect({target}).sequence
 return {actors:actions}
}
return {step}
"""
ENV="""
for(const z of [-1.08,1.08]){
 shape(z<0?"front":"back",[0,.4,z],{kind:"box",size:[4.5,.8,.12],color:"#524944"})
}
for(const x of [-1.1,1.1]){
 shape(x<0?"left":"right",[x,-.05,0],{kind:"box",size:[2,.1,2],color:"#70726b"})
 shape(x<0?"west":"east",[x*2,.7,0],{kind:"box",size:[.15,1.4,2.25],color:"#4a4848"})
}
"""

def build_gate():
    a,_=prepare(dict(id="plate",source=dict(kind="box",size=[.22,2.,2.]),
                     material="metal",anchors=[dict(group="plate")]))
    b=binding(a,target="gate",rest=[0,1.,0],body=dict(terrain=False,gravityScale=4.))
    return a,b


def test(out=None,*,spill=False):
    a,b=build_gate()
    gate=(ROOT.parent/"fluids/examples/gate.psy").read_text()
    with gb.sandbox() as p:
        rev=world(p,b,CODE,names=["fluids"],extras=ENV,functions=gate,
              state=dict(live=True,gatePart=a["parts"]["plate"]["key"],
                         gateFill=7 if spill else 0,gateSpill=spill))
        run=start(p,rev,out)
        rows=[]
        t=0
        saved={}
        for tick in [1,2,16,18,19,20,26,27,32,37,39,40,41,42,46,47,56,80]:
            row=step(p,run,t,tick)
            t=tick
            if tick in (18,39,42):
                saved[tick]=p.call("run.snapshot",run=run,expectedTick=tick,
                    requestKey="save-"+str(tick))["snapshot"]
            observed=bodies(p,run)
            row["owners"]=verify_owners(b,observed)
            hits=p.call("physics.query",run=run,query=dict(type="ray",origin=[-.7,.005,0],
                         direction=[1,0,0],distance=1.4))["hits"]
            row["blocked"]=bool(hits)
            s=row["state"]
            assert not s.get("fluidFailure"),s
            assert not (s.get("open") and hits)
            assert len(row["owners"])==1
            rows.append(row)
        replay=[]
        for start_at,snap in reversed(list(saved.items())):
            p.call("run.restore",run=run,expectedTick=t,snapshot=snap,
                   requestKey="restore-"+str(start_at))
            t=start_at
            for old in rows:
                if old["tick"]<=t:continue
                resumed=step(p,run,t,old["tick"],key=f"retry-{start_at}-")
                t=old["tick"]
                assert old["digest"]==resumed["digest"] and old["state"]==resumed["state"]
                replay.append(dict(start=start_at,tick=t,digest=resumed["digest"]))
        stop(p,run,t)
        print("Gate",s["gateEvent"],s["receipt"],flush=True)
        assert s["gateEvent"]["cause"]==214
        r=s["receipt"]
        assert r["event"]==s["transferId"] and r["duplicates"]==1 and r["stamp"]==19
        assert s["repeatTransfer"]["accepted"] and not s["wrongStamp"]["accepted"]
        for key in ["wrongGate","wrongVolume","wrongPolicy"]:
            assert not s[key]["accepted"],s[key]
        assert abs(r["debited"]-r["credited"]-r["spill"])<1.e-6,r
        assert abs(r["debited"]-2)<2.e-6 and abs(r["spill"]-int(spill))<2.e-6,r
        assert abs(s["receiver"]["contained"]-(8 if spill else 2))<3.e-6
        assert s["source"]["contained"]==0
        assert abs(s["source"]["transferOut"]-r["debited"])<1.e-6
        assert abs(s["receiver"]["transferIn"]-r["credited"])<1.e-6
        assert all(not row["state"].get("open") for row in rows if row["blocked"])
        assert s["open"] and s["gateEvent"]["tick"]==19 and s["ack"]["accepted"]
        assert s["gateEvent"]["part"]==a["parts"]["plate"]["key"]
        if out:
            gb.write(out/"restored.json",replay)
            route(p,out,rev,rows,dict(ids=list(b["actors"]),captures=[2,19,32,42,80]))
    return rows

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out",type=Path)
    p.add_argument("--spill",action="store_true")
    args=p.parse_args()
    test(args.out,spill=args.spill)
