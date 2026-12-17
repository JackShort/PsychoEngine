"""Closed polygon solids, material-preserving section caps and mass properties.

Meters and right-handed Y up. Coordinates are quantized in the asset frame at
construction. Derived fragments always work on copies of the source surface.
"""
from collections import defaultdict
from dataclasses import dataclass, replace
import hashlib
import json
import math
from typing import NamedTuple

EPS = 1.e-8
ZERO = (0.,0.,0.)
UP = (0.,1.,0.)
X = (1.,0.,0.)
Z = (0.,0.,1.)


class Problem(ValueError):
    def __init__(self, code, path, detail, action="", **info):
        self.diagnostic=dict(code=code, path=str(path), detail=detail, action=action, **info)
        super().__init__(f"{code} at {path}: {detail}")


def check(value, code, path, detail, action="", **extra):
    if not value:
        raise Problem(code,path,detail,action,**extra)


def digest(value):
    data=json.dumps(value,sort_keys=True,allow_nan=False,separators=(",",":"))
    return hashlib.sha256(data.encode()).hexdigest()


def tag(value):
    return int(digest(value)[:8],16) or 1


def vec(x,n=3,path="geometry"):
    check(isinstance(x,(list,tuple)) and len(x)==n and
          all(type(i) in (int,float) and math.isfinite(i) for i in x),
          "coordinate",path,f"Expected {n} finite numbers")
    return tuple(float(i) for i in x)


def pkey(p):
    return tuple(round(i,9) or 0. for i in p)
def plus(a,b): return (a[0]+b[0],a[1]+b[1],a[2]+b[2])
def sub(a,b): return (a[0]-b[0],a[1]-b[1],a[2]-b[2])
def scale(a,k): return (a[0]*k,a[1]*k,a[2]*k)
def dot(a,b): return a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
def length(a): return math.sqrt(max(0.,dot(a,a)))
def lerp(a,b,t): return tuple(x+t*(y-x) for x,y in zip(a,b))


def cross(a,b):
    return (a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0])


def unit(a,*,path="vector"):
    l=length(a)
    check(l>1.e-14,"zeroVector",path,"A direction must be nonzero")
    return scale(a,1/l)


def mean(items):
    return tuple(math.fsum(axis)/len(axis) for axis in zip(*items))


def basis(n):
    u=unit(cross(UP if abs(n[1])<.9 else Z,n))
    return u,cross(n,u)


def edges(items):
    return zip(items,items[1:]+items[:1])


def area_vector(points):
    origin=points[0]
    out=ZERO
    for a,b in edges(points):
        out=plus(out,cross(sub(a,origin),sub(b,origin)))
    return scale(out,.5)


def bounds(points):
    xyz=list(zip(*points))
    check(xyz,"geometry.empty","positions","The collection has no geometry")
    return tuple(map(min,xyz)),tuple(map(max,xyz))


class Corner(NamedTuple):
    p: tuple
    uv: tuple
    normal: tuple
    tangent: tuple

def perpendicular(n,t):
    projected=sub(t,scale(n,dot(t,n)))
    return unit(projected) if length(projected)>EPS else basis(n)[0]


def interpolate(a,b,t,point):
    n=lerp(a.normal,b.normal,t)
    tangent=lerp(a.tangent,b.tangent,t)
    n=unit(n) if length(n)>EPS else a.normal
    return Corner(point,lerp(a.uv,b.uv,t),n,perpendicular(n,tangent))


@dataclass(frozen=True)
class Face:
    corners: tuple
    material: str
    source: str
    section: str = ""

    @property
    def points(self): return tuple(c.p for c in self.corners)

    def area(self): return length(area_vector(self.points))

    def triangles(self):
        # Use a centre fan to preserve collinear boundary edges.
        points=self.points
        if len(points)==3:
            yield self.corners
            return
        n=mean([c.normal for c in self.corners])
        n=unit(n) if length(n)>EPS else unit(area_vector(points))
        tangent=mean([c.tangent for c in self.corners])
        centre=Corner(pkey(mean(points)),mean([c.uv for c in self.corners]),
                      n,perpendicular(n,tangent))
        for a,b in edges(self.corners):
            yield (centre,a,b)


def flat(points, material, source, section="", uvscale=1., plane=None):
    points=tuple(map(pkey,points))
    normal=unit(area_vector(points),path=source)
    u,v=plane or basis(normal)
    return Face(tuple(Corner(p,(uvscale*dot(p,u),uvscale*dot(p,v)),normal,u)
                      for p in points),material,source,section)


def box(size,centre=ZERO,material="outside"):
    dims=vec(size)
    check(min(dims)>0,"box.size","size","Provide positive dimensions in metres")
    origin=vec(centre)
    result=[]
    for i,normal in enumerate([X,UP,Z]):
        side=scale(normal,dims[i]*.5)
        u,v=basis(normal)
        a=scale(u,.5*abs(dot(u,dims)))
        b=scale(v,.5*abs(dot(v,dims)))
        for sign in (1,-1):
            c=plus(origin,scale(side,sign))
            points=[plus(c,plus(scale(a,x),scale(b,y*sign))) for x,y in
                    [(-1,-1),(1,-1),(1,1),(-1,1)]]
            result.append(flat(points,material,f"box.{i}.{sign}"))
    return result


def source_mesh(raw):
    """Convert author-oriented triangle records to an immutable solid."""
    check(raw.get("units","m")=="m","units","units","Source must be in metres",
          "Apply an explicit unit transform before preparation")
    if raw.get("kind")=="box":
        return box(raw["size"],raw.get("centre",ZERO),raw.get("material","outside"))
    positions=[pkey(vec(p,3,f"positions[{i}]")) for i,p in enumerate(raw["positions"])]
    faces=raw["triangles"]
    mats=raw.get("materials",[raw.get("material")]*len(faces))
    check(len(mats)==len(faces),"material.count","materials","One material per face")
    attrs={k:raw.get(k) for k in ["uv","normals","tangents"]}
    for key,v in attrs.items():
        check(v is None or len(v)==len(positions),"attribute.size",key,
              "Expect one value per source vertex")
    result=[]
    for i,ids in enumerate(faces):
        label=f"triangles[{i}]"
        check(isinstance(ids,(list,tuple)) and len(ids)==3 and all(
            type(k) is int and 0<=k<len(positions) for k in ids),
            "face.index",label,"Expected three valid source indices")
        points=[positions[k] for k in ids]
        check(length(area_vector(points))>1.e-12,"face.degenerate",label,
              "Triangle has no usable area","Remove or repair the named source face")
        check(isinstance(mats[i],str) and mats[i],"material.missing",label,
              "An exterior material assignment is required")
        f=flat(points,mats[i],label)
        tangent=f.corners[0].tangent
        if attrs["uv"] and not attrs["tangents"]:
            a,b,c=[vec(attrs["uv"][k],2,label) for k in ids]
            s,t=b[0]-a[0],b[1]-a[1]
            u,v=c[0]-a[0],c[1]-a[1]
            det=s*v-t*u
            if abs(det)>1.e-12:
                ab,ac=sub(points[1],points[0]),sub(points[2],points[0])
                tangent=scale(sub(scale(ab,v),scale(ac,t)),1./det)
        corners=[]
        for c,k in zip(f.corners,ids):
            uv=vec(attrs["uv"][k],2,label) if attrs["uv"] else c.uv
            n=unit(vec(attrs["normals"][k]),path=label) if attrs["normals"] else c.normal
            t=unit(vec(attrs["tangents"][k][:3]),path=label) if attrs["tangents"] else tangent
            corners.append(Corner(c.p,uv,n,perpendicular(n,t)))
        result.append(replace(f,corners=tuple(corners)))
    return result


def shells(faces):
    """Return disjoint oriented surface components with exact edge pairing."""
    check(faces,"geometry.empty","faces","At least one closed shell is required")
    sides=defaultdict(list)
    at=defaultdict(set)
    adjacent=defaultdict(set)
    for i,f in enumerate(faces):
        p=f.points
        check(len(p)==len(set(p)) and f.area()>1e-13,"face.degenerate",f.source,
              "Face has duplicate corners or negligible area")
        for a,b in edges(p):
            sides[tuple(sorted((a,b)))].append((i,a,b))
            at[a].add(i)
    openings=[]
    for edge,entries in sides.items():
        if len(entries)==1:
            openings.append((faces[entries[0][0]].source,edge))
            continue
        check(len(entries)==2,"edge.nonManifold",faces[entries[0][0]].source,
              "An edge joins more than two faces","Separate coincident shells",
              edge=edge,faces=[faces[i].source for i,_,_ in entries])
        (x,a,b),(y,c,d)=entries
        check(a==d and b==c,"edge.winding",faces[x].source,
              "Inconsistent winding","Check the two incident faces",neighbor=faces[y].source)
        adjacent[x].add(y)
        adjacent[y].add(x)
    if openings:
        raise Problem("geometry.open",openings[0][0],"Exposed solid boundary",
              "Supply thickness, close the mesh, or use independent authored parts",
              boundaryEdges=len(openings),firstEdges=openings[:12])
    def components(indices):
        remaining=set(indices)
        while remaining:
            q=[min(remaining)]
            remaining.remove(q[0])
            for f in q:
                for other in sorted(adjacent[f]&remaining):
                    remaining.remove(other)
                    q.append(other)
            yield sorted(q)
    for point,indices in at.items():
        check(len(list(components(indices)))==1,"vertex.nonManifold",point,
              "Multiple disjoint face fans share a point")
    return [[faces[i] for i in group] for group in components(range(len(faces)))]


def moments(faces,density):
    """Integrate volume, first moments and symmetric inertia about the centroid."""
    check(math.isfinite(density) and density>0,"density","material","Positive density required")
    lower,upper=bounds(p for f in faces for p in f.points)
    origin=mean([lower,upper])
    volume=0.
    first=ZERO
    second=[[0.]*3 for _ in range(3)]
    for f in faces:
        a=sub(f.points[0],origin)
        p=f.points[1:]
        for j in range(len(p)-1):
            b,c=sub(p[j],origin),sub(p[j+1],origin)
            v=dot(a,cross(b,c))/6.
            total=plus(plus(a,b),c)
            volume+=v
            first=plus(first,scale(total,v/4))
            for r in range(3):
                for s in range(r,3):
                    second[r][s]+=v*(a[r]*a[s]+b[r]*b[s]+c[r]*c[s]+total[r]*total[s])/20
    check(volume>1e-12,"volume.signed",faces[0].source,
          "Zero volume or inward winding","Check orientation of every closed component",
          signedM3=volume)
    offset=scale(first,1/volume)
    for i in range(3):
        for j in range(i,3):
            second[i][j]=density*(second[i][j]-volume*offset[i]*offset[j])
            second[j][i]=second[i][j]
    trace=sum(second[i][i] for i in range(3))
    inertia=[[(trace if i==j else 0)-second[i][j] for j in range(3)] for i in range(3)]
    principal,axes=diagonalize(inertia)
    size=sub(upper,lower)
    box_volume=math.prod(size)
    centre=plus(origin,offset)
    return dict(volume=volume,mass=density*volume,centre=centre,pivot=centre,
                inertia=inertia,principal=principal,axes=axes,
                bounds=[lower,upper],proxy=dict(type="box",halfExtents=scale(size,.5),
                centre=origin,offset=sub(origin,centre),excessVolume=box_volume-volume,
                relativeExcess=box_volume/volume-1))


def diagonalize(matrix):
    """Deterministic Jacobi eigenbasis. Columns are the local principal axes."""
    a=[list(row) for row in matrix]
    axes=[list(row) for row in (X,UP,Z)]
    for _ in range(24):
        p,q=max(((0,1),(0,2),(1,2)),key=lambda ij:abs(a[ij[0]][ij[1]]))
        if abs(a[p][q])<max(1e-18,1e-14*max(abs(a[i][i]) for i in range(3))):
            break
        angle=.5*math.atan2(2*a[p][q],a[p][p]-a[q][q])
        c=math.cos(angle)
        s=math.sin(angle)
        for row in a+axes:
            row[p],row[q]=c*row[p]+s*row[q],c*row[q]-s*row[p]
        for i in range(3):
            a[p][i],a[q][i]=c*a[p][i]+s*a[q][i],c*a[q][i]-s*a[p][i]
    result=[a[i][i] for i in range(3)]
    check(min(result)>0,"inertia.invalid","geometry","Non-positive moment about a principal axis")
    return result,axes


def validate(faces,density=1.):
    solids=shells(faces)
    props=moments(faces,density)
    props.update(shells=len(solids),units="m",closed=True,
                 triangles=sum(len(f.points) if len(f.points)>3 else 1 for f in faces),
                 materials=sorted(set(f.material for f in faces)))
    return props


def cuts(faces):
    """Directed unmatched edges of the section. Reverse each exposed half-edge."""
    left={}
    for f in faces:
        for a,b in edges(f.points):
            if (b,a) in left:
                del left[b,a]
            else:
                check((a,b) not in left,"section.duplicate",f.source,
                      "The cut produced coincident surfaces")
                left[a,b]=f.source
    return [(b,a) for a,b in left]


def convex_loop(lines,normal):
    """Return a single simple convex loop or fall back to the planar sweep."""
    after=dict(lines)
    if not lines or len(after)!=len(lines):
        return None
    path=[min(after)]
    for _ in range(len(after)-1):
        nxt=after.get(path[-1])
        if nxt is None or nxt==path[0]:
            return None
        path.append(nxt)
    if after.get(path[-1])!=path[0]:
        return None
    for i,p in enumerate(path):
        a,b=path[i-2],path[i-1]
        if dot(cross(sub(b,a),sub(p,b)),normal)<-EPS:
            return None
    return path
def sweep_caps(lines,n):
    """Tile disjoint and holed cross sections without closing openings.

    The sweep is parallel to one plane tangent. Each interior span gives a
    convex trapezoid. New cuts at each event are propagated back onto the
    old faces, avoiding T-junctions on the section boundary.
    """
    u,v=basis(n)
    def x(p): return round(dot(p,u),8)
    def y(p): return dot(p,v)
    events=defaultdict(set)
    for a,b in lines:
        events[x(a)].add(a)
        events[x(b)].add(b)
    ticks=sorted(events)
    spans=[]
    for t0,t1 in zip(ticks,ticks[1:]):
        mid=(t0+t1)*.5
        entering=[]
        for a,b in lines:
            if x(a)>x(b):
                a,b=b,a
            if not x(a)<mid<x(b):
                continue

            def at(t):
                if t==x(a): return a
                if t==x(b): return b
                return pkey(lerp(a,b,(t-x(a))/(x(b)-x(a))))
            left,right=at(t0),at(t1)
            events[t0].add(left)
            events[t1].add(right)
            entering.append((y(at(mid)),left,right))
        entering.sort()
        check(len(entering)%2==0,"section.contour","plane",
              "The swept section has an unmatched crossing")
        for lo,hi in zip(entering[::2],entering[1::2]):
            if hi[0]-lo[0]>EPS:
                spans.append((t0,t1,lo[1],lo[2],hi[2],hi[1]))
    result=[]

    def between(t,a,b):
        return sorted((p for p in events[t] if y(a)+EPS<y(p)<y(b)-EPS),key=y)

    for t0,t1,a,b,c,d in spans:
        points=list(dict.fromkeys([a,b,*between(t1,b,c),c,d,*reversed(between(t0,a,d))]))
        if len(points)>=3:
            result.append(points)
    return result
def conform(faces,points,normal,level):
    """Reinsert a section's extra coordinates on matching boundary edges."""
    output=[]
    for face in faces:
        dst=[]
        for a,b in edges(face.corners):
            dst.append(a)
            if abs(dot(a.p,normal)-level)>EPS or abs(dot(b.p,normal)-level)>EPS:
                continue
            d=sub(b.p,a.p)
            sq=dot(d,d)
            extra=[]
            for p in points:
                if p in (a.p,b.p): continue
                t=dot(sub(p,a.p),d)/sq
                if 0<t<1 and math.dist(p,lerp(a.p,b.p,t))<2*EPS:
                    extra.append((t,p))
            for t,p in sorted(extra):
                dst.append(interpolate(a,b,t,p))
        output.append(replace(face,corners=tuple(dst)))
    return output


def split(faces,normal,level,key,*,material="interior",uvscale=1.):
    """Return negative and positive half spaces with a paired section.

    level is finite signed distance from the origin on the normalized axis.
    Both fragments share exact coordinates and UVs on their new interior.
    """
    n=unit(vec(normal),path=key)
    check(math.isfinite(level),"cut.plane",key,"Plane offset must be finite")
    sides=[[],[]]
    distances={p:dot(p,n)-level for f in faces for p in f.points}
    if max(distances.values())<=EPS:
        return faces,[]
    if min(distances.values())>=-EPS:
        return [],faces
    intersections={}
    for face in faces:
        dp=[distances[p] for p in face.points]
        lo,hi=min(dp),max(dp)
        if max(abs(lo),abs(hi))<=EPS:
            # A face already on the boundary belongs only to its back side.
            side=0 if dot(area_vector(face.points),n)>0 else 1
            sides[side].append(face)
            continue
        if hi<=EPS or lo>=-EPS:
            sides[0 if hi<=EPS else 1].append(face)
            continue
        parts=[[],[]]
        for a,b in edges(face.corners):
            da,db=distances[a.p],distances[b.p]
            if da<=EPS: parts[0].append(a)
            if da>=-EPS: parts[1].append(a)
            if (da<-EPS and db>EPS) or (da>EPS and db<-EPS):
                t=da/(da-db)
                edge=tuple(sorted([a.p,b.p]))
                point=intersections.setdefault(edge,pkey(lerp(a.p,b.p,t)))
                cut=interpolate(a,b,t,point)
                parts[0].append(cut)
                parts[1].append(cut)
        for side,corners in zip(sides,parts):
            if len(corners)>2:
                side.append(replace(face,corners=tuple(corners)))

    lines=cuts(sides[0])
    if not lines:
        return sides
    loop=convex_loop(lines,n)
    polygons=[loop] if loop else sweep_caps(lines,n)
    plane=basis(n)
    if not loop:
        points=set(p for poly in polygons for p in poly)
        sides=[conform(side,points,n,level) for side in sides]
    for i,poly in enumerate(polygons):
        if dot(area_vector(poly),n)<0:
            poly=list(reversed(poly))
        for k,dst in enumerate(sides):
            dst.append(flat(poly[::-1] if k else poly,material,
                       f"{key}/{i}",key,uvscale,plane))
    return sides
