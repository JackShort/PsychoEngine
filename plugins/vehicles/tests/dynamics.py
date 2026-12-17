"""Quantitative guest regressions using public package and physics calls."""
import hashlib
import json
import math
from pathlib import Path
import sys

sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from build import ROOT, LIMITS, guestbuild, install, N

FLAT = {"form":"flat","water":"dry"}
VOID = {"form":"void","water":"dry"}
HEIGHT = .365+.48-.12-1450*9.81/(4*36500)


def car(name="rover",at=(0,HEIGHT,0),setup=None,rotation=(0,0,0,1),mass=1450,**values):
    body = dict(canSleep=False,mass=mass,shape={"type":"box","halfExtents":[.88,.30,1.9]},**values)
    return dict(id=name,at=at,rotation=rotation,components={"Vehicle":setup or {}},body=body)


def deck(kind="static",grip=1.,belt=(0,0,0),angle=0,velocity=(0,0,0),reaction=False,**extra):
    road = dict(grip=grip,material=7,belt=belt,reaction=reaction)
    body = dict(kind=kind,velocity=velocity,mass=25000,terrain=False,
                shape=dict(type="box",halfExtents=[6,.2,60]),**extra)
    return dict(id="deck",at=[0,0,0],rotation=[math.sin(angle/2),0,0,math.cos(angle/2)],
                body=body,components={"Road":road})


def control(t,throttle=0,steer=0,brake=0,park=0,name="rover",**kwargs):
    return dict(tick=t,method="drive",
                args=dict(target=name,throttle=throttle,steer=steer,brake=brake,park=park,**kwargs))


def near(x,y,tolerance):
    assert abs(x-y)<=tolerance,(x,y,tolerance)


def validate(v,active=(1<<N)-1):
    for i in range(v["count"]):
        if not active & (1<<i):
            assert not v["support"][i] and not any(v["wheels"][i])
            assert not any(v["forces"][i]) and not any(v["torques"][i])
            continue
        x,y,n,capacity=v["forces"][i]
        use=v["torques"][i][3]
        force=math.hypot(x,y)
        assert 0<=n and force<=capacity+.004 and 0<=use<=1.00001,v
        near(use,force/capacity if capacity else 0,2e-6)
        length,steer,spin,phase=v["wheels"][i]
        rest,travel,_,_=v["struts"][i]
        assert rest-travel-1e-5<=length<=rest+1e-5 and abs(phase)<=math.tau+1e-6
        if n>0:
            near(math.hypot(*v["normals"][i]),1,1e-5)
        assert math.isfinite(spin) and math.isfinite(steer)


def sample(p,n,*entities,calls=(),terrain=FLAT,rain=0):
    case=dict(ticks=n,seed=17,terrain=terrain,environment={"rain":rain},
              calls=calls,entities=entities or [car()])
    report=p.call("plugin.run",id="vehicles",case=case)["report"]
    assert report["tick"]==n,report
    for e in report["entities"].values():
        v=e.get("components",{}).get("Vehicle")
        if v and v["ready"]:
            validate(v,e["components"].get("Ground",{}).get("active",(1<<N)-1))
    return report


def fields(report,name="rover"):
    row=report["entities"][name]
    return row["body"],row["components"]["Vehicle"]


def suspension(p):
    results={}
    for name,mass,rate in [("stock",1450,36500),("loaded",2000,36500),("stiff",1450,54000)]:
        shape={"struts":[[.48,.27,rate,3200]]*N}
        b,v=fields(sample(p,360,car(mass=mass,setup=shape)))
        y=.365+.48-.12-mass*9.81/(4*rate)
        near(b["translation"][1],y,2e-5)
        near(sum(f[2] for f in v["forces"]),mass*9.81,1)
        assert v["contacts"]==4 and max(map(abs,b["velocity"]))<=.0002
        results[name]=dict(heightM=b["translation"][1],analyticM=y,
                           loadN=v["forces"][0][2],springNpm=rate)
    _,a=fields(sample(p,12,car(at=(0,3,0)),calls=[control(1,1)]))
    assert a["contacts"]==0 and a["wheels"][0][2]>40 and a["speed"]==0
    b,v=fields(sample(p,240,car(at=(0,2.52,0))))
    near(b["translation"][1],HEIGHT,2e-5)
    assert abs(b["velocity"][1])<.0002
    results["drop"]=dict(heightM=b["translation"][1],verticalMps=b["velocity"][1])
    results["airborne"]=dict(contacts=a["contacts"],wheelRadps=a["wheels"][0][2],
                               forwardMps=a["speed"])
    return results


def drive(p):
    go=[control(1,1)]
    r=sample(p,120,calls=go)
    _,s=fields(r)
    b,v=fields(sample(p,600,calls=go))
    assert 10<s["speed"]<12 and 37<v["speed"]<42
    assert v["downforce"]>100 and v["drag"][2]>500
    near(v["driveKW"],170*.93,.01)
    assert b["translation"][2]<-220 and abs(b["translation"][0])<.0001
    assert abs(b["angularVelocity"][1])<1e-6
    assert s["forces"][2][2]>1.55*s["forces"][0][2]
    _,reverse=fields(sample(p,120,calls=[control(1,-.5)]))
    assert reverse["speed"]<-5 and reverse["wheels"][0][2]<0
    stop=[control(1,1),control(180,brake=1)]
    initial,_=fields(sample(p,179,calls=go))
    _,braking=fields(sample(p,215,calls=stop))
    _,locked=fields(sample(p,215,car(setup={"abs":0}),calls=stop))
    held,vh=fields(sample(p,450,calls=stop))
    late,_=fields(sample(p,600,calls=stop))
    near(held["translation"][2],late["translation"][2],.001)
    distance=initial["translation"][2]-held["translation"][2]
    assert 11<distance<16 and abs(vh["speed"])<.001
    assert braking["forces"][0][2]>2.5*braking["forces"][2][2]
    assert abs(braking["slip"][0][0])<.15 and locked["slip"][0][0]<-.98
    _,park=fields(sample(p,150,calls=[*go,control(120,park=1)]))
    assert abs(park["wheels"][2][2])<.001 and abs(park["wheels"][0][2])>10
    return dict(first2sMps=s["speed"],speed10sMps=v["speed"],distance10sM=-b["translation"][2],
                lateralDriftM=b["translation"][0],powerKW=v["driveKW"],reverseMps=reverse["speed"],
                brakingM=distance,absSlip=braking["slip"][0][0],lockedSlip=locked["slip"][0][0],
                parkedAxleRadps=park["wheels"][2][2],cornerLoadsN=[w[2] for w in s["forces"][:4]],
                cost=r["hooks"][-1]["prePhysics"])


def handling(p):
    def turn(sign=1,setup=None):
        result=sample(p,240,car(setup=setup),calls=[control(1,1),control(120,.35,.6*sign)])
        return fields(result)
    def roll(body):
        x,y,z,w=body["rotation"]
        return math.degrees(math.asin(2*(x*y+w*z)))
    b,v=turn()
    left,mirror=turn(-1)
    free,_=turn(setup={"antiRoll":[0]*(N//2)})
    drift=abs(left["translation"][0]+b["translation"][0])
    assert drift<1e-4 and b["translation"][0]>10
    near(left["translation"][2],b["translation"][2],.0001)
    near(v["yawRate"],-mirror["yawRate"],1e-5)
    assert v["yawRate"]<-.5
    assert v["wheels"][1][1]>v["wheels"][0][1]>.1
    assert v["forces"][0][2]>3*v["forces"][1][2]
    assert abs(roll(b))<.85*abs(roll(free))
    assert any(row[3]>.97 for row in v["torques"][:4])
    assert any(row[3]>.97 for row in mirror["torques"][:4])
    return dict(mirrorErrorM=drift,yawRadps=v["yawRate"],outsideSteerRad=v["wheels"][0][1],
                insideSteerRad=v["wheels"][1][1],rollDeg=roll(b),uncoupledRollDeg=roll(free),
                forcesN=v["forces"][:4])


def roads(p):
    point=(0,HEIGHT+.2,0)
    platform=deck(kind="kinematic",velocity=[2,0,-3])
    ride=car(at=point,velocity=[2,0,-3])
    b,v=fields(sample(p,240,ride,platform,terrain=VOID))
    near(b["translation"][0],8,.01)
    near(b["translation"][2],-12,.01)
    assert v["material"][0]==7 and v["contactSpeed"][0]==[2,0,-3]
    near(v["slip"][0][0],0,.001)
    belt=deck(belt=[1,0,0])
    moved,_=fields(sample(p,240,car(at=point),belt,terrain=VOID,calls=[control(1,brake=1)]))
    near(moved["translation"][0],4,.04)
    r=sample(p,1,car(at=point),deck(kind="dynamic",reaction=True),terrain=VOID,calls=[control(1,1)])
    chassis,_=fields(r)
    momentum=1450*chassis["velocity"][2]+25000*r["entities"]["deck"]["body"]["velocity"][2]
    near(momentum,0,.02)
    slope=deck(angle=.1)
    def incline(sweep,brake):
        body=car(at=point,setup={"sweep":sweep},rotation=[math.sin(.05),0,0,math.cos(.05)])
        on,_=fields(sample(p,240,body,slope,terrain=VOID,calls=[control(1,brake=brake)]))
        return on["translation"][2]
    a,b,c=incline(True,0),incline(False,0),incline(True,1)
    assert 6<a<7 and abs(a-b)<.002 and abs(c)<.01,(a,b,c)
    edge=deck()
    edge['body']['shape']['halfExtents']=[.09,.2,.09]
    edge['at']=[-.68,.08,-1.29]
    _,swept=fields(sample(p,1,car(at=point),edge,terrain=VOID))
    _,ray=fields(sample(p,1,car(at=point,setup={"sweep":False}),edge,terrain=VOID))
    assert swept["contacts"]==1 and ray["contacts"]==0
    for excluded in (deck(layer=4),deck(sensor=True)):
        _,v2=fields(sample(p,1,car(at=point,setup={"mask":2}),excluded,terrain=VOID))
        assert not v2["contacts"]
    return dict(platformSlip=v["slip"][0][0],beltTravelM=moved["translation"][0],
                momentumResidualKgMps=momentum,downhillM=a,downhillRayM=b,
                holdM=c,cornerContacts=[swept["contacts"],ray["contacts"]])


def run():
    with guestbuild.sandbox() as p:
        install(p)
        report=dict(sha256=hashlib.sha256((ROOT/"lib/vehicles.wasm").read_bytes()).hexdigest())
        for case in (suspension,drive,handling,roads):
            report[case.__name__]=case(p)
        print(json.dumps(report,indent=2,allow_nan=False))


if __name__=="__main__":
    run()
