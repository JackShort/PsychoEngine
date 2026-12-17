"""Independent physical checks for the published slab.

Only committed play.actors records are inputs. Use principal axes, inertia
about each centre and orbital momentum about the combined centre.
"""
import json
import math
import sys
from pathlib import Path

ZERO=(0.,0.,0.)
def add(a,b):
    return tuple(x+y for x,y in zip(a,b))
def sub(a,b):
    return tuple(x-y for x,y in zip(a,b))
def scale(a,s):
    return tuple(x*s for x in a)
def dot(a,b):
    return sum(x*y for x,y in zip(a,b))
def cross(a,b):
    x,y,z=a
    u,v,w=b
    return (y*w-z*v,z*u-x*w,x*v-y*u)
def total(a):
    return tuple(math.fsum(row) for row in zip(*a))
def turn(q,x,back=False):
    v=scale(q[:3],-1 if back else 1)
    t=scale(cross(v,x),2.)
    return add(x,add(scale(t,q[3]),cross(v,t)))

def momentum_for(row,axes):
    omega=row["angularVelocity"]
    rot=row["rotation"]
    principal=row["inertiaOrientation"] if axes else (0,0,0,1)
    wi=turn(principal,turn(rot,omega,True),True)
    angular=tuple(i*w for w,i in zip(wi,row["inertia"]))
    return turn(rot,turn(principal,angular))

def system(rows,axes=True):
    mass=math.fsum(r["mass"] for r in rows)
    def sum_mass(key):
        return total(scale(r[key],r["mass"]) for r in rows)
    centre=scale(sum_mass("worldCenterOfMass"),1/mass)
    linear=sum_mass("velocity")
    velocity=scale(linear,1/mass)
    angular=ZERO
    spin=0.
    for r in rows:
        arm=sub(r["worldCenterOfMass"],centre)
        v=sub(r["velocity"],velocity)
        s=momentum_for(r,axes)
        spin+=.5*(dot(s,r["angularVelocity"])+r["mass"]*dot(v,v))
        angular=add(angular,add(s,scale(cross(arm,v),r["mass"])))
    return dict(mass=mass,centre=centre,linear=linear,velocity=velocity,angular=angular,intrinsic=spin)

def continuity(frames):
    motion={entry["tick"]:[r for name,r in entry["motion"].items()
               if ".piece" in name] for entry in frames}
    assert len(motion[24])==1 and len(motion[25])==2
    parent,children=motion[24],motion[25]
    before,after=system(parent),system(children)
    d=1./60
    g=(0.,-9.81,0.)
    predicted=add(before["centre"],scale(add(before["velocity"],scale(g,.5*d)),d))
    linear=add(before["linear"],scale(g,d*before["mass"]))
    diag=math.dist(system(parent,False)["angular"],system(children,False)["angular"])
    lengths=[math.dist(add(r["translation"],turn(r["rotation"],r["centerOfMass"])),r["worldCenterOfMass"])
             for r in parent+children]
    out=dict(massKg=abs(before["mass"]-after["mass"]),
             centreMetres=math.dist(predicted,after["centre"]),positionMetres=max(lengths),
             angularKgM2Sec=math.dist(before["angular"],after["angular"]),
             alignedOnlyKgM2Sec=diag,
             linearKgMSec=math.dist(linear,after["linear"]),
             relativeEnergyJ=abs(before["intrinsic"]-after["intrinsic"]))
    return dict(before=before,after=after,residuals=out)

if __name__=="__main__":
    print(json.dumps(continuity(json.loads(Path(sys.argv[1]).read_text())),indent=2))
def verify_continuity(frames):
    row=continuity(frames)
    r=row["residuals"]
    assert r["massKg"]<.001 and r["centreMetres"]<2e-5,r
    assert r["positionMetres"]<2e-5 and r["linearKgMSec"]<.01,r
    assert r["angularKgM2Sec"]<.01 and r["relativeEnergyJ"]<.002,r
    # This fixture is asymmetric enough to expose ignoring the inertia frame.
    assert r["alignedOnlyKgM2Sec"]>1.,r
    return row
def support_control(binding,gravity=1.,supported=True):
    """Place the released aggregate directly without a destruction guest."""
    import guestbuild as gb
    with gb.sandbox() as p:
        ops=[dict(op="terrain.configure",value=dict(form="void",water="dry")),
             dict(op="game.set",field="play.sdk",value={"version":1}),
             dict(op="script.set",id="game",source="function step(f){return {state:f.state}}\nreturn {step}")]
        key="tablet.piece6"
        for name in (["tablet.pin0",key] if supported else [key]):
            slot=binding["actors"][name]
            assert math.dist(slot["rotation"],[0,0,0,1])<1.e-9
            body=dict(slot["body"],enabled=True)
            if name==key:
                body["gravityScale"]=gravity
            ops.append(dict(op="create",id=name,at=slot["at"],components=dict(Body=body)))
        rev=p.call("scene.patch",base=p.base,ops=ops,requestKey="place")["revision"]
        assert not p.call("plugin.package.list")["lock"]
        run=p.call("run.start",revision=rev,requestKey="play")["run"]
        tick=p.call("run.step",run=run,expectedTick=0,ticks=1,requestKey="step")
        assert tick["tick"]==1,tick
        row=p.call("play.actors",run=run,id=key,fields=[
            "translation","velocity","angularVelocity","rotation"])["rows"][0]
        p.call("run.stop",run=run,expectedTick=1,requestKey="stop")
        return dict(digest=tick["digest"],body=row,gravity=gravity,supported=supported)
def verify_release(binding,observed):
    """Check a real contact and distinguish it from a handoff impulse."""
    supported=support_control(binding)
    free=support_control(binding,supported=False)
    weightless=support_control(binding,gravity=0.)
    for key in ["translation","rotation","velocity","angularVelocity"]:
        assert observed[key]==supported["body"][key],(key,observed[key],supported)
    body=binding["actors"]["tablet.piece6"]
    assert math.dist(weightless["body"]["translation"],body["at"])<2e-6
    assert weightless["body"]["velocity"]==list(ZERO)
    assert weightless["body"]["angularVelocity"]==list(ZERO)
    falling=free["body"]["velocity"]
    assert math.dist(falling,[0,-9.81/60,0])<2e-6
    # The free fragment and fixed neighbour share the first authored plane.
    # Its upward component obstructs vertical freefall, so the tangent is
    # set by friction. Test the cone and the remaining normal drift.
    direction=(1.,.24,.30)
    n=scale(direction,1/math.hypot(*direction))
    v=observed["velocity"]
    impulse=scale(sub(v,falling),observed["mass"])
    normal=dot(n,impulse)
    tangent=math.hypot(*sub(impulse,scale(n,normal)))
    assert normal>0 and tangent<=normal*body["body"]["friction"]+1e-4
    assert dot(v,v)<dot(falling,falling)
    assert abs(dot(n,v))<1.e-4
    return dict(supported=supported,free=free,weightless=weightless,
                normalNs=normal,tangentNs=tangent,slipRatio=tangent/normal,
                separationMps=dot(v,n))
