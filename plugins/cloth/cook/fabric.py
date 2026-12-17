"""Cloth asset compiler. Output data is independent of the running physics host."""
import argparse
from functools import lru_cache
import json
import math
import struct
from pathlib import Path

from topology import (Mesh,FabricError,read_mesh,stable,digest,require,numbers,
                      reduce_mesh,map_vertices,pair,add,mul,unit,cross)
from paint import paint,weights,bounded

LIMITS=dict(nodes=96,triangles=160,links=256,hinges=224,stitches=64,mounts=16,
            renderVertices=512,renderFaces=768)
SPACES=("entity","world","socket","bone")
MODES=("pin","tether","drive","backstop","maxDistance")
TUNING={"active","authority","substeps","iterations","selfContact","continuous","contactBudget",
        "collisionGroup","collisionMask","quality","teleport","lift"}


def pad(values,n,zero=0):
    out=list(values)
    require(len(out)<=n,"budget.shape","padding","Array exceeds declared capacity",
            requested=len(out),limit=n)
    return out+[zero]*(n-len(out))


def flatten(rows): return [v for row in rows for v in row]


def index_map(keys):
    result={str(k):stable(k) for k in keys}
    require(len(set(result.values()))==len(result),"id.collision","ids","Hash collision","Rename one ID")
    return result


def pose(v,q,offset):
    if q is None:return add(v,offset)
    q=numbers(q,4,"orientation")
    require(abs(math.hypot(*q)-1)<1e-4,"rotation","orientation","Unit quaternion required")
    cross1=mul(cross(q[:3],v),2)
    return add(add(v,offset),add(mul(cross1,q[3]),cross(q[:3],cross1)))


def anchors(mesh,items,fabric,rig,mode,root):
    names={}
    mounts=[]
    skeletal={}
    slots=[0]*len(mesh.points)
    points=[[0.,0.,0.]]*len(slots)
    normals=[[0.,0.,1.]]*len(slots)
    influence=[0.]*len(slots)
    for i,item in enumerate(items):
        name=item["id"]
        require(name not in names,"id.duplicate",name,"Repeated attachment ID")
        names[name]=stable(name)
        kinds=[k for k in ("socket","bone","world") if k in item]
        require(len(kinds)<=1,"anchor.space",name,"Select one attachment space")
        kind=kinds[0] if kinds else "entity"
        local=item.get("local")
        transform=item.get("transform",{})
        target=item.get("target")
        node=0
        if kind in ("socket","bone"):
            data=rig.get(kind,{}).get(item[kind])
            require(data is not None,"anchor.node",name,f"Missing {kind} {item[kind]}",
                    "Resolve the attachment against the character asset first")
            node=data["poseKey"]
            require(mode,"anchor.pose",name,"Engine does not provide an animated pose grant",
                    "Use an enabled pose binding or an explicit moving entity proxy")
            owner=item.get("target")
            part=item.get("partKey",rig.get("partKey"))
            asset=rig.get("assetKey")
            fingerprint=rig.get("meshId")
            require(all(type(v) is int and 0<=v<=0xffffffff for v in (node,part,asset)),
                    "anchor.keys",name,"Provide pose, placement and asset keys from the SDK")
            require(isinstance(fingerprint,str) and len(fingerprint)==64 and all(
                    x in "0123456789abcdefABCDEF" for x in fingerprint),"anchor.identity",name,
                    "Expected the 64-digit meshId from the current animation binding")
            require(not rig.get("entity") or owner==rig["entity"],"anchor.entity",name,
                    "Attachment actor differs from the inspected placement")
            skeletal[i]=(part,asset,struct.unpack("<8I",bytes.fromhex(fingerprint)))
            require("local" in item or "transform" in item,"anchor.bind",name,
                    "Supply local targets or a mesh-to-node bind transform")
        elif kind=="world":
            require(not target,"anchor.world",name,"A world-space pin takes no entity target")
        shape=item.get("mode","pin")
        require(shape in MODES,"anchor.mode",name,"Unknown attachment mode")
        auto=item.get("transfer","none")
        require(auto in ("none","auto","script"),"anchor.transfer",name,
                "Choose a single force owner for this attachment")
        require(auto!="auto" or (not target and kind=="entity"),"anchor.owner",name,
                "Direct impulse transfer requires the owner body")
        params=[float(item.get(k,0)) for k in ("compliance","maxDistance","radius","offset")]
        require(0<=params[0]<=25 and min(params[1:3])>=0 and all(map(math.isfinite,params)),
                "anchor.params",name,"Invalid compliance or distance")
        selected=weights(mesh,item,"vertex",root)
        require(selected,"anchor.empty",name,"No vertices match the attachment")
        n=unit(numbers(item.get("normal",[0,0,1]),3,name))
        require(any(n),"anchor.normal",name,"Nonzero normal required")
        for k,w in selected:
            require(not slots[k],"anchor.multiple",mesh.ids[k],"Several writers for one vertex",
                    "Use disjoint selections for anchors")
            slots[k]=i+1
            if local is not None:
                v=local.get(mesh.ids[k]) if isinstance(local,dict) else local
                point=numbers(v,3,name)
            elif kind=="world":
                values=item["world"]
                point=numbers(values.get(mesh.ids[k]) if isinstance(values,dict) else values,3,name)
            else:
                tr=transform or fabric
                point=pose(mesh.points[k],tr.get("orientation"),numbers(tr.get("offset",[0,0,0]),3,name))
            points[k]=point
            normals[k]=n
            influence[k]=float(item.get("weight",1.))*w
            require(0<=influence[k]<=1,"anchor.weight",name,"Weights range from zero to one")
        mounts.append([names[name],target,SPACES.index(kind),node,MODES.index(shape),
                       auto=="auto",params])
    require(len(set(names.values()))==len(names),"anchor.collision","attachments","Rename colliding IDs")
    columns=list(zip(*mounts)) if mounts else [()]*7
    title=("ids","targets","spaces","nodes","modes","auto","params")
    defaults=(0,None,0,0,0,False,[0]*4)
    result={n:pad(c,16,d) for n,c,d in zip(title,columns,defaults)}
    result.update(count=len(mounts),slots=pad(slots,96),local=pad(points,96,[0]*3),
                  normal=pad(normals,96,[0,0,1]),weight=pad(influence,96))
    if skeletal:
        parts,assets,words=[0]*16,[0]*16,[0]*128
        for k,(part,asset,digest_words) in skeletal.items():
            parts[k]=part
            assets[k]=asset
            words[8*k:8*(k+1)]=digest_words
        result.update(parts=parts,assets=assets,meshWords=words)
    return result,names


def stitches(mesh):
    seams=index_map(s["id"] for s in mesh.seams)
    result=dict(seam=[],segment=[],pairs=[],compliance=[],load=[],duration=[])
    for seam in mesh.seams:
        key=seam["id"]
        c=seam.get("compliance",0.)
        load=seam.get("breakLoad",0.)
        duration=seam.get("duration",1)
        require(0<=c<=25 and 0<=load<=50000 and type(duration)==int and 1<=duration<=65535,
                "seam.limit",key,"Invalid compliance, breaking force or duration")
        for k,(a,b) in enumerate(zip(seam["left"],seam["right"])):
            result["seam"].append(seams[key])
            result["segment"].append(k)
            result["pairs"].extend([a,b])
            result["compliance"].append(c)
            result["load"].append(load)
            result["duration"].append(duration)
    columns={k:pad(v,128 if k=="pairs" else 64) for k,v in result.items()}
    return dict(count=len(result["seam"]),**columns),seams


def prepared_names(mesh):
    groups=index_map(mesh.groups)
    edge_ids=index_map(mesh.edge_groups)
    region=[0]*len(mesh.points)
    link=[0]*len(mesh.links)
    overlap=[]
    for name,g in mesh.groups.items():
        for i,w in g.items():
            if not w:continue
            if region[i]:overlap.append(mesh.ids[i])
            else:region[i]=groups[name]
    for name,edges in mesh.edge_groups.items():
        for e in edges:
            j=mesh.links.index(e)
            require(link[j]==0,"edge.ambiguous",name,"One edge may belong to only one runtime material group")
            link[j]=edge_ids[name]
    return region,link,dict(groups=groups,edgeGroups=edge_ids,overlappingSelections=overlap)
@lru_cache(maxsize=1)
def contract():
    pkg=Path(__file__).resolve().parents[1]/"plugin.json"
    return json.loads(pkg.read_text())["wasm"]["manifest"]["simulation"]["components"]


def controls(component,values):
    """Validate author overrides against the same schema the host installs."""
    fields=contract()[component]["fields"]
    for name,value in values.items():
        path=component+"."+name
        require(name in fields,"control.field",path,"Unknown control")
        spec=fields[name]
        kind=spec["type"]
        rows=[value]
        if "count" in spec:
            require(isinstance(value,(tuple,list)) and len(value)==spec["count"],
                    "control.count",path,"Incorrect item count",expected=spec["count"])
            rows=value
        for item in rows:
            if kind=="entity":
                require(item is None or (isinstance(item,str) and item),"control.entity",path,
                        "Use an entity ID or null")
                continue
            if kind=="bool":
                require(type(item) is bool,"control.bool",path,"Expected true or false")
                continue
            if kind=="quat" or kind.startswith("vec"):
                vals=numbers(item,4 if kind=="quat" else int(kind[-1]),path)
                if kind=="quat":
                    require(abs(math.hypot(*vals)-1)<1e-4,"control.quat",path,
                            "Use a normalized quaternion")
            elif kind=="u32":
                require(type(item) is int and 0<=item<=0xffffffff,
                        "control.unsigned",path,"Expected an unsigned 32-bit integer")
                vals=[item]
            else:
                vals=[item]
            lo,hi=spec.get("min",-1.e6),spec.get("max",1.e6)
            require(all(type(v) in (float,int) and lo<=v<=hi for v in vals),
                    "control.range",path,"Outside the published range",minimum=lo,maximum=hi)


def resolve_simulation(view,options,attachments,root):
    if isinstance(options,Mesh):
        return options
    options=options or {}
    if "positions" in options:
        return Mesh(options)
    preserve=list(options.get("preserve",[]))
    for entry in attachments:
        for vertex,weight in weights(view,entry,root=root):
            if weight:
                preserve.append(view.ids[vertex])
    protected=[]
    for key in preserve:
        if key in view.groups:
            protected.extend(view.names(view.groups[key]))
        else:
            protected.append(key)
    return reduce_mesh(view,triangles=options.get("triangles"),spacing=options.get("targetSpacing"),
                       preserve=protected)


def prepare(source, *, simulation=None, material=None, maps=(), attachments=(), fabric=None,
            solver=None, rig=None, root=".", poses=False, restError=.001, bindingDistance=.05):
    """Compile one immutable indexed asset to cloth.Surface and its companions.

    Numeric indices are zero-based. Vertex / edge selections use stable IDs.
    Use preview() for an operation that returns a structured error on failure.
    """
    view=Mesh(source)
    sim=resolve_simulation(view,simulation,attachments,root)
    parameters=dict(solver or {})
    require(not set(parameters)-TUNING-{"sceneContact","rebase","overlay","returnImpulse"},
            "solver.control","solver","Unknown tuning key")
    controls("Surface",parameters)
    controls("Fabric",fabric or {})
    if not parameters.get("authority",True):
        require(not fabric or not fabric.get("transfer"),"control.cosmetic","Fabric.transfer",
                "A cosmetic surface cannot apply impulses")
        require(not parameters.get("returnImpulse") and
                not any(a.get("transfer")=="auto" for a in attachments),
                "control.cosmetic","attachments","Automatic effects require an authoritative surface")
    counts=dict(nodes=len(sim.points),triangles=len(sim.faces),links=len(sim.links),
        hinges=len(sim.hinges),stitches=len(sim.twins),mounts=len(attachments),
        renderVertices=len(view.render_verts),renderFaces=len(view.faces))
    for name,value in counts.items():
        require(value<=LIMITS[name],"budget."+name,name,"Cooked asset exceeds a live guest limit",
                "Use a coarser simulation or split independent pieces",requested=value,limit=LIMITS[name])
    mapping,quality=map_vertices(view,sim,restError,bindingDistance)
    values,data,mass,selection=paint(sim,material or {},maps,root)
    region,link,names=prepared_names(sim)
    stitch,names["seams"]=stitches(sim)
    defaults=dict(fabric or {})
    anchors_data,names["attachments"]=anchors(sim,attachments,defaults,rig or {},poses,root)
    grain=[]
    directions=[]
    invalid=[]
    for k,(a,b) in enumerate(sim.links):
        d=sim.direction(a,b)
        if d is None:invalid.append([sim.ids[a],sim.ids[b]])
        directions.append(d or [1,0])
        angle=math.radians(data["grain"][k])
        grain.append([math.cos(angle),math.sin(angle)])
    weft=zip(data["weft"],data["warp"],data["shear"],[0]*len(link))
    local=zip(data["density"],data["thickness"],data["friction"],data["damping"])
    textile=dict(fabric=pad(local,96,[0]*4),mass=pad(mass,96),
                 compliance=pad(weft,256,[0]*4),bend=pad(data["bend"],224),
                 grain=pad(grain,256,[1,0]),region=pad(region,96),edgeGroup=pad(link,256))
    render=dict(vertices=len(mapping),triangles=len(view.render_faces),
                uv=pad([uv for v,uv in view.render_verts],512,[0,0]),
                mapA=pad(mapping[:256],256,[0]*4),mapB=pad(mapping[256:],256,[0]*4),
                faces=pad([a|(b<<10)|(c<<20) for a,b,c in view.render_faces],768))
    topology=dict(points=sim.points,ids=sim.ids,triangles=sim.faces,panels=sim.panels,
                  seams=sim.seams,uv=sim.corner_uv)
    reference=digest(topology)
    bindings=digest(dict(topology=reference,render=render,anchors=anchors_data))
    surface=dict(version=1,topology=stable(reference),binding=stable(bindings),
                 vertices=counts["nodes"],triangles=counts["triangles"],
                 edges=counts["links"],bends=counts["hinges"],
                 rest=pad(sim.points,96,[0,0,0]),uv=pad(sim.uv,96,[0,0]),
                 faces=pad(flatten(sim.faces),480),links=pad(flatten(sim.links),512),
                 hinges=pad(flatten(sim.hinges),896),directions=pad(directions,256,[1,0]),
                 **parameters)
    records=dict(Fabric=defaults,Surface=surface,Textile=textile,Render=render)
    if stitch["count"]:records["Stitches"]=stitch
    if anchors_data["count"]:records["Anchors"]=anchors_data
    cost=estimate(records)
    ids=dict(nodes=sim.index,panels=index_map(set(sim.panels)),
             faces=sim.face_ids,renderSources=[view.ids[v] for v,_ in view.render_verts],
             sourceToSimulation={k:sim.index.get(k) for k in view.ids},
             boundaryLoops=[sim.names(r) for r in sim.loops],**names)
    return dict(schema=1,ok=True,restSha256=reference,bindingSha256=bindings,
                assetSha256=digest(records),records=records,ids=ids,
                report=dict(source=view.stats(),simulation=sim.stats(),counts=counts,
                            massKg=sum(mass),maps=selection,material=values,uvFallbackLinks=invalid,
                            mapping=quality,cost=cost,limits=LIMITS))


def estimate(records):
    s=records["Surface"]
    iterations=s.get("iterations",2)
    steps=s.get("substeps",2)
    links=s["edges"]+s["bends"]+records.get("Stitches",{}).get("count",0)
    pairs=s["vertices"]*(s["vertices"]-1)//2 if s.get("selfContact",False) else 0
    return dict(links=links,maxLinkSolves=steps*iterations*links,
        potentialSelfPairs=pairs,maxTriangleLoadsPerTick=s["triangles"]*steps,
        renderTriangles=records["Render"]["triangles"],
        authorBytes=len(json.dumps(records,separators=(",",":")).encode("utf8")),
        residentPerInstanceBytes=(8+96*3+120+256+512+192)*16,
        note="Worst-case loop counts plus reserved deformation channel bytes. Use guest budget for runtime costs.")


def preview(*args,**kwargs):
    try:
        data=prepare(*args,**kwargs)
        return {k:v for k,v in data.items() if k!="records"}
    except FabricError as err:
        return dict(ok=False,error=err.diagnostic)


def bind(asset,entity,other=None):
    if digest(asset["records"])!=asset["assetSha256"]:
        raise FabricError("asset.digest",entity,"Cooked asset content changed","Recook from the source recipe")
    if "QualityRange" in asset["records"]:
        from handoff import validate
        validate(asset)
    return dict(op="component.set",entity=entity,component="Extensions",
                value={**(other or {}),"cloth":asset["records"]})
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command",choices=["prepare","preview","bind"])
    parser.add_argument("input",type=Path)
    parser.add_argument("--entity")
    parser.add_argument("--output",type=Path)
    parser.add_argument("--other",type=Path,help="JSON with the current Extensions component")
    args=parser.parse_args()
    root=args.input.resolve().parent
    try:
        options=json.loads(args.input.read_text())
        if args.command=="bind":
            require(args.entity,"entity.missing","bind","Set --entity to the target owner ID")
            extra=json.loads(args.other.read_text()) if args.other else {}
            require(isinstance(extra,dict),"bind.extensions",args.entity,"Expected an Extensions object")
            result=bind(options,args.entity,extra)
        else:
            for name in ("source","simulation"):
                if isinstance(options.get(name),str):
                    source=(root/options[name]).resolve()
                    require(root in source.parents,"recipe.path",name,"The source must be inside the recipe directory")
                    options[name]=read_mesh(source)
            result=prepare(root=root,**options)
            if args.command=="preview":result.pop("records")
    except FabricError as exc:
        result=dict(ok=False,error=exc.diagnostic)
    except (ValueError,KeyError,TypeError,OSError,IndexError) as exc:
        result=dict(ok=False,error=dict(code="recipe.invalid",detail=str(exc)))
    data=json.dumps(result,ensure_ascii=False,allow_nan=False,sort_keys=True,separators=(",",":"))
    if args.output:args.output.write_text(data+"\n")
    else:print(data)
    if result.get("ok") is False:raise SystemExit(2)


if __name__=="__main__":
    main()
