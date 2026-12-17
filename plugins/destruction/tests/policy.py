"""Break two parts of one material and compare separate emission policies."""
from game import *
from solid import tag
import argparse
sys.path.insert(0,str(ROOT/"cook"))
from comparison import run as cook,suite,check

GAME="""
function step(f){
 const actors={},s=f.state,x=f.extension("destruction"),d=x.methods
 const {target,revision}=collection
 destructionStep(f,collection,actors,x)
 if(f.tick===3)d.cue("tap",{target,revision,request:1,point:[-1,2.2,0],
      part:FOOT,material:BRICK,cause:101})
 if(f.tick===9||f.tick===11)d.detach("open",{target,revision,request:2,
      bond:collection.bonds.lip,cause:102})
 if(f.results.tap)s.tap=f.results.tap
 if(f.results.open)s.open=f.results.open
 if(f.tick===1){
    s.defaultStyle=d.emission({target,material:BRICK})
    s.unknown=d.emission({target,material:0})
 }
 const status=d.inspect({target})
 while(s.hits.length<status.sequence){
    const sequence=s.hits.length+1,e=d.event({target,sequence})
    const {material,bond,part}=e
    const row=d.emission({target,material,bond,part})
    const flight=d.landings({target,sequence,wind:0})
    s.hits.push({tick:e.tick,source:e.id,kind:e.kind,part,bond,material,
                 style:row.style,count:row.count,chosen:row.source,specific:row.specific,
                 alive:flight.admitted})
 }
 s.stats=d.bursts({target})
 return {actors}
}
return {step}
"""

SCENE="""
shape("floor",[0,-.15,0],{kind:"box",color:"#455161",size:[12,.3,12]},
    {Body:staticBox([12,.3,12])})
"""
def exercise(out):
    spec=suite()["edge"]
    spec["effects"]=dict(physics=[.063,11,9.81,.25],launch=[0,1.,0,1.35],
        palette={"brick":dict(color="#984629",finish=[.73,.03,.0,.3])})
    files=cook("compile",source=spec)["files"]
    check(files)
    b=files["binding"]
    c=b["controller"]
    c["motion"]="query"
    target=c["target"]
    brick=tag("brick")
    foot=tag([target,"part","foot"])
    body=tag([target,"part","middle"])
    game=GAME.replace("FOOT",str(foot)).replace("BRICK",str(brick))
    with gb.sandbox() as p:
        options=dict(eye=[2.2,2.9,4.4],focus=[0,1.55,0],fov=37,
                     play=dict(sdk=dict(version=1,actorView="none")))
        rev=world(p,b,game,extras=SCENE,visuals={k:a["visual"] for k,a in b["actors"].items()},
                  options=options,state=dict(hits=[]))
        run=start(p,rev,out)
        rows=[]
        t=0
        for at in [1,3,4,8,9,10,11,12,20,26]:
            snap=step(p,run,t,at)
            t=at
            snap["owners"]=verify_owners(b,bodies(p,run))
            rows.append(snap)
            if at==9:
                saved=p.call("run.snapshot",run=run,expectedTick=t,requestKey="pending")["snapshot"]
        state=rows[-1]["state"]
        assert state["tap"]["accepted"] and state["open"]["accepted"]
        assert state["defaultStyle"]["available"] and not state["defaultStyle"]["specific"]
        assert not state["unknown"]["available"]
        hits=[item for item in state["hits"] if item["alive"]]
        contacts=[item for item in state["hits"] if item["kind"]==5]
        assert all(item["alive"]==0 for item in contacts),contacts
        assert [item["kind"] for item in hits]==[12,1,2],hits
        assert len(hits)==3 and all(e["specific"] and e["material"]==brick for e in hits),hits
        actual=[(e["chosen"],e["style"],e["count"],e["alive"]) for e in hits]
        assert actual==[(foot,5,5,5),(c["bonds"]["lip"],1,7,7),(body,3,3,3)],hits
        assert state["stats"]["allocated"]==15,state
        p.call("run.restore",run=run,expectedTick=t,snapshot=saved,requestKey="again")
        t=9
        for row in rows[5:]:
            after=step(p,run,t,row["tick"],key="resume")
            t=row["tick"]
            assert after["digest"]==row["digest"],(row,after)
        stop(p,run,t)
        if out:
            route(p,out,rev,rows,dict(ids=list(b["actors"]),captures=[1,4,10,12,20,26]))
            gb.write(out/"resolved.json",dict(material=brick,hits=hits,
                     rules=b["records"][target]["FragmentPolicy"]))
        print("Same material, separate fragments",actual)
        return rows


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    exercise(parser.parse_args().out)
