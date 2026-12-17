"""Offset fast impacts, aperture controls and independent clearance checks."""
import math
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from numerics import actor, method, probe, prepare, sheet, mesh_net, ZERO
from verify import guestbuild,verify_sdk,add as install
from math import dist, sqrt


def sub(a,b):
    return tuple(x-y for x,y in zip(a,b))

def dot(a,b):
    return sum(x*y for x,y in zip(a,b))

def add(a,b,s):
    return tuple(x+y*s for x,y in zip(a,b))

def cross(a,b):
    return tuple(a[i-2]*b[i-1]-a[i-1]*b[i-2] for i in range(3))

def clamp(t):
    return min(1.,max(0.,t))

def edge(a,b,c,d):
    # Distance between closed segments. The constrained minimizer occurs
    # inside the parameter square or on one of its four boundaries.
    e,f,g=sub(b,a),sub(d,c),sub(a,c)
    x,y,z=dot(e,e),dot(e,f),dot(f,f)
    u,v=dot(g,e),dot(g,f)
    points=[]
    if z:
        points.extend([(0,clamp(v/z)),(1,clamp((v+y)/z))])
    if x:
        points.extend([(clamp(-u/x),0),(clamp((y-u)/x),1)])
    det=x*z-y*y
    if det>1e-16:
        s,t=(y*v-z*u)/det,(x*v-y*u)/det
        if 0<=s<=1 and 0<=t<=1:points.append((s,t))
    return min((dist(add(a,e,s),add(c,f,t)) for s,t in points),default=dist(a,c))

def gap(lo,hi,a,b,c):
    edges=[(a,b),(b,c),(c,a)]
    n=cross(sub(b,a),sub(c,a))
    sq=dot(n,n)
    result=min(edge(lo,hi,i,j) for i,j in edges)
    if sq<1e-20:return result
    d0,d1=dot(n,sub(lo,a)),dot(n,sub(hi,a))
    candidates=[lo,hi]
    if d0*d1<0:
        candidates.append(add(lo,sub(hi,lo),d0/(d0-d1)))
    for p in candidates:
        if all(dot(cross(sub(j,i),sub(p,i)),n)>=-1e-13 for i,j in edges):
            result=min(result,abs(dot(sub(p,a),n))/sqrt(sq))
    return result



def intercept(p,px=.125,py=2.63,tilt=0,ccd=True,reverse=False,half=.21,net=False,radius=.05,
              steps=1,dx=0.,feedback=1,authorize=True,mask=1,budget=64,cosmetic=False,start=0):
    sign=-1 if reverse else 1
    shape=dict(type="capsule",radius=radius,halfHeight=half)
    # Disable damping for the isolated linear impulse balance.
    rig=mesh_net() if net else prepare(sheet(4,4),material=dict(preset="cotton",
              density=.18,thickness=.003,damping=0), fabric=dict(climate=ZERO))
    rig["records"]["Surface"].update(continuous=ccd,substeps=steps,returnImpulse=feedback,
        collisionMask=mask,contactBudget=budget,authority=not cosmetic)
    rig["records"]["Fabric"].update(supports=["prop",None],terrain=False)
    prop=dict(id="prop",at=[px-dx*1.5,py,-.6*sign],components={"ReactionBody":dict(accept=authorize)},
        rotation=[0,0,math.sin(tilt/2),math.cos(tilt/2)],body=dict(kind="dynamic",shape=shape,gravityScale=0,
        mass=.12,velocity=[dx*60,0,24*sign]))
    if start:
        prop["at"]=[px-.5*dx,py,-.2*sign]
        prop["components"]["SupportStart"]=dict(tick=start,translation=prop["at"],rotation=prop["rotation"])
    actors=[actor(rig),prop]
    count=1 if start else 2
    calls=[method(count+1,"contacts"),method(count+1,"nodes")]
    first=probe(p,actors,count,[],gravity=ZERO)
    speed=first["entities"]["prop"]["body"]["velocity"]
    if cosmetic:
        return dict(speed=speed,peakFuel=first["peak"])
    out=probe(p,actors,count+1,calls,gravity=ZERO)
    ct,cloth=out["observed"]
    n=cloth["count"]
    x=cloth["positions"][:n]
    peak=max(sign*pos[2] for pos in x)
    shape=rig["records"]["Surface"]
    faces=shape["faces"][:3*shape["triangles"]]
    axis=(-math.sin(tilt),math.cos(tilt),0)
    center=(px+.5*dx,py,.2*sign)
    ends=[[x+y*d for x,d in zip(center,axis)] for y in (-half,half)]
    nearest=min(gap(*ends,*[x[k] for k in faces[i:i+3]]) for i in range(0,len(faces),3))
    masses=rig["records"]["Textile"]["mass"]
    momentum=math.fsum(m*v[2] for m,v in zip(masses,cloth["velocities"]))
    momentum_error=abs(momentum+.12*(speed[2]-24*sign))
    return dict(hits=ct["hits"],swept=ct["swept"],checks=ct["checks"],peakM=peak,
            speed=speed,clearanceM=nearest-radius,projected=ct["projection"],
            residual=ct["residual"],fuel=out["peak"],exhausted=ct["exhausted"],
            impulseNs=momentum,momentumErrorNs=momentum_error,
            axis=ends,positions=x,faces=faces)


def trial(p):
    items={
        "node":dict(px=0,py=2.5),
        "startup":dict(start=1),
        "stale":dict(start=2),
        "face":{},
        "negative":dict(reverse=True),
        "tilted":dict(tilt=.43,half=.057),
        "across":dict(tilt=math.pi/2),
        "diagonal":dict(dx=.11,half=.125),
        "substeps":dict(steps=2),
        "short":dict(half=.017),
        "aperture":dict(net=True,px=-.25,py=2.75,half=.05,radius=.023),
        "ribbon":dict(net=True,px=0,py=2.7,half=.05,radius=.023),
        "graze":dict(px=.547),
        "clear":dict(px=.554),
        "corner":dict(px=.543,py=3.253),
        "cap":dict(px=.532,py=3.242),
        "out":dict(px=.68),
        "disabled":dict(ccd=False),
        "masked":dict(mask=2),
        "unpowered":dict(feedback=0),
        "denied":dict(authorize=False),
        "over":dict(budget=1),
        "cosmetic":dict(cosmetic=True)}
    for name,opts in items.items():
        x=intercept(p,**opts)
        print(name,x.get("swept"),round(x.get("peakM",0),4),round(x["speed"][2],4),
              round(x.get("clearanceM",0),6),round(x.get("momentumErrorNs",0),6),flush=True)
        yield name,dict(options=opts,**x)


def verify(result):
    for name,x in result.items():
        speed=abs(x['speed'][2])
        if name in ("aperture","out","disabled","masked","stale","clear","corner"):
            assert x['hits']==x['swept']==0 and x['peakM']<1e-6 and speed==24,name
        elif name=="over":
            assert x["exhausted"] and x["hits"]==1 and x["residual"]>.1
        elif name=="cosmetic":
            assert speed==24
        else:
            assert x["swept"]>0 and not x["exhausted"] and x["peakM"]>.22,name
            assert x["clearanceM"]>.00298 and x["residual"]<1e-5,(name,x["clearanceM"])
            if name in ("unpowered","denied"):
                assert speed==24
            else:
                assert 0<speed<24,name
                assert x["momentumErrorNs"]<1e-5,(name,x["momentumErrorNs"])

if __name__=="__main__":
    import sys
    out=Path(sys.argv[1])
    assert not out.exists()
    sdk=verify_sdk(Path(os.environ["ENGINE_HOME"]),os.environ["PIN"])
    with TemporaryDirectory(dir=out.resolve().parent) as folder:
        p=guestbuild.Project(Path(folder))
        install(p,p.base,"install")
        lock=p.call("plugin.package.list")["lock"]["cloth"]["sha256"]
        cases=dict(trial(p))
        # An invalid launch sample must refuse the tick rather than sweeping
        # an arbitrary distance and producing a false kick.
        panel=prepare(sheet(2,2),fabric=dict(terrain=False,supports=["prop",None]),solver=dict(continuous=True))
        bad=dict(id="prop",at=[0,2.5,0],components=dict(SupportStart=dict(tick=1,
            translation=[0,2.5,-4],rotation=[0,0,0,1])),body=dict(kind="static",
            shape=dict(type="capsule",radius=.05,halfHeight=.15)))
        p.call("plugin.run",id="cloth",case=dict(ticks=1,entities=[actor(panel),bad]),reject="status 92")
        guestbuild.write(out,dict(sdk=sdk,package=lock,cases=cases))
        verify(cases)
