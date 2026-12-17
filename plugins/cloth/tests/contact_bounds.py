"""Bound both translating and rotating supports against every physical and display face."""
import math,json
from pathlib import Path
from capsule import gap,add,sub,dot,cross
from verify import guestbuild
import sys


def norm(v):return tuple(q/math.hypot(*v) for q in v)


def evaluate(panel,k):
    b=panel['entities'][k]
    first=b['components']['SupportStart']
    last=b['body']
    q0=norm(first["rotation"])
    q1=norm(last["rotation"])
    if sum(x*y for x,y in zip(q0,q1))<0:q1=tuple(-v for v in q1)
    # The straight quaternion chord cannot shrink below its midpoint norm.
    # Normalization has operator norm <= 1/r. Rotation of a unit vector
    # has velocity <= twice the quaternion speed. Bound the full spine.
    rmin=math.hypot(*(a+b for a,b in zip(q0,q1)))*.5
    spin=1.10*math.dist(q0,q1)/rmin
    start=[sub((x,y+3,z),first["translation"]) for x,y,z in panel['rest']]
    end=[sub(v,last["translation"]) for v in panel['positions']]
    move=[sub(a,b) for a,b in zip(end,start)]
    radius=panel["radius"]
    def distance(face,t):
        x,y,z,w=norm(tuple(a*(1-t)+b*t for a,b in zip(q0,q1)))
        axis=(2*(x*y-z*w),1-2*(x*x+z*z),2*(y*z+x*w))
        return gap(tuple(-.55*x for x in axis),tuple(.55*x for x in axis),
               *[add(start[j],move[j],t) for j in face])-radius
    bottom=endpoint=measured=1e6
    cuts=penetrated=unresolved=0
    def check(face,speed,t0,t1,depth):
        nonlocal bottom,measured,cuts,penetrated,unresolved
        t=(t0+t1)*.5
        clearance=distance(face,t)
        measured=min(measured,clearance)
        lower=clearance-.5*(t1-t0)*speed-5e-6
        if lower<.001 and clearance>.001 and depth<15:
            check(face,speed,t0,t,depth+1)
            check(face,speed,t,t1,depth+1)
            return
        bottom=min(bottom,lower)
        cuts+=1
        penetrated+=int(clearance<=0)
        unresolved+=int(lower<=0 and clearance>0)
    for idx in range(0,len(panel["faces"]),3):
        face=panel["faces"][idx:idx+3]
        speed=spin+max(math.hypot(*move[j]) for j in face)
        endpoint=min(endpoint,distance(face,1.))
        check(face,speed,0.,1.,0)
    return dict(lowerM=bottom,closestSampleM=measured,finalM=endpoint,leafIntervals=cuts,penetrated=penetrated,
                unresolved=unresolved,angularBoundM=spin,triangles=panel["triangles"],angle=panel["angle"],side=k)


# CPU reconstruction of the project's linear surface shader. This proof
# exercises display topology without a browser or rendering-side feedback.
from numerics import prepare,ZERO
from materials import annulus
import struct
def f32(number): return struct.unpack("f",struct.pack("f",number))[0]


def project(points,binding,faces):
    k,u,v,d=[f32(value) for value in binding]
    i=3*int(k)
    a,b,c=(points[faces[j]] for j in range(i,i+3))
    n=cross(sub(b,a),sub(c,a))
    s=d/math.sqrt(max(1e-13,dot(n,n)))
    return [f32((1-u-v)*a[j]+u*b[j]+v*c[j]+s*n[j]) for j in (0,1,2)]


def bound(row):
    rig=prepare(annulus(),
                fabric=dict(terrain=False,climate=ZERO,pressure=0,skin=0,supports=["left","right"]),
                solver=dict(continuous=True,substeps=2,iterations=1,contactBudget=row["budget"]))
    records=rig["records"]
    assert "EdgeCurves" not in records
    s=records["Surface"]
    assert row["faces"]==s["faces"][:3*s["triangles"]]
    assert row["rest"]==json.loads(json.dumps(s["rest"][:s["vertices"]]))
    r=records["Render"]
    mapping=(r["mapA"]+r["mapB"])[:r["vertices"]]
    fitted=lambda key:[project(row[key],m,row["faces"]) for m in mapping]
    indices=[(r["faces"][i]>>(10*k))&1023 for i in range(r["triangles"]) for k in (0,1,2)]
    render=dict(row,triangles=r["triangles"],rest=fitted("rest"),positions=fitted("positions"),faces=indices)
    return dict(simulationTriangles=row["triangles"],angle=row["angle"],
                physical=[evaluate(row,k) for k in (0,1)],projected=[evaluate(render,k) for k in (0,1)])


def check(out):
    raw=json.loads((out/"dense.json").read_bytes())
    dst=out/"projected-ring.json"
    assert not dst.exists() and len(raw["cases"])==3
    tests=[bound(row) for row in raw["cases"]]
    for item in tests:
        for key in ("physical","projected"):
            result=item[key]
            assert len(result)==2 and item["simulationTriangles"]==160
            assert all(not r["penetrated"] and not r["unresolved"] and r["lowerM"]>.001
                       for r in result), result
            print(item["angle"],key,min(r["lowerM"] for r in result))
    guestbuild.write(dst,dict(package=raw["package"],sdk=raw["sdk"],results=tests))


if __name__=="__main__":
    check(Path(sys.argv[1]).resolve())
