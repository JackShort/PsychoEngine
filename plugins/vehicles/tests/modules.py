"""Forces, power paths, ownership and capacity. All units are SI.

Run with python3 -B tests/modules.py. No development server is required.
"""
from pathlib import Path
import json
import math
from assembly import resolve
from dynamics import car, control, deck, fields, guestbuild, install, near, sample, FLAT, VOID, N


def command(method,t=1,target="rover",**args):
    return dict(tick=t,method=method,args=dict(target=target,**args))


def array(*rows):
    return [*rows]+[[0]*len(rows[0])]*(N-len(rows))


def tug(p):
    r=resolve(p,dict(preset="spacecraft"),"tug")
    assert r["ok"],r
    return dict(id="rover",at=[0,0,0],body=r["body"],components=r["components"])


def channels(left,right,t=1,**kw):
    return command("setChannels",t,mask=3,values=array([left,0],[right,0]),**kw)


def parts(r):
    scene=r["entities"]["rover"]
    return scene["body"],scene["components"]["Parts"]


def replies(r):
    return [m["result"] for m in r["methods"]]


def vacuum(p):
    c=tug(p)
    a=sample(p,60,c,calls=[channels(1,1)],terrain=VOID)
    b,m=parts(a)
    near(b["velocity"][2],-1,.001)
    near(math.hypot(*b["angularVelocity"]),0,1e-6)
    assert m["source"][:2]==[5,5] and m["force"][:2]==[[0,0,-500]]*2
    b1,m1=parts(sample(p,1,c,calls=[channels(0,1)],terrain=VOID))
    near(m1["moment"][1][1],500,.001)
    assert b1["angularVelocity"][1]>0
    return dict(bothMps=b["velocity"],bothRadps=b["angularVelocity"],
                rightMomentNm=m1["moment"][1],rightRadps=b1["angularVelocity"])


def hover(p):
    def unit(y=1.6,cap=25000,**kw):
        c=car(at=[0,y,0],mass=1000,setup=dict(count=0,aero=[0,0]),**kw)
        c["components"]["Parts"]=dict(count=1,kind=[6]+[0]*(N-1),axes=array([0,1,0]),
                tuning=array([1.3,21000,7400,cap]),extra=array([2,.1,0,0]),controls=array([1,0]))
        return c
    b,m=parts(sample(p,240,unit()))
    near(b["translation"][1],1.3,.002)
    near(m["force"][0][1],9810,1)
    _,low=parts(sample(p,1,unit(.7,13000)))
    assert low["force"][0]==[0,13000,0] and low["limit"][0]&4
    c=unit(1.5,velocity=[0,.4,0])
    platform=deck(kind="kinematic",velocity=[0,.4,0])
    b2,m2=parts(sample(p,120,c,platform,terrain=VOID))
    assert m2["available"][0]
    near(m2["velocity"][0][1],.4,1e-5)
    near(m2["state"][0][3],1.3,.015)
    ledge=deck()
    ledge["body"]["shape"]["halfExtents"]=[2,.2,2]
    fly=unit(1.5,velocity=[0,0,-4])
    _,over=parts(sample(p,20,fly,ledge,terrain=VOID))
    b3,past=parts(sample(p,48,fly,ledge,terrain=VOID))
    assert over["available"][0] and not past["available"][0] and past["limit"][0]&64
    assert past["force"][0]==[0]*3 and b3["velocity"][1]<-1
    _,denied=parts(sample(p,1,unit(1.5),deck(kind="dynamic"),terrain=VOID))
    assert denied["limit"][0]&128
    return dict(clearanceM=b["translation"][1],loadN=m["force"][0][1],cappedN=low["force"][0][1],
                speedMps=m2["velocity"][0],movingGapM=m2["state"][0][3],endHeightM=b2["translation"][1],
                beyondEdgeN=past["force"][0],fallMps=b3["velocity"][1],unsupportedReaction=denied["limit"][0])


def media(p):
    # A single submerged propeller. This synthetic source tests provider and
    # clock handling only. Actual water providers are exercised in marine/.
    c=car(at=[0,-.5,0],mass=1000,gravityScale=0,setup=dict(count=0,aero=[0,0]))
    c["components"]["Parts"]=dict(count=1,kind=[4]+[0]*(N-1),tuning=array([1600,0,.6,0]),
        extra=array([18,2400,.23,6]),controls=array([1,0]))
    def supply(t=1,y=0,stamp=None,source=4):
        return command("setMedium",t,id=0,stamp=t if stamp is None else stamp,water=True,
            provider=source,height=y,velocity=[0,0,-2],wetness=1)
    def screw(n,*cmds):
        return sample(p,n,c,terrain=VOID,calls=cmds)
    full=screw(2,supply(),command("part",2,id=1))
    prop=replies(full)[1]
    assert prop["provider"]==4 and prop["stamp"]==1 and prop["immersion"]==1
    assert prop["velocity"]==[0,0,-2] and prop["relative"]==[0,0,2]
    _,half=parts(screw(1,supply(y=-.5)))
    _,dry=parts(screw(1,supply(y=-.9)))
    _,expired=parts(screw(5,supply()))
    near(half["motion"][0][2],.5,1e-5)
    near(half["force"][0][2],.5*prop["force"][2],.01)
    assert dry["limit"][0]&2 and expired["limit"][0]&32
    assert dry["force"][0]==expired["force"][0]==[0]*3
    rejected=replies(screw(3,supply(1,stamp=2),supply(1,source=2),supply(2),supply(3,stamp=1)))
    assert [e["code"] for e in rejected]==[4,4,0,4]
    return dict(fullN=prop["force"],halfN=half["force"][0],dryN=dry["force"][0],
                expiredN=expired["force"][0],sourceTick=prop["stamp"],relativeMps=prop["relative"])


def transmission(explicit=True,layout="all",**kwargs):
    c=car(**kwargs)
    c["components"]["Ground"]={}
    if explicit:
        c["components"]["Drive"]={} if explicit is True else explicit
    if layout!="all":
        c["components"]["Vehicle"]["roles"]=[
           [int(i<2),int((i<2)==(layout=="front")),1 if i<2 else .68,int(i>=2)] for i in range(N)]
    return c


def gearbox(p):
    split={}
    for layout in ("front","rear","all"):
        _,v=fields(sample(p,60,transmission(layout=layout),calls=[control(1,1)]))
        torque=[row[0] for row in v["torques"][:4]]
        assert all((t>0)==(layout=="all" or ((i<2)==(layout=="front"))) for i,t in enumerate(torque))
        split[layout]=torque
    def sent(n,*actions,mode=True):
        result=sample(p,n,transmission(mode),calls=actions)
        _,v=fields(result)
        return v,result["entities"]["rover"]["components"]["Drive"]
    a,d=sent(420,control(1,1))
    assert d["gear"]>=3 and a["sequence"]>=2
    manual=[control(1,1),command("shift",120,gear=2)]
    start,d0=sent(120,*manual,mode=dict(automatic=False))
    done,d1=sent(132,*manual,mode=dict(automatic=False))
    assert (d0["gear"],d0["pendingGear"])==(1,2) and d1["gear"]==2
    assert start["torques"][0][0]==0 and done["torques"][0][0]>0
    reverse,dr=sent(140,command("shift",1,gear=-1),control(1,.6))
    neutral,dn=sent(150,command("shift",1,gear=0),control(1,1))
    assert dr["gear"]==-1 and reverse["speed"]<-4
    assert dn["gear"]==0 and abs(neutral["speed"])<.001 and neutral["motorRPM"]>1500
    rejected=sample(p,1,transmission(),calls=[control(1,-1)])
    assert replies(rejected)[0]["code"]==7
    arcade=sample(p,240,transmission({"model":3}),
                  calls=[control(1,1),control(120,.6,.6),command("telemetry",240)])
    telemetry=replies(arcade)[-1]
    assert not telemetry["rpmAvailable"] and telemetry["assisted"][3]>0
    return dict(torqueNm=split,automatic=a["events"][:a["sequence"]],manual=done["events"][0],
                reverseMps=reverse["speed"],neutralMps=neutral["speed"],
                arcadeAssist=telemetry["assisted"],arcadeRpmAvailable=telemetry["rpmAvailable"])


def edits(p):
    c=transmission(False)
    calls=[command("handover",1,to=2,at=4),control(2,1),control(4,-1),
           control(5,.5,owner=2),command("events",6,after=0)]
    interim=sample(p,4,c,calls=calls[:3])
    assert fields(interim)[1]["controls"]==[0]*4
    changed=sample(p,8,c,calls=calls)
    assert fields(changed)[1]["controls"]==[.5,0,0,0]
    assert [x["code"] for x in replies(changed)[:4]]==[0,0,2,0]
    handover=replies(changed)[-1]
    assert handover["kind"]==6 and handover["id"]==2 and handover["tick"]==4
    expired=sample(p,4,transmission(False,setup=dict(hold=2)),calls=[control(1,1)])
    assert fields(expired)[1]["controls"]==[0]*4
    def tune(t,v):
        return command("tune",t,id=1,wheel=True,field=1,value=v)
    edited=sample(p,4,c,calls=[tune(1,[.48,.27,39000,3200]),tune(2,[.5,.7,44000,2400])])
    assert [x["code"] for x in replies(edited)]==[0,6]
    assert [a[2] for a in fields(edited)[1]["struts"][:4]]==[39000,36500,36500,36500]
    # Logical removal without a spawned rigid body is useful for a removable
    # actuator. Physical separation has its own independent momentum fixture.
    remove=command("detach",100,id=1,wheel=True)
    duplicate=command("detach",101,id=1,wheel=True)
    dropped=sample(p,103,c,calls=[control(1,.3),remove,duplicate,
            command("events",102,after=0),command("events",102,after=1)])
    _,v=fields(dropped)
    ev=replies(dropped)
    assert v["contacts"]==3 and v["forces"][0]==[0]*4 and v["torques"][0]==[0]*4
    assert [m["code"] for m in ev[:3]]==[0,0,3]
    # Intentional removal is one event. Airborne loss belongs to active wheels.
    assert ev[3]["kind"]==4 and ev[3]["id"]==1 and ev[3]["tick"]==100
    assert v["sequence"]==1 and not ev[4]["found"] and not ev[3]["more"]
    tug1=tug(p)
    drop=command("detach",3,id=tug1["components"]["Parts"]["ids"][0],wheel=False)
    cut=sample(p,6,tug1,calls=[channels(1,1),drop,channels(1,.2,4)],terrain=VOID)
    mod=parts(cut)[1]
    assert mod["force"][0]==[0]*3 and mod["limit"][0]&16 and replies(cut)[-1]["code"]==3
    assert mod["controls"][1]==[1,0]
    return dict(transfer=handover,unchangedRateNpm=fields(edited)[1]["struts"][0][2],
                removed=ev[3:],detachedN=mod["force"][0],otherInput=mod["controls"][1])


def by_id(p):
    c=transmission(False)
    c["components"]["Ground"]["ids"]=[10*i+1 for i in range(N)]
    wet=command("setMedium",wheel=True,water=False,provider=2,id=11,stamp=1,wetness=.93,
                velocity=[2,0,0],height=0)
    result=sample(p,3,c,calls=[wet,command("wheel",3,index=1),
                      command("wheelById",3,id=11),command("wheelById",3,id=22)])
    _,ordinary,named,missing=replies(result)
    assert ordinary==named and named["found"] and named["loaded"]
    assert named["id"]==11 and named["provider"]==2 and named["stamp"]==1
    near(named["wetness"],.93,.0001)
    near(named["grip"],named["force"][3]/named["force"][2],.0001)
    assert not missing["found"] and not missing["active"] and missing["id"]==22
    expired=replies(sample(p,6,c,calls=[wet,command("wheelById",6,id=11)]))[-1]
    assert expired["provider"]==0 and expired["stamp"]==5 and expired["wetness"]==0
    assert expired["grip"]>named["grip"]
    return dict(id=named["id"],grip=named["grip"],source=named["provider"],tick=named["stamp"],
                fallbackGrip=expired["grip"],fallbackTick=expired["stamp"])


def fleet_rows(count,wheels):
    rows=[transmission(setup={"count":wheels},at=[4.5*j,.62757,0],mass=1450*wheels/4)
          for j in range(count)]
    for i,c in enumerate(rows):
        c["id"]="v"+str(i)
    return rows


def capacity(p):
    rows=fleet_rows(16,8)
    targets=[c["id"] for c in rows]
    def batch(ids):
        return dict(tick=1,method="fleet",args=dict(count=16,targets=ids,inputs=[[1,.4,0,0]]*16))
    active=sample(p,4,*rows,calls=[batch(targets),dict(tick=2,method="budget",args={})])
    budget=replies(active)[1]
    assert budget["withinBounds"] and budget["wheels"]==budget["probes"]==128
    for name in targets:
        v=fields(active,name)[1]
        assert v["contacts"]==8 and v["controls"][0]==1
    commands=[control(1,1,.4,name=name) for name in targets]
    individual=sample(p,4,*rows,calls=commands)
    assert active["entities"]==individual["entities"]
    fuel=[m["cost"]["fuel"] for m in individual["methods"]]
    reserve=sum(m["cost"]["fuelLimit"] for m in individual["methods"])
    assert reserve<1_000_000 and min(fuel)>0
    rejected=sample(p,1,*rows,calls=[batch([*targets[:15],targets[0]])])
    assert replies(rejected)[0]["code"]==1
    assert all(fields(rejected,name)[1]["controls"]==[0]*4 for name in targets)
    limits=[]
    for count,nw,status in [(16,9,14),(17,4,10)]:
        refusal=p.call("plugin.run",id="vehicles",case=dict(ticks=1,terrain=FLAT,
                  entities=fleet_rows(count,nw)),reject="guest step returned status "+str(status))
        limits.append(dict(vehicles=count,wheels=nw,count=count*nw,error=refusal["message"]))
    again=sample(p,4,*rows,calls=[batch(targets),dict(tick=2,method="budget",args={})])
    assert again["entities"]==active["entities"]
    return dict(budget=budget,hooks=active["hooks"][-1],rejected=limits,individualFuel=sum(fuel),
                individualReservation=reserve,batch=active["methods"][0]["cost"])


if __name__=="__main__":
    with guestbuild.sandbox() as p:
        install(p)
        result={f.__name__:f(p) for f in (vacuum,hover,media,gearbox,edits,by_id,capacity)}
        print(json.dumps(result,indent=2,allow_nan=False))
