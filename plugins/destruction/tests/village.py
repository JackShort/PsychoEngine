"""Move a prepared arch section onto another road. Reject an occupied repair."""
from game import *
import argparse


sys.path.insert(0,str(ROOT/"examples"))
from quay import village

EXTRAS="""
for(const x of [0,3]){
 shape(x===0?"southway":"quay",[x,-.22,0],
       {kind:"box",size:[2,.44,10],color:"#a08770",bevel:.025},
       {Body:{kind:"static",friction:.68,shape:{type:"box",halfExtents:[1,.22,5]}}})
 for(let i=0;i<10;i++){
   for(const side of [-1,1])shape("curb"+x+"b"+i+(side>0?"e":"w"),[x+side*.94,.005,-4.5+i],
       {kind:"box",size:[.094,.02,.91],color:"#d1ac75"})
 }
}
for(const x of [-1.4,4.4]){
 const id=x<0?"left":"right"
 shape(id+"base",[x,.16,0],{kind:"box",size:[1,.34,1.05],color:"#726151",bevel:.045})
 shape(id+"cap",[x,2.51,0],{kind:"box",size:[1.12,.26,1.06],color:"#d5ab62",bevel:.055})
}
shape("crown",[1.5,3.42,0],{kind:"box",size:[6.91,.2,1.2],color:"#d4b485",bevel:.044})
shape("courier",[.25,.9,-3.75],{kind:"box",size:[.53,1.8,.53],color:"#386396",bevel:.12},
      {Driver:{},Body:{kind:"kinematic",shape:{type:"capsule",radius:.3,halfHeight:.6}}})
ops.push({op:"navigation.configure",value:{bounds:[-1,-5,4,5],cell:.5}})
"""


GAME="""
function step(f){
 const s=f.state,t=f.tick,actors={}
 const {target,revision,groups}=collection
 const x=f.extension("destruction"),d=x.methods
 const change=destructionStep(f,collection,actors,x)
 const info=d.inspect({target,group:groups.seal})
 if(t===12)d.detach("release",{target,revision,request:1,group:groups.seal,cause:301})
 // Only this explicit, separately authorized impulse moves the obstacle.
 if(t===13)d.impulse("slide",{target,revision,request:2,group:groups.lower,
                             point:[0,.87,0],vector:[NEWTON_SECONDS,0,0]})
 if(t===175||t===293)d.restore(t===175?"blocked":"clear",
                         {target,revision,request:t,group:groups.seal})
 if(t>=70)actors.courier={navigate:{to:[.25,0,t>=189?3.75:.25],speed:3.5}}
 for(const id of ["release","slide","blocked","clear"])if(f.results[id])s[id]=f.results[id]
 s.events=s.events||[]
 while(s.events.length<info.sequence&&s.events.length<48){
    s.events.push(d.event({target,sequence:s.events.length+1}))
 }
 s.status=info
 s.swapped=change.changing
 s.hero=f.actors.courier.translation
 s.nav=f.actors.courier.navigation?.status||"idle"
 return {actors}
}
return {step}
"""


def scene(p,authored=False,speed=6.08):
    a,b=village()
    visuals=None
    if authored:
        from publish import publish
        materials=dict(limestone=dict(color="#d3c2a4"),keystone=dict(color="#c6a374"),
                       brick=dict(color="#994b32"),clay=dict(color="#a55338"))
        visuals=publish(p,a,b["publication"],materials=materials)["visuals"]
    game=GAME.replace("NEWTON_SECONDS",str(a["clusters"]["seal"]["physics"]["mass"]*speed))
    rev=world(p,b,game,extras=EXTRAS,visuals=visuals,
            options=dict(eye=[5.1,4.5,8.2],focus=[1.2,1,0]))
    return a,b,rev
def passage(p,run,x):
    query={"type":"route","from":[x,0,-1.25],"to":[x,0,1.25]}
    nav=p.call("navigation.query",run=run,query=query)
    ray=dict(type="ray",origin=[x,.58,-1.4],direction=[0,0,1],distance=2.8,
             filter=dict(layer=1,mask=16))
    hits=p.call("physics.query",run=run,query=ray)["hits"]
    return dict(path=nav["reachable"],colliders=[h["id"] for h in hits])


def exercise(out=None,authored=False,speed=6.08):
    with gb.sandbox() as p:
        a,b,rev=scene(p,authored,speed)
        run=start(p,rev,out)
        t=0
        rows=[]
        actor=next(k for k,v in b["actors"].items() if v["body"]["kind"]=="dynamic")
        for tick in [1,12,13,15,40,69,102,168,175,176,188,223,270,293,294,296,310]:
            row=step(p,run,t,tick)
            t=tick
            observed=bodies(p,run)
            row["owners"]=verify_owners(b,observed)
            row["hero"]=observed["courier"]["translation"]
            row["motion"]={actor:observed[actor]} if actor in row["owners"] else {}
            if tick in [1,12,13,69,102,168,176,270,293,294,310]:
                row["central"]=passage(p,run,.25)
                row["side"]=passage(p,run,3.25)
            s=row["state"]
            if tick in (1,12,13,69,270,293,294,310):
                open_gate=69<=tick<=293
                assert row["central"]["path"]==open_gate,(tick,row["central"])
                assert row["side"]["path"]!=open_gate,(tick,row["side"])
                assert bool(row["central"]["colliders"])!=open_gate
                assert bool(row["side"]["colliders"])==open_gate
            if tick in (168,175,176):
                assert abs(row["hero"][2]-.25)<.01
                row["links"]=p.call("play.actors",run=run,id="arch")["rows"][0]["extensions"]["destruction"]["Links"]
            if tick==168:
                snap=p.call("run.snapshot",run=run,expectedTick=t,requestKey="occupied")["snapshot"]
            assert len(row["owners"])==(4 if 13<=tick<294 else 5)
            rows.append(row)
        s=rows[-1]["state"]
        assert s["blocked"]==dict(accepted=False,code=8,effective=0,affected=0)
        assert s["clear"]==dict(accepted=True,code=0,effective=294,affected=2)
        assert s["release"]["accepted"] and s["slide"]["accepted"]
        indexed={r["tick"]:r for r in rows}
        for field in ["links","owners","motion"]:
            assert indexed[168][field]==indexed[175][field]==indexed[176][field],field
        assert abs(rows[-1]["hero"][2]-3.75)<.01
        assert len([e for e in s["events"] if e["kind"]==2])==1
        assert len([e for e in s["events"] if e["kind"]==3])==2
        p.call("run.restore",run=run,expectedTick=t,snapshot=snap,requestKey="retry")
        t=168
        for tick in [176,270,294,310]:
            resumed=step(p,run,t,tick,key="resume")
            assert resumed["digest"]==indexed[tick]["digest"]
            t=tick
        stop(p,run,t)
        if out:
            route(p,out,rev,rows,dict(ids=list(b["actors"]),captures=[1,13,40,69,168,223,293,294]))
        print("Village passed",s["blocked"],s["clear"],flush=True)
        return rows

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--authored",action="store_true")
    args=parser.parse_args()
    exercise(args.out,args.authored)
