"""A lower bound on capsule separation throughout the interpolated motion."""
from capsule import gap, add, sub
from pathlib import Path
from numerics import prepare,mesh_net,sheet
import json, math, sys,struct

def f(x):return struct.unpack("f",struct.pack("f",x))[0]
def rest(row):
    q=mesh_net() if row["options"].get("net") else prepare(sheet(4,4))
    s=q["records"]["Surface"]
    assert s['faces'][:s['triangles']*3]==row['faces']
    return [(f(x),f(f(y)+3),f(z)) for x,y,z in s["rest"][:s["vertices"]]]

def certify(row):
    initial=rest(row)
    x=row["options"]
    radius=x.get("radius",.05)
    # The spine does not rotate in these trials. Move all triangle vertices
    # to its final frame. Keep a motion bound per triangle independent of
    # whether a projected witness stays in that triangle.
    change=[x.get('dx',0),0,-.4 if x.get("reverse") else .4]
    initial=[add(a,change,1) for a in initial]
    delta=[sub(b,a) for a,b in zip(initial,row['positions'])]
    q=x.get('tilt',0)
    spine=(-math.sin(q),math.cos(q),0.)
    center=(x.get("px",.125)+.5*x.get("dx",0),x.get('py',2.63),-.2 if x.get("reverse") else .2)
    axis=[add(center,spine,i*x.get("half",.21)) for i in (-1,1)]
    if 'axis' in row:
        assert all(math.dist(a,b)<1e-10 for a,b in zip(axis,row["axis"]))
    leaves=0;unresolved=0;penetrated=[]
    best=1e6;bound=1e6
    def check(face,s,t,depth):
        nonlocal leaves,unresolved,best,bound
        m=(s+t)*.5
        dist=gap(*axis,*[add(initial[i],delta[i],m) for i in face])-radius
        best=min(best,dist)
        # |min d(t)-min d(t')| <= max_i |dx_i| |t-t'| by convexity.
        lower=dist-max(math.hypot(*delta[i]) for i in face)*(t-s)*.5
        if lower<1e-5 and dist>0 and depth<15:
            check(face,s,m,depth+1)
            check(face,m,t,depth+1)
            return
        if dist<=0:penetrated.append((face,m,dist))
        elif lower<1e-5:unresolved+=1
        bound=min(bound,lower)
        leaves+=1
    faces=row['faces']
    for i in range(0,len(faces),3):
        check(faces[i:i+3],0.,1.,0)
    return dict(triangles=len(faces)//3,leaves=leaves,testedMinimumM=best,lowerBoundM=bound,
         unresolved=unresolved,penetrated=len(penetrated),firstHit=penetrated[:1])
if __name__=="__main__":
    rows=json.loads(Path(sys.argv[1]).read_text())
    data=dict(package=rows["package"],sdk=rows["sdk"],results={})
    for name,row in rows["cases"].items():
        if name in ("start","cosmetic","over","disabled","masked","stale"):continue
        proof=certify(row)
        data["results"][name]=proof
        print(name,proof["leaves"],"mm",round(1000*proof["lowerBoundM"],5),"failures",proof["penetrated"],proof["unresolved"])
    if len(sys.argv)>2:
        out=Path(sys.argv[2]);assert not out.exists()
        out.write_text(json.dumps(data,indent=2)+"\n")
    assert len(data["results"])==18
    assert all(r["lowerBoundM"]>1e-5 for r in data["results"].values())
