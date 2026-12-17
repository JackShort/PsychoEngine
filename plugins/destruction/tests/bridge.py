"""A disappearing navigation surface, staged release, rollback and saved replay."""
from game import *
import argparse
import json


def block(name,centre,size):
    return dict(id=name,source=dict(kind="box",centre=centre,size=size,material="timber"))


def join(name,a,b,x,y):
    return dict(id=name,first=a,second=b,centre=[x,y,0],normal=[1,0,0],area=.42)


def bridge():
    a,_=prepare(dict(id="bridge",material="wood",regions=[
        block("left",[-1.17,-.67,0],[.3,.31,1.8]),
        block("right",[1.17,-.67,0],[.3,.31,1.8]),
        block("span",[0,-.11,0],[1.99,.22,1.93]),
        block("brace",[0,-.37,0],[1.65,.3,1.4])],
        anchors=[dict(group="left"),dict(group="right")],
        joins=[join("west","left","span",-1.,-.14),
               join("east","span","right",1.,-.14),
               dict(id="cross",first="span",second="brace",centre=[0,-.22,0],
                    normal=[0,1,0],area=1.6)],
        clusters=[dict(id="panel",members=["span","brace"])],
        budgets=dict(releasesPerTick=1)))
    cfg=binding(a,pool=[["span"],["brace"],["span","brace"]],
              effects=dict(floor=-15.,launch=[.25,1.1,0,1.55]))
    return a,cfg


EXTRAS="""
for(const x of [-3.5,3.5]){
 shape(x<0?"west":"east",[x,-.25,0],
    {kind:"box",size:[5,.5,2],color:"#82766b"},
    {Body:{kind:"static",shape:{type:"box",halfExtents:[2.5,.25,1]}}})
}
shape("courier",[-4.25,.9,.25],{kind:"box",size:[.53,1.8,.53],color:"#98703d",bevel:.14},
  {Driver:{},Body:{kind:"kinematic",shape:{type:"capsule",radius:.3,halfHeight:.6}}})
ops.push({op:"navigation.configure",value:{bounds:[-6,-1,6,1],links:[
 {id:"crossing",kind:"platform",body:"SPAN",from:[-1.25,0,.25],to:[1.25,0,.25],width:2}
]}})
"""
GAME="""
function step(f){
 const actors={courier:{navigate:{to:[4.25,0,.25],speed:2.6}}},s=f.state
 const {target,revision,bonds,groups}=collection
 const x=f.extension("destruction"),d=x.methods
 const status=destructionStep(f,collection,actors,x)
 const info=d.inspect({target,group:groups.span})
 if(f.tick===12)d.detach("west",{target,revision,request:1,bond:bonds.west,cause:17})
 if(f.tick===50)d.detach("east",{target,revision,request:2,bond:bonds.east,cause:18})
 if(f.tick===72)d.detach("brace",{target,revision,request:3,bond:bonds.cross,cause:19})
 for(const id of ["west","east","brace"])if(f.results[id])s[id]=f.results[id]
 s.events=s.events||[]
 while(s.events.length<info.sequence&&s.events.length<30){
   s.events.push(d.event({target,sequence:s.events.length+1}))
 }
 s.status=info
 s.hero=f.actors.courier.translation
 s.nav=f.actors.courier.navigation?.status||"idle"
 s.link=f.actors.courier.navigation?.link||null
 s.switch=status.changing
 return {actors}
}
return {step}
"""
def scene(p,authored=False):
    a,b=bridge()
    deck=b["anchors"][b["keys"].index("span")]
    visuals=None
    if authored:
        from publish import publish
        visuals=publish(p,a,b["publication"])["visuals"]
    rev=world(p,b,GAME,extras=EXTRAS.replace("SPAN",deck),visuals=visuals,
              options=dict(eye=[3.8,3.2,7.7],focus=[-.2,-.65,0]))
    return a,b,rev


def route_query(p,run):
    return p.call("navigation.query",run=run,query=dict(type="route",actor="courier",to=[4.25,0,.25]))


def exercise(out=None,authored=False):
    with gb.sandbox() as p:
        a,b,rev=scene(p,authored)
        run=start(p,rev,out)
        t=0
        first=route_query(p,run)
        assert first["controllerVerified"] is False
        assert first["reachable"] and first["via"][0]["id"]=="crossing"
        rows=[]
        snap=None
        for tick in [1,12,13,14,30,49,50,51,52,69,72,73,74,90,124,167]:
            row=step(p,run,t,tick)
            t=tick
            observed=bodies(p,run)
            row["owners"]=verify_owners(b,observed)
            current=route_query(p,run)
            row["reachable"]=current["reachable"]
            row["support"]=observed["courier"]["translation"]
            assert current["reachable"]==(tick<51),(tick,current)
            assert observed["courier"]["translation"][0]<-1.28
            assert len(row["owners"])==(3 if 51<=tick<73 else 4)
            if tick in (13,50,51,74):
                check=p.call("navigation.query",run=run,
                    query=dict(type="routeCheck",ticket=first["ticket"]))
                row["previousTicket"]={k:check.get(k) for k in ("valid","reason","blocked","tick")}
                assert check["valid"]==(tick<51),check
                if tick>=51:
                    assert check["reason"]=="platformDisabled",check
            if tick in (14,52,74):
                assert row["state"]["status"]["attached"]==(tick<51)
            if tick==30:
                snap=p.call("run.snapshot",run=run,expectedTick=t,requestKey="save")["snapshot"]
            rows.append(row)
        events=rows[-1]["state"]["events"]
        breaks=[(event["tick"],event["cause"]) for event in events if event["kind"]==1]
        assert breaks==[(13,17),(51,18),(73,19)],events
        assert rows[-1]["state"]["nav"]=="blocked"
        p.call("run.restore",run=run,expectedTick=t,snapshot=snap,requestKey="restore")
        t=30
        for row in rows:
            tick=row["tick"]
            if tick>30:
                again=step(p,run,t,tick,key="repeat")
                assert again["digest"]==row["digest"],tick
                t=tick
        stop(p,run,t)
        if out:
            route(p,out,rev,rows,dict(ids=list(b["actors"]),captures=[1,13,51,69,74,90,124]))
        print("Bridge",breaks,"navigation blocked on 51, save at 30 reproduced all later checks")
        return rows

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--authored",action="store_true")
    args=parser.parse_args()
    exercise(args.out,args.authored)
