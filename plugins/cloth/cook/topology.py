"""Checked, deterministic triangle topology, reduction and render mapping.

No host runtime or geometry library required. IDs stay in authoring data even
when the integer lane for a vertex or edge changes during reduction.
"""
import hashlib
import json
import math
from pathlib import Path
from collections import defaultdict, Counter


class FabricError(ValueError):
    """A diagnostic keeps the source record and the action that can fix it."""
    def __init__(self, code, at, detail, recovery="", **measure):
        self.diagnostic = dict(code=code, at=at, detail=detail, recovery=recovery, **measure)
        super().__init__(f"{code} at {at}: {detail} {recovery}".strip())


def require(condition, code, at, message, recovery="", **measure):
    if not condition:
        raise FabricError(code,at,message,recovery,**measure)


def stable(label):
    """FNV1a32, matching SDK key(). Zero is reserved for absent records."""
    x=2166136261
    for c in str(label).encode("utf8"):
        x=((x^c)*16777619)&0xffffffff
    require(x,"id.zero",str(label),"Hash zero is reserved","Rename the source record")
    return x


def digest(data):
    return hashlib.sha256(json.dumps(data,sort_keys=True,separators=(",",":"),
        allow_nan=False).encode("utf8")).hexdigest()


def numbers(v,n,at):
    require(isinstance(v,(list,tuple)) and len(v)==n and all(
            type(x) in (int,float) and math.isfinite(x) and abs(x)<1e6 for x in v),
            "number",at,f"Expected {n} bounded finite coordinates")
    return tuple(float(x) for x in v)


def sub(a,b): return (a[0]-b[0],a[1]-b[1],a[2]-b[2])
def add(a,b): return (a[0]+b[0],a[1]+b[1],a[2]+b[2])
def mul(a,s): return (a[0]*s,a[1]*s,a[2]*s)
def dot(a,b): return a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
def cross(a,b): return (a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0])
def mag(a): return math.sqrt(dot(a,a))
def unit(a): return mul(a,1/max(mag(a),1e-14))
def pair(a,b): return (min(a,b),max(a,b))
def edges(t): return [(t[0],t[1]),(t[1],t[2]),(t[2],t[0])]
def normal(p,t):
    a,b,c=t
    return cross(sub(p[b],p[a]),sub(p[c],p[a]))


def parse_obj(data):
    """Read triangle faces. Keep position indices shared across UV islands."""
    pos,tex,faces,uv,parts=[],[],[],[],[]
    part="panel"
    def index(s,values,n):
        try: raw=int(s)
        except ValueError: raise FabricError("index",n,"Malformed OBJ index")
        k=len(values)+raw if raw<0 else raw-1
        require(0<=k<len(values),"index",n,"OBJ references a missing position or UV")
        return k
    for n,line in enumerate(data.splitlines(),1):
        fields=line.split("#",1)[0].strip().split()
        if not fields: continue
        cmd,*args=fields
        if cmd=="v": pos.append(numbers(list(map(float,args[:3])),3,n))
        if cmd=="vt": tex.append(numbers(list(map(float,args[:2])),2,n))
        if cmd=="o" and args: part=args[0]
        if cmd=="f":
            require(len(args)==3,"obj.triangulate",n,"Expected one indexed triangle",
                    "Triangulate n-gons before importing")
            corners=[s.split("/") for s in args]
            faces.append([index(i[0],pos,n) for i in corners])
            uv.append([tex[index(i[1],tex,n)] if len(i)>1 and i[1] else None for i in corners])
            parts.append(part)
    return dict(positions=pos,triangles=faces,cornerUV=uv,panels=parts)


def read_mesh(file):
    p=Path(file)
    return parse_obj(p.read_text()) if p.suffix.lower()==".obj" else json.loads(p.read_text())
class Mesh:
    """One or more oriented manifolds with material UVs and named selections."""
    def __init__(self,raw):
        self.points=[numbers(p,3,f"positions[{i}]") for i,p in enumerate(raw["positions"])]
        vertices=len(self.points)
        require(3<=vertices<=512,"budget.vertices","positions","Require 3 to 512 source positions",
                "Split the asset or provide a lighter render LOD",requested=vertices,limit=512)
        self.ids=list(map(str,raw.get("ids",range(vertices))))
        self.index={k:i for i,k in enumerate(self.ids)}
        require(len(self.ids)==vertices and len(self.index)==vertices,"id.duplicate","ids","Missing or repeated vertex ID")
        self.faces=[tuple(t) for t in raw["triangles"]]
        self.panels=list(map(str,raw.get("panels",["panel"]*len(self.faces))))
        self.face_ids=list(map(str,raw.get("faceIds",range(len(self.faces)))))
        require(0<len(self.faces)<=768,"budget.faces","triangles","Require 1 to 768 render triangles",
                "Split the cloth into separate panels",requested=len(self.faces),limit=768)
        require(len(self.panels)==len(self.faces)==len(self.face_ids)==len(set(self.face_ids)),
                "id.face","triangles","Exactly one unique face ID and one panel per face")
        self.neighbors=defaultdict(set)
        self.incident=defaultdict(list)
        self.sides=defaultdict(list)
        self.owner={}
        seen=set()
        self.areas=[]
        for i,t in enumerate(self.faces):
            at=f"triangles[{i}]"
            require(len(t)==3 and all(type(j)==int and 0<=j<vertices for j in t),
                    "face.index",at,"Three valid zero-based vertex indices required")
            area=mag(normal(self.points,t))*.5
            require(area>1e-12,"face.degenerate",at,"Triangle has zero or negligible area",
                    "Remove zero-length edges and collinear corners",sourceFace=i,areaM2=area)
            key=tuple(sorted(t))
            require(key not in seen,"face.duplicate",at,"Repeated triangle",sourceFace=i)
            seen.add(key)
            self.areas.append(area)
            for a,b in edges(t):
                self.sides[pair(a,b)].append((a,b,i))
                require(self.owner.setdefault(a,self.panels[i])==self.panels[i],
                        "panel.weld",at,"Independent panels must not share a physical node",
                        "Duplicate the boundary and pair the sides with an explicit seam")
                self.neighbors[a].add(b)
                self.neighbors[b].add(a)
                self.incident[a].append(i)
        self.links=sorted(self.sides)
        self.hinges=[]
        self.boundary=set()
        self.rim=[]
        for e in self.links:
            s=self.sides[e]
            if len(s)==1:
                self.boundary.update(e)
                self.rim.append(e)
                continue
            require(len(s)==2,"edge.nonmanifold",str(e),"More than two adjacent triangles",
                    "Separate overlapping shells",faces=[r[2] for r in s])
            (a,b,i),(d,c,j)=s
            require(a==c and b==d,"face.winding",str(e),"Adjacent faces have the same edge direction",
                    "Reverse one incident triangle",faces=[i,j])
            u=next(k for k in self.faces[i] if k not in e)
            v=next(k for k in self.faces[j] if k not in e)
            self.hinges.append((a,b,u,v))
        self._connected()
        self._coordinates(raw)
        self._selections(raw)
        self._seams(raw)
        self._duplicates()

    def _connected(self):
        # A bow-tie vertex may pass every individual edge test.
        for v in range(len(self.points)):
            incident=set(self.incident[v])
            require(incident,"vertex.orphan",self.ids[v],"Vertex is not referenced by a face")
            visit=[incident.pop()]
            while visit:
                f=visit.pop()
                for u in self.faces[f]:
                    if u==v:continue
                    for _,_,j in self.sides[pair(v,u)]:
                        if j in incident:
                            incident.remove(j)
                            visit.append(j)
            require(not incident,"vertex.nonmanifold",self.ids[v],"A vertex has disconnected incident fans")
        ring=defaultdict(set)
        for a,b in self.rim:
            ring[a].add(b)
            ring[b].add(a)
        self.loops=[]
        remaining=set(self.boundary)
        while remaining:
            start=min(remaining)
            ordered=[start]
            previous=None
            while True:
                previous_index=ordered[-1]
                remaining.remove(previous_index)
                nxt=min(ring[previous_index]-{previous})
                if nxt==start:break
                previous=previous_index
                ordered.append(nxt)
            self.loops.append(ordered)
    def _coordinates(self,raw):
        # One shared mass at a UV seam. A distinct render vertex for every
        # distinct texture coordinate. Never weld across a tear boundary.
        primary=raw.get("uv",[None]*len(self.points))
        require(len(primary)==len(self.points),"uv.size","uv","Need one UV per physical node")
        corners=raw.get("cornerUV",[[None]*3 for t in self.faces])
        require(len(corners)==len(self.faces),"uv.faces","cornerUV","One UV triple per triangle")
        self.corner_uv=[]
        self.missing_uv=set()
        self.render_verts=[]
        self.render_faces=[]
        self.uv_seams=set()
        views={}
        self.uv=[None]*len(self.points)
        for i,t in enumerate(self.faces):
            require(len(corners[i])==3,"uv.corners",self.face_ids[i],"Require three coordinates")
            row=[]
            tex=[]
            for j,v in enumerate(t):
                uv=corners[i][j]
                if uv is None: uv=primary[v]
                if uv is None:
                    self.missing_uv.add(v)
                    uv=[0.,0.]
                uv=numbers(uv,2,f"cornerUV[{i}][{j}]")
                if self.uv[v] is not None and self.uv[v]!=uv:self.uv_seams.add(v)
                if self.uv[v] is None:self.uv[v]=uv
                key=(v,uv)
                if key not in views:
                    views[key]=len(views)
                    self.render_verts.append(key)
                row.append(views[key])
                tex.append(uv)
            self.render_faces.append(row)
            self.corner_uv.append(tex)
        require(len(views)<=512,"budget.renderUV","cornerUV","UV islands exceed 512 render vertices",
                "Split material islands into multiple pieces",requested=len(views),limit=512)

    def vertex(self,item,at="selection"):
        index=self.index.get(str(item))
        require(index is not None,"vertex.unknown",at,f"Missing vertex ID {item}")
        return index

    def edge(self,row,at="selection"):
        require(isinstance(row,(list,tuple)) and len(row)==2,"edge.pair",at,"Expected vertex ID pair")
        edge=pair(*[self.vertex(x,at) for x in row])
        require(edge in self.sides,"edge.unknown",at,f"No link for {row}")
        return edge

    def _selections(self,raw):
        self.groups={}
        self.edge_groups={}
        for name,items in raw.get("groups",{}).items():
            if isinstance(items,dict):
                weights={self.vertex(k,name):float(v) for k,v in items.items()}
            else:
                weights={self.vertex(k,name):1. for k in items}
            require(all(0<=v<=1 for v in weights.values()),"group.weight",name,"Weights must be in [0,1]")
            self.groups[name]=weights
        for name,items in raw.get("edgeGroups",{}).items():
            self.edge_groups[name]=[self.edge(q,name) for q in items]
    def _seams(self,raw):
        self.seams=[]
        self.twins=set()
        names=set()
        for s in raw.get("seams",[]):
            name=s["id"]
            require(name not in names,"id.duplicate",name,"Duplicate seam name")
            names.add(name)
            a,b=([self.vertex(v,name) for v in s[k]] for k in ("left","right"))
            require(len(a)==len(b)>=2 and len(set(a+b))==len(a+b),
                    "seam.chain",name,"Seam chains must be equal length, disjoint and ordered")
            for chain in (a,b):
                for first,second in zip(chain,chain[1:]):
                    require(pair(first,second) in self.rim,"seam.boundary",name,
                            "Only consecutive boundary vertices may be stitched")
            for v,w in zip(a,b):
                twin=pair(v,w)
                require(twin not in self.twins and twin not in self.sides,
                        "seam.weld",name,"A stitch must join distinct prepared boundaries")
                self.twins.add(twin)
            self.seams.append(dict(s,left=a,right=b))

    def _duplicates(self):
        # Exact overlaps are a common artifact of exporters. Keep explicitly
        # separate panels, seam twins and declared coincident nodes distinct.
        locations=defaultdict(list)
        for i,p in enumerate(self.points):
            xyz=tuple(round(x,8) for x in p)
            for j in locations[xyz]:
                require(self.owner[i]!=self.owner[j] or pair(i,j) in self.twins,
                        "vertex.weld",self.ids[i],f"Coincident with {self.ids[j]} in the same panel",
                        "Use shared indices for UV seams or a named split for independently moving nodes")
            locations[xyz].append(i)

    def named_rim(self):
        return {pair(self.ids[a],self.ids[b]) for a,b in self.rim}

    def names(self,items):
        return [self.ids[i] for i in items]

    def direction(self,a,b):
        if a in self.missing_uv or b in self.missing_uv:return None
        # Always choose an actual incident UV island for grain, including
        # when an endpoint also appears in a different island.
        _,_,i=self.sides[pair(a,b)][0]
        t=self.faces[i]
        u,v=self.corner_uv[i][t.index(a)],self.corner_uv[i][t.index(b)]
        x,y=v[0]-u[0],v[1]-u[1]
        s=math.hypot(x,y)
        return [x/s,y/s] if s>1e-10 else None

    def stats(self):
        return dict(vertices=len(self.points),faces=len(self.faces),areaM2=sum(self.areas),
                    loops=len(self.loops),boundary=len(self.rim),panels=sorted(set(self.panels)),
                    edges=len(self.links),hinges=len(self.hinges),seams=len(self.twins),
                    renderVertices=len(self.render_verts),splitUV=self.names(sorted(self.uv_seams)),
                    missingUV=self.names(sorted(self.missing_uv)))
def reduce_mesh(source,*,triangles=None,spacing=None,preserve=()):
    """Collapse valid interior links while retaining stable source IDs.

    Constraints use the link condition and geometric non-inversion. Protect
    every boundary, UV split, anchor and named edge. Keep existing vertices
    instead of moving pinned targets or changing the authored rest surface.
    """
    if triangles is None and spacing is None:return source
    if triangles is not None:
        require(type(triangles) is int and triangles>=1,"reduce.budget","triangles","Positive integer expected")
    if spacing is not None:
        require(type(spacing) in (int,float) and 0<spacing<1e4,"reduce.spacing","spacing","Positive metres expected")
    locked=set(source.boundary)|source.uv_seams|{source.vertex(i,"preserve") for i in preserve}
    for values in source.groups.values():locked.update(values)
    for chain in source.edge_groups.values():
        for edge in chain:locked.update(edge)
    faces={i:t for i,t in enumerate(source.faces)}
    p=source.points
    while True:
        if triangles is not None and len(faces)<=triangles:break
        adj=defaultdict(set)
        uses=defaultdict(list)
        for fi,t in faces.items():
            for a,b in edges(t):
                adj[a].add(b)
                adj[b].add(a)
                uses[a].append(fi)
        # Preference for short links and an even distribution of valences.
        candidates=[]
        for v in adj.keys()-locked:
            for u in adj[v]:
                if len(adj[u]&adj[v])!=2:continue
                distance=math.dist(p[v],p[u])
                if triangles is None and distance>=spacing:continue
                penalty=1+.08*max(0,len(adj[v])+len(adj[u])-10)+.08*int(u in locked)
                candidates.append((distance*penalty,v,u))
        candidates.sort()
        collapsed=False
        for _,v,u in candidates:
            edits={}
            for f in uses[v]:
                old=faces[f]
                if u in old:
                    edits[f]=None
                    continue
                new=tuple(u if j==v else j for j in old)
                a=normal(p,old)
                b=normal(p,new)
                if mag(b)<1e-10 or dot(a,b)<.20*mag(a)*mag(b):break
                # Prevent collapsing a whole closed component onto a face.
                if any(set(faces[other])==set(new) for other in uses[u]):break
                edits[f]=new
            else:
                for f,t in edits.items():
                    if t is None: del faces[f]
                    else: faces[f]=t
                collapsed=True
                break
        if not collapsed:
            require(triangles is None,"reduce.protected","triangles",
                "Budget requires removing a rim, panel, UV island, anchor or protected feature",
                "Increase the budget or supply a separate simulation mesh",
                requested=triangles,minimumReached=len(faces),protected=len(locked))
            break
    keep=sorted({v for t in faces.values() for v in t})
    remap={v:i for i,v in enumerate(keep)}
    def uv(i,j,v):
        if v in source.missing_uv:return None
        return source.corner_uv[i][j] if source.faces[i][j]==v else source.uv[v]
    mesh=Mesh(dict(
        positions=[p[i] for i in keep],
        ids=source.names(keep),
        triangles=[[remap[v] for v in t] for t in faces.values()],
        faceIds=[source.face_ids[i] for i in faces],
        panels=[source.panels[i] for i in faces],
        cornerUV=[[uv(i,j,v) for j,v in enumerate(t)] for i,t in faces.items()],
        groups={n:{source.ids[v]:w for v,w in g.items()} for n,g in source.groups.items()},
        edgeGroups={n:[source.names(e) for e in g] for n,g in source.edge_groups.items()},
        seams=[dict(s,left=source.names(s["left"]),right=source.names(s["right"])) for s in source.seams]))
    compatible(source,mesh)
    return mesh


def compatible(view,sim):
    require(Counter(view.owner[v[0]] for v in view.loops)==Counter(sim.owner[v[0]] for v in sim.loops),
            "bind.holes","simulation","Mismatched panel boundary loops",
            "Preserve openings and do not bridge independent panels")
    require(view.named_rim()==sim.named_rim(),"bind.rim","simulation",
            "Boundary connectivity or stable boundary IDs changed",
            "Retain all boundary IDs during reduction")
    def seams(mesh):
        return {s["id"]:(mesh.names(s["left"]),mesh.names(s["right"])) for s in mesh.seams}
    require(seams(view)==seams(sim),"bind.seam","simulation","Seam sides were joined or lost")
    for name,group in view.groups.items():
        other=sim.groups.get(name,{})
        require({view.ids[k]:w for k,w in group.items()}=={sim.ids[k]:w for k,w in other.items()},
                "bind.group",name,"A named vertex selection changed")
    for name,group in view.edge_groups.items():
        require(name in sim.edge_groups and {pair(*view.names(e)) for e in group}==
                {pair(*sim.names(e)) for e in sim.edge_groups[name]},
                "bind.group",name,"A named edge selection changed")
    require(set(view.panels)==set(sim.panels),"bind.panel","simulation","Panel ID was lost")


def map_vertices(view,sim,max_error=.001,max_offset=.05):
    """Return e.g. (triangle, baryB, baryC, signed normal distance)."""
    compatible(view,sim)
    return _project(view,sim,max_error,max_offset,True)


def _project(view,sim,max_error,max_offset,shared_ids):
    records=[]
    for i,t in enumerate(sim.faces):
        a,b,c=(sim.points[v] for v in t)
        x,y=sub(b,a),sub(c,a)
        n=unit(cross(x,y))
        u,v,w=dot(x,x),dot(x,y),dot(y,y)
        det=u*w-v*v
        require(det>1e-24,"bind.singular",i,"Degenerate binding basis")
        records.append((a,x,y,n,u,v,w,1/det))
    stats=[]
    mapping=[]
    for index,p in enumerate(view.points):
        name=view.ids[index]
        existing=sim.index.get(name) if shared_ids else None
        choices=sim.incident[existing] if existing is not None else range(len(sim.faces))
        best=None
        for f in choices:
            if sim.panels[f]!=view.owner[index]: continue
            a,x,y,n,u,v,w,d=records[f]
            q=sub(p,a)
            height=dot(q,n)
            if abs(height)>max_offset: continue
            g,h=dot(x,q),dot(y,q)
            s=(w*g-v*h)*d
            t=(u*h-v*g)*d
            # Clamp near a crease and measure the error in metres, not UVs.
            s=max(s,0.)
            t=max(t,0.)
            total=max(1.,s+t)
            s/=total
            t/=total
            restored=add(add(a,mul(x,s)),add(mul(y,t),mul(n,height)))
            residual=math.dist(restored,p)
            if residual>max_error:continue
            entry=(residual+abs(height)*.02,f,s,t,height,residual)
            if best is None or entry<best:best=entry
        require(best is not None,"binding.unmapped",name,"No triangle on the same physical panel fits",
                "Refine the simulation or adjust the binding distance",vertex=index,
                maxRestErrorM=max_error,maxOffsetM=max_offset)
        _,f,s,t,height,residual=best
        stats.append((residual,abs(height)))
        mapping.append((f,s,t,height))
    bindings=[mapping[i] for i,_ in view.render_verts]
    report=dict(renderVertices=len(bindings),unmapped=0,maxRestErrorM=max(row[0] for row in stats),
                maxNormalOffsetM=max(row[1] for row in stats),
                rmsRestErrorM=math.sqrt(sum(row[0]**2 for row in stats)/len(stats)))
    return bindings,report
def map_variant(view,sim,max_error=.001,max_offset=.05,max_rim_error=.001):
    """Map a separate render LOD to an unchanged simulation mesh.

    A public cooker may reindex every vertex or collapse collinear rim edges.
    Require unique, geometrically matching boundary loops on the same panel.
    Refuse a lossy seam instead of guessing which side should follow a tear.
    """
    require(not view.seams and not sim.seams,"lod.seam","coarse",
            "A decimated stream does not identify paired seam sides",
            "Use the full tearable representation or provide separate panels")
    require(0<=max_rim_error<=.1,"lod.tolerance","coarse","Expected a 0–100 mm boundary tolerance")
    require(set(view.panels)==set(sim.panels) and len(sim.loops)==len(view.loops),
            "lod.topology","coarse","Render LOD changed the panel count or closed a hole")
    def ring(mesh,ids):
        return [mesh.points[i] for i in ids]
    def line_distance(p,a,b):
        d=sub(b,a)
        fraction=min(1.,max(0.,dot(sub(p,a),d)/dot(d,d)))
        return math.dist(add(a,mul(d,fraction)),p)
    def deviation(a,b):
        segments=list(zip(b,b[1:]+b[:1]))
        worst=0.
        for i,p in enumerate(a):
            for q in (p,mul(add(p,a[i-1]),.5)):
                worst=max(worst,min(line_distance(q,x,y) for x,y in segments))
                if worst>max_rim_error:
                    return worst
        return worst
    taken=set()
    error=0.
    for i,path in enumerate(view.loops):
        a=ring(view,path)
        candidates=[]
        for j,other in enumerate(sim.loops):
            if sim.owner[other[0]]!=view.owner[path[0]]:
                continue
            b=ring(sim,other)
            delta=max(deviation(a,b),deviation(b,a))
            if delta<=max_rim_error:
                candidates.append((j,delta))
        require(len(candidates)==1 and candidates[0][0] not in taken,"lod.rim",i,
                "No unique matching boundary for the coarse render stream",
                "Keep the fine mesh, or restore the missing or distorted boundary",
                matches=len(candidates),maxRimErrorM=max_rim_error)
        j,delta=candidates[0]
        error=max(error,delta)
        taken.add(j)
    mapping,report=_project(view,sim,max_error,max_offset,False)
    report["maxRimErrorM"]=error
    report["boundaryLoops"]=len(taken)
    return mapping,report
