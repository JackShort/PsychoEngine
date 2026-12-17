"""Versioned Destruction preparation, preview and source validation."""
from collections import defaultdict
from copy import deepcopy
from dataclasses import replace
from pathlib import Path
import argparse
import json
import math
import sys

from bonds import resolve, response
from pattern import Pattern
from source import cooked_source
from solid import (EPS, ZERO, Corner, Face, Problem, area_vector, bounds, box, check, cross,
                   cuts, digest, dot, flat, length, mean, moments, pkey, plus, scale,
                   source_mesh, sub, tag, unit, validate, vec)

SCHEMA=1
VERSION="0.2.0"
HERE=Path(__file__).resolve().parent


def transform(solid,pose):
    offset=vec(pose.get("translation",ZERO))
    q=vec(pose.get("rotation",[0,0,0,1]),4)
    size=vec(pose.get("scale",(1,1,1)))
    check(min(size)>0 and abs(1-math.hypot(*q))<.0001,"transform.invalid","transform",
          "Require a unit quaternion and positive XYZ scale")

    def rotate(v):
        t=scale(cross(q,v),2.)
        return plus(v,plus(scale(t,q[3]),cross(q,t)))

    def apply(c):
        p=rotate(tuple(x*s for x,s in zip(c.p,size)))
        n=rotate(tuple(x/s for x,s in zip(c.normal,size)))
        t=rotate(tuple(x*s for x,s in zip(c.tangent,size)))
        return Corner(pkey(plus(p,offset)),c.uv,unit(n),unit(t))
    return [replace(f,corners=tuple(map(apply,f.corners))) for f in solid]


def thicken(solid,amount,material,uvscale):
    """Extrude an explicitly selected planar open surface along its negative normal."""
    check(amount>1.e-5,"sheet.depth","thickness","Supply positive thickness in metres")
    n=unit(area_vector(solid[0].points))
    centre=solid[0].points[0]
    check(all(dot(n,unit(area_vector(f.points)))>.999999 and
              all(abs(dot(sub(p,centre),n))<EPS for p in f.points) for f in solid),
          "sheet.flat","source","An extrusion requires a consistently oriented plane")
    offset=scale(n,-amount)
    out=list(solid)
    for face in solid:
        corners=tuple(c._replace(p=pkey(plus(c.p,offset)),normal=scale(c.normal,-1))
                      for c in reversed(face.corners))
        out.append(replace(face,corners=corners,source="reverse/"+face.source))
    for k,(a,b) in enumerate(cuts(solid)):
        out.append(flat([a,b,plus(b,offset),plus(a,offset)],material,f"rim/{k}",uvscale=uvscale))
    return out
def draw_mesh(faces,origin):
    """Return a pivot-relative, indexed triangle mesh without losing seams."""
    lookup={}
    triangles=[]
    for f in faces:
        for tri in f.triangles():
            positions=[c.p for c in tri]
            check(length(area_vector(positions))>1.e-14,"mesh.degenerate",f.source,
                  "Cut produced a degenerate triangle")
            if f.section:
                a,b,c=[corner.uv for corner in tri]
                det=(b[0]-a[0])*(c[1]-a[1])-(c[0]-a[0])*(b[1]-a[1])
                check(abs(det)>1.e-15,"mesh.uv",f.source,"Singular interior UVs")
            ids=[lookup.setdefault(c,len(lookup)) for c in tri]
            triangles.append(dict(indices=ids,material=f.material,source=f.source,section=f.section))
    return dict(vertices=[dict(position=pkey(sub(c.p,origin)),normal=c.normal,
                          uv=c.uv,tangent=c.tangent) for c in lookup],triangles=triangles)


def store_faces(faces):
    return [dict(source=f.source,material=f.material,section=f.section,corners=f.corners) for f in faces]


def load_faces(record):
    return [Face(tuple(Corner(*map(tuple,c)) for c in f["corners"]),
                 f["material"],f["source"],f["section"]) for f in record]


def name(label):
    import re
    check(isinstance(label,str) and re.fullmatch("[a-zA-Z][a-zA-Z0-9_.-]{0,95}",label),
          "name.invalid",label,"Use up to 96 alphanumeric characters, underscores, dots and hyphens")
    return label


def source_records(recipe):
    groups=recipe.get("regions")
    check(bool(groups)!=("source" in recipe),"source.ambiguous",recipe["id"],
          "Declare one source or a list of source regions")
    return groups or [dict(id=recipe["id"],**{k:recipe[k] for k in
            ["source","pivot","transform","thickness","attachments"] if k in recipe})]
def region(recipe,group,cached,changes):
    label=name(group["id"])
    source=group["source"]
    mode=group.get("mode",recipe.get("mode","structural"))
    check(mode in ("physical","structural","cosmetic"),"region.mode",label,
          "Choose physical, structural or cosmetic")
    preset=group.get("material",recipe.get("material","stone"))
    profile=response(preset,("collection/"+recipe["id"],recipe.get("properties",{})),
                     ("region/"+label,group.get("properties",{})))
    options=group.get("fracture",recipe.get("fracture",{"pattern":"existing"}))
    interior=group.get("interior",recipe.get("interior",{}))
    material=interior.get("material",profile["values"]["interior"])
    check(isinstance(material,str) and material,"material.interior",label,
          "Provide the interior material slot")
    check(interior.get("textureSize",512)>0,"uv.textureSize",label,"Expected positive texture size")
    uv_scale=interior.get("texelsPerMetre",512)/interior.get("textureSize",512)
    check(0<uv_scale<=4096,"uv.density",label,"Use a positive number of tiles per metre")
    fingerprint=digest([VERSION,"solid-3",recipe["id"],group,mode,profile,options,material,uv_scale])
    if cached and cached["hash"]==fingerprint:
        changes["reused"].append(label)
        return deepcopy(cached)
    changes["rebuilt"].append(label)
    raw=source_mesh(source)
    repairs=[]
    if "thickness" in group:
        raw=thicken(raw,group["thickness"],material,uv_scale)
        repairs.append(dict(operation="extrude",depth=group["thickness"],axis="negativeNormal"))
    faces=transform(raw,group.get("transform",{}))
    before=validate(faces,profile["values"]["density"])
    pattern=Pattern(label,options,material,uv_scale)
    pieces={}
    for key,fragment in pattern.pieces(faces):
        if key==label+".part":
            key=label
        pieces[key]=store_faces(fragment)
    check(pieces,"region.empty",label,"The recipe removed all pieces")
    relief=None
    if options.get("surfaceNoise"):
        from relief import roughen
        cells,summary=roughen({k:load_faces(v) for k,v in pieces.items()},pattern.planes,
                              options["surfaceNoise"],options.get("seed",0))
        if summary:
            relief={k:store_faces(v) for k,v in cells.items()}
            pattern.notes.append(dict(code="relief",region=label,**summary))
    pivot=group.get("pivot")
    if pivot is not None:
        pivot=vec(pivot)
    return dict(id=label,hash=fingerprint,sourceHash=digest(source),
                mode=mode,profile=profile,attachments=group.get("attachments",{}),
                original=before,sites=pattern.points,pivot=pivot,planes=pattern.planes,
                pieces=pieces,relief=relief,notes=pattern.notes+source.get("provenance",{}).get("warnings",[]),repairs=repairs,
                provenance=source.get("provenance",dict(kind="project")))


def hierarchy(recipe,part_ids):
    clusters={}
    parent={}
    for spec in recipe.get("clusters",[]):
        label=name(spec["id"])
        check(label not in clusters and label not in part_ids,"cluster.duplicate",label,
              "Cluster and fragment identifiers must be distinct")
        check(len(spec["members"])>0,"cluster.empty",label,"Empty cluster")
        for child in spec["members"]:
            check(child not in parent,"cluster.owner",child,"A member has more than one parent")
            parent[child]=label
        clusters[label]=dict(spec,key=tag([recipe["id"],"cluster",label]))
    all_ids=set(clusters)|set(part_ids)
    for child in parent:
        check(child in all_ids,"cluster.missing",child,"Unknown cluster member")
    def descend(label,seen):
        if label in part_ids:
            return [label]
        check(label not in seen,"cluster.cycle",label,"Circular reference")
        return sorted(item for k in clusters[label]["members"] for item in descend(k,seen|{label}))
    for label,spec in clusters.items():
        spec["leaves"]=descend(label,set())
    return clusters,parent


def compound(properties):
    """Sum the inertia tensors about the common centroid using the parallel axis theorem."""
    from solid import diagonalize
    mass=math.fsum(item["mass"] for item in properties)
    volume=math.fsum(item["volume"] for item in properties)
    centre=tuple(math.fsum(item["mass"]*item["centre"][i] for item in properties)/mass
                 for i in range(3))
    tensor=[[0.]*3 for _ in range(3)]
    for item in properties:
        r=sub(item["centre"],centre)
        for i in range(3):
            for j in range(3):
                offset=(dot(r,r) if i==j else 0)-r[i]*r[j]
                tensor[i][j]+=item["inertia"][i][j]+item["mass"]*offset
    principal,axes=diagonalize(tensor)
    lower,upper=bounds(p for item in properties for p in item["bounds"])
    size=sub(upper,lower)
    origin=mean([lower,upper])
    return dict(mass=mass,volume=volume,centre=centre,pivot=centre,bounds=[lower,upper],
                inertia=tensor,principal=principal,axes=axes,proxy=dict(type="box",
                halfExtents=scale(size,.5),centre=origin,offset=sub(origin,centre),
                relativeExcess=math.prod(size)/volume-1,excessVolume=math.prod(size)-volume),
                compound=[p["proxy"] for p in properties])


def groups(recipe,parts,clusters):
    selections={}
    for entry in recipe.get("groups",[]):
        label=name(entry["id"])
        check(label not in parts and label not in clusters and label not in selections,
              "group.duplicate",label,"Group identifiers must be unique")
        leaves=[]
        for member in entry["members"]:
            check(member in parts or member in clusters,"group.unknown",member,"Unknown member")
            leaves.extend(clusters[member]["leaves"] if member in clusters else [member])
        check(leaves,"group.empty",label,"A selection must have at least one member")
        selections[label]=dict(id=label,key=tag([recipe["id"],"group",label]),
                               leaves=sorted(set(leaves)))
    return selections


def anchors(recipe,parts,clusters,selections):
    result={}
    assigned=set()
    for item in recipe.get("anchors",[]):
        group=name(item["group"])
        key=name(item.get("id","pin."+group))
        check(key not in result,"anchor.duplicate",key,"Repeated anchor identifier")
        if group in parts:
            leaves=[group]
        else:
            obj=clusters.get(group,selections.get(group))
            check(obj is not None,"anchor.missing",group,"Missing group")
            leaves=obj["leaves"]
        check(not assigned.intersection(leaves),"anchor.conflict",key,
              "A selected member is already pinned",duplicates=sorted(assigned.intersection(leaves)))
        assigned.update(leaves)
        target=name(item.get("target","world"))
        check(all(parts[p]["mode"]!="cosmetic" for p in leaves),"anchor.cosmetic",key,
              "Cosmetic fragments cannot support a structure")
        result[key]=dict(id=key,key=tag([recipe["id"],"anchor",key]),target=target,
                         local=vec(item.get("local",ZERO)),leaves=leaves)
    return result


def check_overlap(parts):
    result=[]
    objects=sorted(k for k,p in parts.items() if p["mode"]!="cosmetic")
    for i,a in enumerate(objects):
        left,right=parts[a]["physics"]["bounds"]
        for b in objects[i+1:]:
            lo,hi=parts[b]["physics"]["bounds"]
            gap=[min(x,y)-max(c,d) for x,y,c,d in zip(right,hi,left,lo)]
            if min(gap)>EPS:
                result.append(dict(first=a,second=b,volume=math.prod(gap)))
    return result


def verified(asset):
    check(asset.get("version")==SCHEMA and asset.get("solver")==VERSION,
          "asset.version","solver","Unsupported solver version","Run prepare again")
    check(asset.get("hash")==digest({k:v for k,v in asset.items() if k!="hash"}),
          "asset.digest","hash","Derived asset was edited","Review the source recipe and rebuild")
    return asset


def prepare(recipe,previous=None):
    recipe=deepcopy(recipe)
    label=name(recipe["id"])
    cache=verified(previous)["regions"] if previous else {}
    check(previous is None or previous["id"]==label,"asset.identity",label,
          "A previous revision must refer to this collection")
    changes=dict(reused=[],rebuilt=[])
    regions={}
    parts={}
    faces={}
    planes={}
    for group in source_records(recipe):
        key=group["id"]
        check(key not in regions,"region.duplicate",key,"Duplicate region")
        item=region(recipe,group,cache.get(key),changes)
        regions[key]=item
        planes.update(item["planes"])
        for identifier,fragment in sorted(item["pieces"].items()):
            check(identifier not in parts,"part.duplicate",identifier,"Piece names must be unique")
            parts[identifier]=dict(id=identifier,key=tag([label,"part",identifier]),
                              mode=item["mode"],region=key)
            faces[identifier]=load_faces(fragment)
    check(len(parts)<=1024,"collection.limit",label,"Prepare at most 1024 parts per asset")
    clusters,parent=hierarchy(recipe,parts)
    selections=groups(recipe,parts,clusters)
    supports=anchors(recipe,parts,clusters,selections)
    for key,part in parts.items():
        info=regions[part["region"]]
        profile=info["profile"]
        ancestry=[]
        node=key
        while node in parent:
            node=parent[node]
            ancestry.insert(0,node)
        for c in ancestry:
            spec=clusters[c]
            previous_values=profile
            preset=spec.get("material",profile["preset"])
            edits=spec.get("properties",{})
            profile=response(preset,("cluster/"+c,edits)) if "material" in spec else response(
                preset,("previous",profile["values"]),("cluster/"+c,edits))
            profile["origin"]={field:previous_values["origin"][field] if origin=="previous"
                               else origin for field,origin in profile["origin"].items()}
        geometry=load_faces(info["relief"][key]) if info["relief"] else faces[key]
        if profile["values"]["interior"]!=info["profile"]["values"]["interior"]:
            region_spec=next(r for r in source_records(recipe) if r["id"]==part["region"])
            if "material" not in region_spec.get("interior",recipe.get("interior",{})):
                geometry=[replace(face,material=profile["values"]["interior"]) if face.section
                          else face for face in geometry]
        physics=validate(geometry,profile["values"]["density"])
        if info["pivot"] is not None and len(info["pieces"])==1:
            physics["pivot"]=info["pivot"]
        mesh=draw_mesh(geometry,physics["pivot"])
        part.update(physics=physics,digest=digest(mesh),mesh=mesh,profile=profile,ancestry=ancestry)
    totals={}
    warnings=[]
    for key,r in regions.items():
        v=sum(parts[k]["physics"]["volume"] for k in r["pieces"])
        before=r["original"]["volume"]
        difference=(before-v)/before
        zero_gap=not any(p["gap"] for p in r["planes"].values())
        check(difference>=-.01 and (not zero_gap or abs(difference)<=.01),
              "volume.conservation",key,"Fracture changed enclosed volume beyond tolerance",
              beforeM3=before,afterM3=v)
        totals[key]=dict(beforeM3=before,afterM3=v,relativeLoss=difference,zeroGap=zero_gap)
        warnings.extend(r["notes"])
        if r["original"]["shells"]>1:
            warnings.append(dict(code="disconnected",region=key,shells=r["original"]["shells"]))
    physical={k:p for k,p in parts.items() if p["mode"]!="cosmetic"}
    def aggregate(keys):
        props=[physical[k]["physics"] for k in sorted(keys) if k in physical]
        return compound(props) if props else None
    for spec in clusters.values():
        spec["physics"]=aggregate(spec["leaves"])
    # Resolve outer clusters before inner ones so individual edits win.
    def level(spec):
        ancestors=parts[spec["leaves"][0]]["ancestry"]
        return ancestors.index(spec["id"]),spec["id"]
    ordered=sorted(clusters.values(),key=level)
    effective=dict(recipe,clusters=[dict(c,members=c["leaves"]) for c in ordered])
    solid={k:faces[k] for k in physical if parts[k]["mode"]=="structural"}
    bonds,orphaned=resolve(effective,solid,planes,recipe.get("joins",[]),recipe.get("edits"),parts)
    if orphaned:
        warnings.append(dict(code="orphaned",connections=orphaned))
    ids=[item["key"] for group in (parts,clusters,supports,selections) for item in group.values()]
    ids.extend(b["key"] for b in bonds)
    check(len(set(ids))==len(ids),"key.collision",label,
          "Typed identifiers collided","Change one of the authored names before publishing")
    overlaps=check_overlap(parts)
    if overlaps:
        warnings.append(dict(code="box.overlap",pairs=len(overlaps),
                             action="Inspect the principal box proxies or revise the overlapping extents"))
    budgets=dict(activeBodies=32,cosmeticPieces=800,releasesPerTick=8)
    budgets.update(recipe.get("budgets",{}))
    for k,cap in [("activeBodies",1024),("cosmeticPieces",65536),("releasesPerTick",1024)]:
        n=budgets[k]
        check(type(n) is int and (0 if k=="cosmeticPieces" else 1)<=n<=cap,
              "budget.range",k,"Invalid release budget",maximum=cap)
    intact=aggregate(physical)
    asset=dict(version=SCHEMA,solver=VERSION,id=label,units="m",key=tag(["collection",label]),
               recipe=recipe,regions=regions,parts=parts,intact=intact,groups=selections,
               clusters=clusters,anchors=supports,bonds=bonds,budgets=budgets,
               warnings=warnings,volume=totals,proxyOverlaps=overlaps,orphaned=orphaned)
    asset["hash"]=digest(asset)
    return asset,dict(id=asset["hash"],base=previous["hash"] if previous else None,
                      recipeHash=digest(recipe),changes=changes,
                      repairs=[dict(region=k,**r) for k,entry in regions.items() for r in entry["repairs"]],
                      warnings=warnings,orphaned=orphaned,physical=len(physical),
                      cosmetic=len(parts)-len(physical),connections=len(bonds),
                      triangles=sum(p["physics"]["triangles"] for p in parts.values()),
                      massKg=intact and intact["mass"],volume=totals,
                      bytes=len(json.dumps(asset,separators=(",",":")).encode()))
