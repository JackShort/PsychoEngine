"""Small reproducible fabric assets in metric coordinates."""
import math


def sheet(u=5,v=5,width=1.,height=1.,warp=None,label="panel"):
    pos,ids,uv,faces=[],[],[],[]
    for j in range(v+1):
        for i in range(u+1):
            x,y=i/u,j/v
            uv.append([x,1-y])
            ids.append(f"{i}_{j}")
            pos.append(warp(x,y) if warp else [width*(x-.5),-height*y,0.])
            if i==u or j==v:continue
            a=(u+1)*j+i
            b=a+u+1
            faces.extend([[a,b,a+1],[a+1,b,b+1]])
    return dict(positions=pos,triangles=faces,ids=ids,uv=uv,panels=[label]*len(faces),
                groups=dict(rail=[f"{i}_0" for i in range(u+1)]),
                edgeGroups=dict(hem=[[f"{i}_{v}",f"{i+1}_{v}"] for i in range(u)]))


def cape():
    # A tapered pattern with an asymmetric lower edge, an oval neck hole
    # and two UV islands. Only corner UVs split along the vertical fold.
    def drape(u,v):
        flare=.64+.94*v
        x=flare*(u-.5)
        y=-1.65*v+.175*u*v*v-.055*math.sin(3*math.pi*u)*v**3
        return [x,y,0.]
    m=sheet(12,14,warp=drape,label="outer")
    hole={i+j*13 for j in range(2,5) for i in range(5,8)}
    faces=[t for t in m["triangles"] if not set(t)<=hole]
    used=sorted(set(v for t in faces for v in t))
    remap={v:i for i,v in enumerate(used)}
    for i in sorted(hole):
        if i not in used:continue
        a=i%13-6
        b=i//13-3
        length=math.hypot(a,b)
        m["positions"][i]=[.081*a/length,-.345-.101*b/length,0.]
    uv=[]
    for t in faces:
        side=0 if sum(v%13 for v in t)<18 else 1
        uv.append([[.03+side*.52+.84*(m["uv"][v][0]-.5*side),m["uv"][v][1]] for v in t])
    for key in ("positions","ids","uv"):
        m[key]=[m[key][v] for v in used]
    m["triangles"]=[[remap[v] for v in t] for t in faces]
    m["panels"]=["outer"]*len(faces)
    m["faceIds"]=[f"mantle_{i}" for i in range(len(faces))]
    m["cornerUV"]=uv
    m["groups"]={"collar":[m["ids"][remap[i]] for i in sorted(hole) if i in used],
                 "clasp":["0_0"],"hem":[f"{i}_14" for i in range(13)]}
    return m
def curved(u=2,v=8,force=0.,duration=2):
    """Two disconnected, non-rectangular sail panels with nine paired nodes."""
    def edge(t): return .69+.08*math.sin(t*math.pi*1.5)
    halves=[sheet(u,v,warp=lambda s,t:[edge(t)*s-.5,-t,0.],label="port"),
            sheet(u,v,warp=lambda s,t:[edge(t)+(1-edge(t))*s-.5,-t,0.],label="starboard")]
    out=dict(positions=[],ids=[],uv=[],triangles=[],panels=[],groups={})
    for k,part in enumerate(halves):
        ids=[("p" if k==0 else "s")+i for i in part["ids"]]
        offset=len(out["ids"])
        out["triangles"].extend([[i+offset for i in tri] for tri in part["triangles"]])
        for field in ("positions","panels","uv"):out[field].extend(part[field])
        out["ids"].extend(ids)
    out["groups"]={"port":[f"p0_{j}" for j in range(v+1)],
                   "starboard":[f"s{u}_{j}" for j in range(v+1)]}
    out["seams"]=[dict(id="curved",left=[f"p{u}_{j}" for j in range(v+1)],
                       right=[f"s0_{j}" for j in range(v+1)],breakLoad=force,duration=duration)]
    return out


def net():
    """A 1 m net with four 40 cm openings. Top of cloth at Y=0."""
    ticks=[0,.05,.45,.55,.95,1.]
    m=sheet(5,5,warp=lambda x,y:[ticks[round(x*5)]-.5,-ticks[round(y*5)],0.])
    m["triangles"]=[t for k,t in enumerate(m["triangles"]) if not
                    (k//10 in (1,3) and k//2%5 in (1,3))]
    m["panels"]=["net"]*len(m["triangles"])
    return m
