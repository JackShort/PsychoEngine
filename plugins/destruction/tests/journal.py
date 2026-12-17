"""Check a full one-tick fracture against the committed history, including IDs."""
from game import *
from cascade import network
from observe import observe
import argparse

CASE="""
function step(f){
 const x=f.extension("destruction"),d=x.methods,s=f.state,t=f.tick
 const {target,revision}=collection,actors={}
 destructionStep(f,collection,actors,x)
 if(t===3)d.apply("open",{target,revision,request:1,mode:3,amount:1,cause:691})
 if(t===5) {
    const status=d.inspect({target})
    s.events=[];s.pages=[]
    let after=0
    do {
       const page=d.events({target,after})
       if(page.missed||page.ahead||page.through!==status.sequence||page.oldest!==1)
           throw Error("Invalid event interval")
       s.pages.push(page.count)
       for(let i=0;i<page.count;i++){
          const row={available:true}
          for(const field of ["sequence","id","cosmetic","tick","kind","part","bond","point",
                              "cause","material","input","applied"])row[field]=page[field][i]
          if(row.sequence!==++after||row.tick!==4||row.cause!==691||row.cosmetic)
             throw Error("Incorrect event or cause")
          // State canonicalizes the serialized magnitude of tiny floats.
          // Keep the method's full wire precision for the independent check.
          row.point=row.point.map(n=>String(n))
          s.events.push(row)
       }
    }while(after<status.sequence)
    const tail=d.events({target,after})
    const ahead=d.events({target,after:after+1})
    if(tail.count||tail.ahead||ahead.count||!ahead.ahead)throw Error("Incorrect cursor handling")
 }
 return {actors}
}
return {step}
"""

def run(p,folder):
    b,_=network(mode="root",rate=96)
    cfg=b["controller"]
    revision=world(p,b,CASE,options=dict(eye=[1.8,3.2,9],focus=[0,1.92,0],fov=38))
    name=start(p,revision,folder)
    rows={}
    t=0
    for end in [1,3,4,5]:
        row=step(p,name,t,end)
        rows[end]=row
        t=end
    state=rows[5]["state"]
    assert state["pages"]==[32,32,32,31],state["pages"]
    events=state["events"]
    assert [e["kind"] for e in events]==[1]*96+[2]*31
    assert [e["bond"] for e in events[:96]]==sorted(cfg["bonds"].values())
    assert len({e["id"] for e in events})==127
    committed=[]
    for start_at in [0,96]:
        page=observe(p.call,name,cfg["target"],"events",after=start_at,limit=96)
        assert page["ok"] and page["through"]==127 and not page["missed"]
        committed+=page["rows"]
    assert len(committed)==127
    for item,witness in zip(committed,events):
        check_event(item,dict(witness,point=list(map(float,witness["point"]))))
    stop(p,name,5)
    print(len(committed),"events via",len(state["pages"]),"pure calls",flush=True)
    if folder:
        route(p,folder,revision,list(rows.values()),dict(ids=list(b["actors"]),captures=[1,4]))
        gb.write(folder/"journal.json",dict(events=committed,pages=state["pages"]))

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    with gb.sandbox() as p:run(p,args.out)
