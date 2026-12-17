"""Shared-interface reconstruction and inspectable material response."""
from collections import defaultdict
import math
import json
from pathlib import Path
from solid import (EPS, area_vector, basis, check, dot, edges, lerp, mean, pkey,
                   plus, scale, sub, tag, unit, vec)

PRESETS=json.loads(Path(__file__).with_name("materials.json").read_text())


def response(preset, *layers):
    check(preset in PRESETS,"material.unknown",preset,"Unknown material preset")
    from copy import deepcopy
    values=deepcopy(PRESETS[preset])
    origin={k:"preset/"+preset for k in values}
    for label,overrides in layers:
        for key,value in overrides.items():
            check(key in values,"material.key",label,"Unknown response property",field=key)
            values[key]=value
            origin[key]=label
    limits=dict(density=(.001,1e5),friction=(0,4),restitution=(0,1),
                brittleness=(0,1),resistance=(.00001,1e4),retention=(0,1))
    for key,(a,b) in limits.items():
        value=values[key]
        check(type(value) in (float,int) and a<=value<=b,
              "material.range",origin[key],"Invalid response value",field=key,min=a,max=b)
    check(isinstance(values["interior"],str) and values["interior"],
          "material.interior",preset,"Interior material token is required")
    effect=values["cosmetic"]
    check(isinstance(effect,dict) and set(effect)=={"count","style"} and type(effect.get("count")) is int and
          0<=effect["count"]<=1024 and effect["style"] in ("chip","shard","splinter","grit","flake","prism"),
          "material.cosmetic",preset,"Choose a style and integer count from zero to 1024")
    return dict(preset=preset,values=values,origin=origin)


def signed(a,b,p):
    return (b[0]-a[0])*(p[1]-a[1])-(b[1]-a[1])*(p[0]-a[0])


def overlay(a,b):
    """Unite split coplanar contacts by intersecting each convex polygon pair."""
    # The second surface points in the opposite direction in the section frame.
    points=list(a)
    for start,stop in edges(b[::-1]):
        next_points=[]
        for p,q in edges(points):
            x,y=signed(start,stop,p),signed(start,stop,q)
            if x>=-1.e-10:
                next_points.append(p)
            if x>1.e-10 and y< -1.e-10 or x< -1.e-10 and y>1.e-10:
                next_points.append(lerp(p,q,x/(x-y)))
        points=next_points
        if len(points)<3:
            return 0.,None
    # Fan quadrature with an explicit origin avoids errors at large offsets.
    origin=points[0]
    area=su=sv=0.
    for a,b in zip(points[1:],points[2:]):
        weight=signed(origin,a,b)*.5
        area+=weight
        su+=weight*(origin[0]+a[0]+b[0])/3
        sv+=weight*(origin[1]+a[1]+b[1])/3
    # Endpoints of independently clipped cells can differ by one grid
    # quantum. A run of touching edges has no structural contact area.
    perimeter=sum(math.dist(a,b) for a,b in edges(points))
    if area<max(1.e-11,EPS*perimeter):
        return 0.,None
    return area,(su/area,sv/area)


def interfaces(parts,planes):
    result=[]
    source=defaultdict(list)
    for name,solid in sorted(parts.items()):
        for f in solid:
            if f.section:
                source[f.section].append((name,f))
    for key,rows in sorted(source.items()):
        plane=planes[key]
        n=plane["normal"]
        u,v=basis(n)
        origin=scale(n,plane["level"])
        negative=[]
        positive=[]
        for name,f in rows:
            out=negative if dot(area_vector(f.points),n)>0 else positive
            out.append((name,[(dot(p,u),dot(p,v)) for p in f.points],f.material))
        patch=defaultdict(list)
        for i,a,mat in negative:
            for j,b,_ in positive:
                if i==j: continue
                area,point=overlay(a,b)
                if point is not None:
                    c=plus(origin,plus(scale(u,point[0]),scale(v,point[1])))
                    patch[i,j,mat].append((area,c))
        for (a,b,mat),cells in sorted(patch.items()):
            area=sum(x for x,_ in cells)
            p=tuple(math.fsum(m*v[i] for m,v in cells)/area for i in range(3))
            pair=sorted((a,b))
            result.append(dict(id=f"join/{key}/{pair[0]}/{pair[1]}",first=a,second=b,
                section=key,centre=pkey(p),area=area,normal=n,gap=plane["gap"],surface=mat))
    return result


def resolve(collection,parts,planes,joins=(),override=None,compiled=None):
    bonds=interfaces(parts,planes)
    seen=set()
    requested={}
    exponent=collection.get("areaExponent",.5)
    check(type(exponent) in (float,int) and 0<=exponent<=2,"join.exponent","areaExponent",
          "Area exponent must lie in [0,2]")
    for entry in joins:
        key=entry["id"]
        a,b=entry["first"],entry["second"]
        check(a in parts and b in parts and a!=b,"join.parts",key,"Expected two distinct known members")
        requested[key]=entry
        check(type(entry.get("area")) in (float,int) and 0<entry["area"]<1e9,"join.area",key,"A declared join requires positive contact area")
        bonds.append(dict(id=key,first=a,second=b,centre=vec(entry["centre"]),
                    normal=unit(vec(entry["normal"])),section=None,gap=0.,
                    area=entry["area"],surface=entry.get("surface","mount")))
    changes=override or {}
    for item in bonds:
        key=item["id"]
        check(key not in seen,"join.duplicate",key,"Repeated connection")
        seen.add(key)
        settings=changes.get(key,{})
        name=collection["id"]
        first,second=item["first"],item["second"]
        material=collection.get("material","stone")
        layers=[("collection/"+name,collection.get("properties",{}))]
        if compiled and compiled[first]["region"]==compiled[second]["region"]:
            region=compiled[first]["region"]
            for spec in collection.get("regions",[]):
                if spec["id"]==region:
                    material=spec.get("material",material)
                    layers.append(("region/"+region,spec.get("properties",{})))
        for cluster in collection.get("clusters",[]):
            if {first,second}<=set(cluster.get("members",[])):
                if "material" in cluster:
                    material=cluster["material"]
                    layers=[]
                layers.append(("cluster/"+cluster["id"],cluster.get("properties",{})))
        primary=requested.get(key,{})
        for origin,item_settings in (("join/",primary),("connection/",settings)):
            if "material" in item_settings:
                material=item_settings["material"]
                layers=[]
            layers.append((origin+key,item_settings.get("properties",{})))
        profile=response(material,*layers)
        values=profile["values"]
        # Use an area exponent chosen by the project. A normalized input of
        # one means the preset's nominal single-event threshold for 1 m².
        strength=values["resistance"]*item["area"]**exponent
        explicit="threshold" in settings or "threshold" in primary
        item.update(response=profile,key=tag([name,key]),areaExponent=exponent,
                    thresholdSource=("connection/"+key if "threshold" in settings else
                        "join/"+key) if explicit else profile["origin"]["resistance"],
                    strength=settings.get("threshold",primary.get("threshold",strength)),
                    retention=values["retention"],brittleness=values["brittleness"])
        check(type(item["strength"]) in (float,int) and 0<item["strength"]<1e6,"join.strength",key,"Expected a positive bounded threshold")
    orphaned=sorted(set(changes)-seen)
    return bonds,orphaned
