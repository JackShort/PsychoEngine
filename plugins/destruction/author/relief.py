"""Deterministic, complementary relief on otherwise flat fracture surfaces."""
from collections import defaultdict
import math
from solid import (EPS,Face,Corner,area_vector,check,dot,edges,length,mean,
                   pkey,plus,scale,sub,tag,unit)


def facet(face,vertices):
    n=unit(area_vector([c.p for c in vertices]),path=face.source)
    tangent=vertices[0].tangent
    t=unit(sub(tangent,scale(n,dot(n,tangent))),path=face.source)
    return Face(tuple(c._replace(normal=n,tangent=t) for c in vertices),
                face.material,face.source,face.section)


def envelope(p,normal,limits):
    """Conservative displacement budget inside two adjacent convex cells."""
    value=math.inf
    for n,h in limits:
        cosine=abs(dot(n,normal))
        if cosine<1.e-7:
            continue
        inside=h-dot(n,p)
        if inside<=EPS:
            return 0.
        value=min(value,inside/cosine)
    return value*.2


def roughen(faces,planes,option,seed):
    """Move both surfaces together. Preserve perimeter and projected bond area."""
    settings=option if isinstance(option,dict) else {"amplitude":option}
    amplitude=settings["amplitude"]
    check(type(amplitude) in (int,float) and 0<=amplitude<=1.,
          "noise.amplitude","surfaceNoise","Amplitude must be 0–1 metre")
    check(not set(settings)-{"amplitude","seed"},"noise.options","surfaceNoise",
          "Use amplitude and optional seed")
    seed=settings.get("seed",seed)
    if amplitude==0:
        return faces,None
    faces,snapped=match_corners(faces)
    patches=defaultdict(list)
    limits=defaultdict(list)
    for key,rows in sorted(faces.items()):
        for i,f in enumerate(rows):
            n=unit(area_vector(f.points))
            limits[key].append((n,dot(n,f.points[0]),f.section))
            if f.section:
                patches[(f.section,tuple(sorted(f.points)))].append((key,i))
    output={}
    report=dict(amplitudeM=amplitude,seed=seed,matchedCorners=snapped,paired=0,unpaired=0,vertices=0,peakM=0.)
    for (section,perimeter),matches in sorted(patches.items()):
        if len(matches)!=2 or planes[section]["gap"]:
            report["unpaired"]+=len(matches)
            continue
        axis=planes[section]["normal"]
        other=[(n,h) for key,_ in matches for n,h,which in limits[key] if which!=section]
        shared={}
        for key,index in matches:
            src=faces[key][index]
            fragments=[]
            origin=Corner(pkey(mean(perimeter)),mean([v.uv for v in src.corners]),
                          src.corners[0].normal,src.corners[0].tangent)
            for a,b in edges(src.corners):
                edge=tuple(sorted([a.p,b.p]))
                triplet=(a,b,origin)
                if edge not in shared:
                    point=mean([*edge,origin.p])
                    width=length(area_vector([*edge,origin.p]))/math.dist(*edge)
                    scale_limit=min(width*.28,envelope(point,axis,other),amplitude)
                    salt=tag([section,edge,seed])/2147483648.-1.
                    depth=salt*scale_limit
                    shared[edge]=pkey(plus(point,scale(axis,depth))) if abs(depth)>EPS else None
                    if shared[edge] is not None:
                        report["vertices"]+=1
                        report["peakM"]=max(report["peakM"],abs(depth))
                if shared[edge] is None:
                    fragments.append(facet(src,triplet))
                    continue
                inset=Corner(shared[edge],mean([c.uv for c in triplet]),a.normal,a.tangent)
                for v,w in edges(triplet):
                    fragments.append(facet(src,(v,w,inset)))
            output[key,index]=fragments
        report["paired"]+=1
    check(report["vertices"],"noise.noMatch","surfaceNoise",
          "No pair of compatible closed interfaces with clearance",
          "Choose zero joint spacing or a less complex fracture pattern")
    return ({name:[child for i,f in enumerate(rows) for child in output.get((name,i),[f])]
             for name,rows in faces.items()},report)
def match_corners(faces):
    """Pair independent half-space intersections within clipping tolerance."""
    from itertools import product
    from dataclasses import replace
    size=EPS*4
    buckets=defaultdict(list)
    matches={}
    boundary=sorted({p for rows in faces.values() for f in rows if f.section for p in f.points})
    offsets=list(product((-1,0,1),repeat=3))
    for p in boundary:
        cell=tuple(math.floor(x/size) for x in p)
        near=[(math.dist(p,q),q) for delta in offsets
              for q in buckets.get(plus(cell,delta),()) if math.dist(p,q)<=size]
        if near:
            matches[p]=min(near)[1]
        else:
            buckets[cell].append(p)
    def updated(f):
        return replace(f,corners=tuple(c._replace(p=matches.get(c.p,c.p)) for c in f.corners))
    return {name:list(map(updated,rows)) for name,rows in faces.items()},len(matches)
