"""Release only the cloth anchors attached to a newly separated body."""
from game import *
import runpy
import argparse

CLOTH=ROOT.parent/"cloth"

def rig(b,bar):
    kit=runpy.run_path(str(CLOTH/"examples/yard/assets.py"))
    source=kit["sheet"](6,4,1.8,1.3)
    pins=[]
    for i,name in enumerate(["left","right"]):
        verts=[f"{i*6}_0"] if not bar else source["groups"]["rail"][i*4:i*4+3]
        pins.append(dict(id=name,vertices=verts,
                         target=b["initialOwners"][i],transform=dict(offset=[.5-i,0,.15])))
    cooked=kit["prepare"](source,material=dict(preset="linen"),attachments=pins,
              fabric=dict(width=1.8,height=1.3,motif=2,kind=2,trim=[.9,.7,.25],
                          terrain=False,advection=0,climate=[0,0,0],wind=[-.26,0,.8]),
              solver=dict(iterations=3,substeps=2))
    mounts=[dict(body=pin["target"],attachment=cooked["ids"]["attachments"][pin["id"]],
                 target="flag",key="free"+pin["id"]) for pin in pins]
    return cooked["records"],mounts

GAME="""
function step(f){
 const actors={},s=f.state,d=f.extension("destruction"),c=f.extension("cloth").methods
 const {target,revision,bonds}=collection
 const swap=destructionStep(f,collection,actors,d)
 const actions=destructionReleaseAnchors(c,swap,mounts)
 if(actions.length)s.calls.push({actions,tick:f.tick})
 if(f.tick===15||f.tick===21)d.methods.detach("sever",{target,revision,bond:Object.values(bonds)[0],
                        request:1,cause:84})
 if(f.results.freeright)s.receipt=f.results.freeright
 if(f.tick>1){
   const [left,right]=mounts.map(({attachment,target})=>c.attachment({attachment,target}))
   const cloth=c.nodes({target:"flag"})
   s.report={left,right,pins:cloth.pinned.filter(Boolean).length,
           edge:cloth.positions[6],held:cloth.positions[0]}
 }
 return {actors}
}
return {step}
"""

def check(p,out,bar=False):
    pins=3 if bar else 1
    asset,_=prepare(dict(id="spar",material="wood",source=dict(kind="box",size=[2,.16,.15]),
              anchors=[dict(group="spar.slab0")],fracture=dict(pattern="planar",spacing=1.)))
    b=binding(asset,rest=[0,2.72,0],mask=1,effects=dict(floor=0))
    records,targets=rig(b,bar)
    helpers=(AUTHOR/"transfers.psy").read_text()+"\nconst mounts="+json.dumps(targets)+"\n"
    extras="""
entity("flag",[0,2.72,.15],{Driver:{}})
shape("mast",[-1.03,1.38,0],{kind:"box",size:[.083,2.76,.083],color:"#654532"})
"""
    rev=world(p,b,GAME,extras=extras,names=["cloth"],functions=helpers,state=dict(calls=[]),
              options=dict(eye=[1.9,1.7,4.6],focus=[0,1.4,0],fov=39),
              terrain=dict(form="flat",water="dry"),
              bindings=[dict(op="component.set",entity="flag",component="Extensions",
                             value=dict(cloth=records))])
    run=start(p,rev,out)
    t=0
    rows={}
    for end in [3,11,15,16,17,19,22,28,38,55,64,90]:
        row=step(p,run,t,end)
        t=end
        row["owners"]=verify_owners(b,bodies(p,run))
        s=row["state"]
        status=s["report"]
        print(t,status["pins"],status["edge"],status["held"],flush=True)
        rows[t]=row
        if t==15:save=p.call("run.snapshot",run=run,expectedTick=t,requestKey="pending")["snapshot"]
    assert len(s["calls"])==1 and s["calls"][0]["tick"]==16 and s["receipt"]["accepted"]
    assert len(s["calls"][0]["actions"])==1 and s["calls"][0]["actions"][0]==targets[1]
    for k,row in rows.items():
        frame=row["state"]["report"]
        assert frame["left"]["attached"] and frame["left"]["pinned"]==pins
        assert frame["right"]["attached"]==(k<=16)
        assert frame["pins"]==pins*(2 if k<=16 else 1)
        assert abs(frame["held"][1]-rows[15]["state"]["report"]["held"][1])<.001
    if not bar:assert status["edge"][1]<rows[15]["state"]["report"]["edge"][1]-.7
    else:assert rows[28]["state"]["report"]["edge"][1]<status["held"][1]
    p.call("run.restore",run=run,snapshot=save,expectedTick=t,requestKey="rewind")
    t=15
    for end in [16,17,28,55,90]:
        assert step(p,run,t,end,key="again")["digest"]==rows[end]["digest"]
        t=end
    stop(p,run,t)
    if out:route(p,out,rev,list(rows.values()),dict(ids=list(b["actors"]),captures=[11,17,28,38,55,90]))
    print("Selective unpin and replay passed",s["receipt"])

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--bar",action="store_true",help="Three eyelets per support")
    args=parser.parse_args()
    with gb.sandbox() as p:check(p,args.out,args.bar)
