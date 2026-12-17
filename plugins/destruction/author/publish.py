"""Publish collection geometry as ordinary rigid engine models.

    from publish import publish
    bodies = {"stone": {"parts": ["ashlar"], "pivot": [2, 1, 0]}}
    pub = publish(p, asset, bodies, base=revision)
    visual = pub["visuals"]["stone"]  # put on a Body at the same pivot
    revision = pub["revision"]

The optional XYZW rotation maps body coordinates to collection coordinates.
Pass bind.binding(...)["publication"] for the complete runtime actor table.
Supply slot overrides as materials={"slot": {"color":"#ab9834", "surface":id}}.
Surface references must already exist in the project. If provenance declares
imported data, preserve its rights as {author, license, distribute} inside
provenance.rights. The default project provenance means original geometry.
Existing models are reusable only when cooker bytes and combined terms agree.
No physics, damage or simulation code runs as part of publication.
"""
from collections import defaultdict
import math
import re

from bind import rotate, IDENTITY
from recipe import verified
from solid import check, digest, plus, scale, sub, vec

# Exterior colour, fresh section, roughness, metallic. Asset slots override
# these project-neutral previews. A slot map can point to an imported PBR set.
PALETTES={
    "glass":("#709dae","#cce5e3",.16,.12),
    "wood":("#805130","#d4a164",.75,.02),
    "stone":("#b29c7e","#e7cca5",.84,.01),
    "brick":("#ae533a","#efa771",.81,.01),
    "concrete":("#80857f","#c0b49e",.76,.01),
    "metal":("#5e7682","#b6cfd0",.29,.86),
    "ceramic":("#267e83","#d39564",.3,.03),
    "ice":("#7baec8","#adfff8",.23,.08),
    "crystal":("#6352b8","#bbaaf4",.19,.25)
}


def _grant(source,identity):
    provenance=source["provenance"]
    rights=provenance.get("rights")
    if rights is None and provenance=={"kind":"project"}:
        return dict(author="Project author",license="Original project geometry",distribute=True)
    # Mesh readback cannot elevate a restricted imported source. Missing or
    # uncertain rights default to a nonredistributable derived asset.
    rights=rights or {}
    allowed=rights.get("distribute") is True
    check(not allowed or (rights.get("license") and rights.get("author")),
          "publish.provenance",identity,"Redistributable derivatives require author and license")
    grant=dict(author=str(rights.get("author") or "Source author unspecified"),
               license=str(rights.get("license") or "Distribution rights not supplied"),
               distribute=allowed)
    if "asset" in provenance:
        # Only a verified original is a distributable derived input.
        model=provenance["asset"]
        stamp=provenance.get("digest")
        if stamp is not None:
            check(isinstance(stamp,str) and re.fullmatch(r"[0-9a-f]{64}",stamp),
                  "publish.provenance",identity,"Supply a lowercase registered model digest")
            grant["derivedFrom"]=[dict(id=model,digest=stamp)]
        else:
            check(not allowed,"publish.provenance",identity,
                  "Reread the source with models.mesh before distributing derivatives")
    return grant


def imported_style(finish):
    """Invert the measured square transfer of the procedural colour input."""
    color=finish["color"]
    ink="".join(f"{round(255*math.sqrt(min(1,max(0,x)))):02x}" for x in color[:3])
    style=dict(color="#"+ink,roughness=finish["roughness"],metallic=finish["metallic"])
    if len(color)==4 and color[3]<1.:
        style["opacity"]=color[3]
    glow=finish.get("glow",[0]*3)
    if max(glow)>0:
        strength=sum(x*y for x,y in zip(color,glow))/max(1.e-9,sum(x*x for x in color[:3]))
        style["emission"]=min(128,max(0,strength))
    return style


def _appearance(name,inside,preset,overrides,source=None):
    a,b,r,m=PALETTES[preset]
    style=dict(color=b if inside else a,roughness=min(1,r+.105) if inside else r,metallic=m)
    if not inside and source is not None:
        style.update(imported_style(source["finish"]))
        if source.get("surface"):
            style["surface"]=source["surface"]
    for key in dict.fromkeys([name] if inside else [preset,name]):
        entry=overrides.get(key,{})
        check(isinstance(entry,dict) and not (set(entry)-{"color","roughness","metallic","surface","emission","opacity"}),
              "publish.material",key,"Unknown style. Use color, roughness, metallic, surface, emission and opacity")
        style.update(entry)
    check(isinstance(style["color"],str) and re.fullmatch(r"#[0-9a-fA-F]{6}",style["color"]),
          "publish.color",name,"Use #RRGGBB")
    for k in ("roughness","metallic","opacity","emission"):
        if k in style:
            n=style[k]
            check(type(n) in (float,int) and 0<=n<=(128 if k=="emission" else 1),
                  "publish.factor",name,"Material factor is outside the engine range",field=k)
    if style.get("surface") is not None:
        check(isinstance(style["surface"],str) and style["surface"],"publish.surface",name,
              "Supply a project surface asset ID")
    return style


def body_geometry(asset,body,materials=None):
    """Return complete body-local mesh streams, provenance and tangent data.

    Every source index remains addressable via corners[i] = (part, index).
    A repeated corner on another material is split to preserve the seam.
    """
    labels=body.get("parts",[])
    check(labels and len(set(labels))==len(labels),"publish.members",labels,
          "Provide unique source part names")
    origin=vec(body.get("pivot"),path="body.pivot")
    q=vec(body.get("rotation",IDENTITY),4,path="body.rotation")
    check(abs(math.hypot(*q)-1)<1e-6,"publish.rotation",q,"Supply a unit XYZW quaternion")
    inv=(*scale(q,-1),q[3])
    batches={}
    maps=defaultdict(dict)
    for part_id in sorted(labels):
        part=asset["parts"].get(part_id)
        check(part,"publish.missing",part_id,"Part was not prepared")
        mesh=part["mesh"]
        profile=part["profile"]["preset"]
        region=asset["regions"][part["region"]]
        grant=_grant(region,part_id)
        for tri in mesh["triangles"]:
            inside=bool(tri["section"])
            slot=tri["material"]
            original=region["provenance"].get("slots",{}).get(slot)
            key=(inside,slot,profile,digest(grant),digest(original))
            if key not in batches:
                style=_appearance(slot,inside,profile,materials or {},original)
                batches[key]=dict(slot=slot,inside=inside,profile=profile,style=style,grant=grant,
                   positions=[],normals=[],uv=[],tangents=[],indices=[],corners=[],faces=[])
            g=batches[key]
            g["faces"].append([part_id,tri["source"],tri["section"]])
            index=maps[key]
            for i in tri["indices"]:
                vertex=(part_id,i)
                if vertex not in index:
                    c=mesh["vertices"][i]
                    index[vertex]=len(index)
                    g["corners"].append(vertex)
                    local=rotate(inv,sub(plus(part["physics"]["pivot"],c["position"]),origin))
                    g["positions"].append(local)
                    g["normals"].append(rotate(inv,c["normal"]))
                    g["tangents"].append(rotate(inv,c["tangent"]))
                    g["uv"].append(c["uv"])
                g["indices"].append(index[vertex])
    rows=[batches[k] for k in sorted(batches)]
    check(0<len(rows)<2048,"publish.material_count",labels,"A body supports 1–2047 material groups")
    return rows

def _model(row):
    g={k:row[k] for k in ("positions","normals","indices","uv")}
    style=row["style"]
    g.update(kind="mesh",color=style["color"],roughness=style["roughness"],metallic=style["metallic"])
    count=len(g["indices"])//3
    check(0<count<=240000 and len(g["positions"])<=240000,"publish.capacity",row["slot"],
          "Split this body's material into smaller parts",triangles=count,vertices=len(g["positions"]))
    # Both levels preserve the interfaces even when a cluster is seen obliquely.
    settings=dict(triangles=count,coarseTriangles=count,clustered=False,mergeStatic=False)
    if style.get("surface"):
        settings["surface"]=style["surface"]
    payload=dict(geometry=g,settings=settings,**row["grant"])
    key="shard-"+digest(payload)[:22]
    visual=dict(kind="model",asset=key)
    for k in ("opacity","emission"):
        if k in style:
            visual[k]=style[k]
    return key,payload,visual


def publish(p,asset,bodies,*,base=None,materials=None,request_key=None,dry_run=False):
    """Prepare a registry of reusable Visuals for a body publication table.

    All body transforms and materials are validated before writing any model.
    Audit and cache receipts preserve original IDs, rights, mesh digests and
    rotated tangents. The renderer derives its tangent frame from normals and
    UVs, since the procedural model schema has no explicit tangent stream.
    """
    verified(asset)
    check(bodies and isinstance(bodies,dict),"publish.empty",asset["id"],"Supply a map of actor IDs to bodies")
    current=p.call("session.attach")["revision"]
    source=base or current
    check(source==current,"publish.stale",source,"Base revision is stale",actual=current)
    visuals,metadata,models={},{},{}
    for name,body in sorted(bodies.items()):
        streams=body_geometry(asset,body,materials)
        pieces=[]
        data=[]
        for row in streams:
            model,payload,visual=_model(row)
            models[model]=payload
            pieces.append(visual)
            data.append(dict(asset=model,slot=row["slot"],inside=row["inside"],profile=row["profile"],
                   style=row["style"],triangles=len(row["indices"])//3,vertices=len(row["positions"]),
                   corners=row["corners"],tangents=row["tangents"],faces=row["faces"],uvHash=digest(row["uv"])))
        visuals[name]=pieces[0] if len(pieces)==1 else dict(kind="group",parts=pieces)
        metadata[name]=dict(parts=body["parts"],pivot=body["pivot"],rotation=body.get("rotation",IDENTITY),slots=data)
    token=request_key or "surface/"+digest([source,asset["hash"],sorted(models)])[:18]
    staged={}
    catalog={}
    cursor=None
    while True:
        req=dict(revision=source,limit=125)
        if cursor:
            req["cursor"]=cursor
        listing=p.call("asset.list",**req)
        catalog.update({r["id"]:r for r in listing["rows"]})
        cursor=listing.get("cursor")
        if not cursor:
            break
    for key,payload in models.items():
        # Probe every cook first, including supplied material references.
        unused=key
        while unused in catalog:
            unused="check-"+digest(unused)[:22]
        probe=p.call("models.prepare",base=source,id=unused,dryRun=True,**payload)
        details=probe["details"]
        if key in catalog:
            known=p.call("asset.inspect",id=key,revision=source,verify=True)["asset"]
            # Surface inputs can have stricter terms than the generated
            # geometry. Compare the combined cooker licence and grant.
            grant=details
            check(known["digest"]==details["digest"] and known["format"]=="model" and
                  known["distribute"]==grant["distribute"] and known["license"]==grant["license"] and
                  known["author"]==grant["author"],
                  "publish.cache",key,"The prepared reference disagrees with the existing asset")
        staged[key]=dict(reused=key in catalog,digest=details["digest"],inputs=details["inputs"],
             author=details["author"],license=details["license"],distribute=details["distribute"],
             bytes=details["bytes"],
             variants=details["report"]["preparation"]["variants"],geometry=digest(payload["geometry"]))
    if not dry_run:
        for key,payload in models.items():
            if key in catalog:
                continue
            row=p.call("models.prepare",base=current,id=key,requestKey=f"{token}/{key}",**payload)
            check(row["details"]["digest"]==staged[key]["digest"],"publish.changed",key,
                  "Prepared model disagrees with preview")
            current=row["revision"]
    return dict(base=source,revision=current,collection=asset["hash"],visuals=visuals,bodies=metadata,
                models=staged,dryRun=dry_run,
                sources={k:dict(digest=r["sourceHash"],provenance=r["provenance"])
                         for k,r in asset["regions"].items()})
