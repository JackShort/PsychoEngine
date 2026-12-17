"""Convert an immutable cooked mesh into a cloth source and a stream scatter map.

Use materialized pages or the repository's Cooked reader. Vertex keys are
piece-local. A stream index identifies the output lane to deform at draw time.
"""
from collections import defaultdict
from pathlib import Path
import sys

from topology import Mesh, require, numbers, edges, digest


def indexed(rows, key, table):
    result={}
    for row in rows:
        i=row.get(key)
        require(type(i) is int and i>=0, "mesh.index", table,
                f"Missing or invalid {key}")
        require(i not in result, "mesh.duplicate", table, f"Duplicate {key} {i}")
        result[i]=row
    return result


def read(call, model, revision=None, *, lod="fine", piece=0, limit=512, rig=False):
    """Read one entire piece and any required rig using a shared snapshot."""
    sys.path.insert(0,str(Path(__file__).resolve().parents[3]/"tools"))
    from cooked import Cooked
    client=Cooked(call,model,revision,limit)
    pieces=client.rows("pieces",lod=lod)
    require(type(piece) is int and 0<=piece<len(pieces),"mesh.piece",piece,"Piece not present in this LOD")
    options=dict(lod=lod,piece=piece)
    points=client.rows("vertices",**options,max_rows=512)
    faces=client.rows("triangles",**options,max_rows=768)
    count=client.summary.get("streamVertices")
    require(type(count) is int and count>=len(points),"mesh.length",lod,
            "Missing or inconsistent stream length in the public mesh summary")
    require(all(type(p.get("streamIndex")) is int and 0<=p["streamIndex"]<count for p in points),
            "mesh.lane",piece,"A stream index is outside the declared representation")
    if lod=="fine":
        require(client.summary.get("hasDetail",False),"mesh.detail",lod,
                "This asset has no separately resident detail stream","Read its coarse representation")
    nodes,joints=[],[]
    if rig:
        nodes=client.rows("nodes",lod=lod)
        joints=client.rows("joints",lod=lod)
    return dict(cooked=client.receipt(),lod=lod,piece=piece,
                streamCount=count,
                vertices=points,triangles=faces,nodes=nodes,joints=joints)


def remap(points, faces, *, weld):
    """Merge only opposing halves of a UV or normal split, never point overlaps."""
    parent={i:i for i in points}

    def find(i):
        while i!=parent[i]:
            parent[i]=parent[parent[i]]
            i=parent[i]
        return i
    if weld:
        by_edge=defaultdict(list)
        for row in faces:
            for a,b in edges(row):
                x=points[a]
                y=points[b]
                by_edge[tuple(sorted((x,y)))].append((a,b))
        for sides in by_edge.values():
            if len(sides)!=2:
                continue
            (a,b),(c,d)=sides
            if points[a]!=points[d] or points[b]!=points[c]:
                continue
            for u,v in ((a,d),(b,c)):
                u,v=find(u),find(v)
                parent[max(u,v)]=min(u,v)
    return {i:find(i) for i in parent}


def surface(snapshot, *, weld=False, panel="surface", groups=None, edge_groups=None):
    """Build a canonical rest mesh. Names use v<streamIndex> for each physical node."""
    vertices=snapshot["vertices"]
    indexed(vertices,"streamIndex","vertices")
    by_id=indexed(vertices,"index","vertices")
    order=sorted(by_id)
    points={i:numbers(by_id[i]["restPosition"],3,"restPosition") for i in order}
    faces=[row["indices"] for row in snapshot["triangles"]]
    for n,face in enumerate(faces):
        require(len(face)==3 and all(type(i) is int and i in by_id for i in face),
                "mesh.face",n,"Triangle references a missing piece-local vertex")
    canonical=remap(points,faces,weld=weld)
    for i,j in canonical.items():
        if i==j:
            continue
        for key in ("joints","weights"):
            require(by_id[i].get(key)==by_id[j].get(key),"mesh.skinSplit",i,
                    "Cannot weld nodes with different skinning",
                    "Author matching weights or split independent panels")
    names=sorted(set(canonical.values()))
    physical={k:i for i,k in enumerate(names)}
    mapping={i:physical[canonical[i]] for i in order}
    keys=["v"+str(by_id[k]["streamIndex"]) for k in names]
    aliases={row["streamIndex"]:keys[mapping[row["index"]]] for row in vertices}
    def name(stream):
        require(stream in aliases,"mesh.binding",stream,"Stream vertex outside this piece")
        return aliases[stream]

    src=dict(positions=[points[k] for k in names],ids=keys,
             triangles=[[mapping[v] for v in f] for f in faces],
             panels=[panel]*len(faces),
             cornerUV=[[by_id[v].get("uv") for v in f] for f in faces],
             groups={k:sorted({name(i) for i in ids}) for k,ids in (groups or {}).items()},
             edgeGroups={k:[[name(i),name(j)] for i,j in pairs]
                         for k,pairs in (edge_groups or {}).items()})
    mesh=Mesh(src)
    output={}
    for face,dest in zip(faces,mesh.render_faces):
        for i,v in zip(face,dest):
            stream=by_id[i]["streamIndex"]
            previous=output.setdefault(stream,v)
            require(previous==v,"mesh.fanout",stream,
                    "One stream vertex cannot receive two deformation results")
    require(len(output)==len(vertices),"mesh.orphan","vertices",
            "Unreferenced stream vertices in this piece")
    identity=snapshot["cooked"]
    target=dict(lod=snapshot["lod"],piece=snapshot["piece"],
                **{k:identity[k] for k in ("meshId","assetKey","digest","rigId","pin")})
    lanes=[dict(streamIndex=i,vertex=aliases[i],render=output[i]) for i in sorted(output)]
    binding=dict(version=1,target=target,lanes=lanes,
                 fingerprint=digest([target,lanes]))
    return src,binding
def rig(snapshot):
    """Resolve unique node names and always expose an explicit @<node> alias."""
    aliases={}
    named=defaultdict(list)
    joints={record["node"]:record["poseKey"] for record in snapshot["joints"]}
    for row in snapshot["nodes"]:
        node=row.get("node",row.get("index"))
        key=row.get("poseKey",joints.get(node))
        if key is None:
            continue
        entry=dict(poseKey=key,node=node)
        label="@"+str(node)
        require(label not in aliases,"mesh.rig",label,"Repeated node")
        aliases[label]=entry
        if row.get("name"):
            named[row["name"]].append(entry)
    for label,entries in named.items():
        if len(entries)==1 and label not in aliases:
            aliases[label]=entries[0]
    return dict(assetKey=snapshot["cooked"]["assetKey"],rigId=snapshot["cooked"]["rigId"],
                meshId=snapshot["cooked"]["meshId"],
                bone=aliases,socket={name[7:]:item for name,item in aliases.items()
                                     if name.startswith("socket.")},ambiguous=sorted(k for k,v in named.items() if len(v)>1))


def prepare_snapshot(snapshot, *, selection=None, **recipe):
    from fabric import prepare
    source,binding=surface(snapshot,**(selection or {}))
    recipe.setdefault("rig",rig(snapshot))
    asset=prepare(source,**recipe)
    asset["stream"]=binding
    asset["source"]=snapshot["cooked"]
    asset["report"]["streamVertices"]=len(binding["lanes"])
    return asset
def scatter(asset, *, slot, count):
    """Select one cooked LOD in a particular live slot.

    count is the full stream count, including undeformed pieces. The two zero
    weights generated for a sentinel leave the current animated pose intact.
    """
    from copy import deepcopy
    from fabric import estimate, stable
    require(type(slot) is int and 0<=slot<4,"scatter.slot",slot,
            "Choose a unique indexed slot in [0,3]")
    require(type(count) is int and 1<=count<=512,"scatter.count",count,
            "The complete target LOD must fit in 512 vertices")
    require("EdgeCurves" not in asset["records"],"scatter.refined",slot,
            "Refinement creates a new render mesh. Rebuild that model before scatter")
    stream=asset["stream"]
    target=stream["target"]
    require(digest([target,stream["lanes"]])==stream["fingerprint"],"scatter.changed",slot,
            "The stream map was modified after cooking")
    remap=[0xffffffff]*512
    for lane in stream["lanes"]:
        k=lane["streamIndex"]
        require(type(k) is int and 0<=k<count and remap[k]==0xffffffff,
                "scatter.index",k,"Expected one assignment per stream vertex")
        j=lane["render"]
        require(type(j) is int and 0<=j<asset["records"]["Render"]["vertices"],
                "scatter.render",j,"Missing cooked render vertex")
        remap[k]=j
    require(digest(asset["records"])==asset["assetSha256"],"scatter.changed",slot,
            "The asset was modified after cooking")
    result=deepcopy(asset)
    item=dict(slot=slot,count=count,map=remap)
    result["records"]["Scatter"]=item
    result["bindingSha256"]=digest([asset["bindingSha256"],stream,item])
    result["records"]["Surface"]["binding"]=stable(result["bindingSha256"])
    if "QualityRange" in result["records"]:
        from handoff import update_identities
        update_identities(result["records"],result["bindingSha256"])
    result["assetSha256"]=digest(result["records"])
    deformation=dict(plugin="cloth",stream="panel",meshId=target["meshId"])
    deformation[target["lod"]]=dict(first=slot*512,count=count)
    result["deformation"]=deformation
    result["report"]["cost"]=estimate(result["records"])
    return result
def placement(snapshot,inspection):
    """Check one already-authorized placement at its current project revision."""
    rows=inspection.get("rows",[])
    require(len(rows)==1,"anchor.placement","rig",
            "Select exactly one model placement using asset, entity and part")
    row=rows[0]
    result=rig(snapshot)
    require(row["bound"] and not row["stale"],"anchor.stale",row["entity"],
            "Refresh the public animation binding before cooking")
    for key in ("assetKey","meshId","rigId"):
        require(row[key]==result[key],"anchor.identity",key,
                "The placement uses a different cooked model")
    result.update(entity=row["entity"],partKey=row["partKey"])
    return result
def prepare_lods(fine,coarse,*,slot,selection=None,coarse_selection=None,
                 maxRimError=.001,**recipe):
    """Use one solver and one deformation slot for both cooked render LODs.

    The detailed source owns all physical data. A coarse view is a read-only
    projection of its vertices. Stream indices in different LODs never alias.
    """
    from fabric import estimate, stable, resolve_simulation
    from topology import map_variant
    require(type(slot) is int and 0<=slot<4,"scatter.slot",slot,
            "Choose a unique indexed slot in [0,3]")
    require(fine["lod"]=="fine" and coarse["lod"]=="coarse",
            "lod.order",slot,"Supply fine and coarse snapshots, in that order")
    for key in ("assetKey","meshId","digest","rigId","pin","revision"):
        require(fine["cooked"][key]==coarse["cooked"][key],"lod.identity",key,
                "The render streams were not read from the same cooked snapshot")
    sizes=[s["streamCount"] for s in (coarse,fine)]
    require(all(type(n) is int and n>0 for n in sizes) and sum(sizes)<=512,
            "lod.capacity",slot,"The two complete streams must share one 512-vertex slot",
            "Bind one representation or remove unrelated geometry",requested=sizes,limit=512)
    base,_=surface(fine,**(selection or {}))
    sim=resolve_simulation(Mesh(base),recipe.pop("simulation",None),
                           recipe.get("attachments",()),recipe.get("root","."))
    result=prepare_snapshot(fine,selection=selection,simulation=sim,**recipe)
    small,secondary=surface(coarse,**(coarse_selection or {}))
    view=Mesh(small)
    mappings,quality=map_variant(view,sim,recipe.get("restError",.001),
                                 recipe.get("bindingDistance",.05),maxRimError)
    records=result["records"]
    render=records["Render"]
    offset=render["vertices"]
    require(offset+len(mappings)<=512,"lod.mapping",slot,"Too many render projection entries")
    for i,values in enumerate(mappings,offset):
        render["mapA" if i<256 else "mapB"][i%256]=values
        render["uv"][i]=view.render_verts[i-offset][1]
    render["vertices"]+=len(mappings)
    used=sum(sizes)
    indices=[0xffffffff]*512
    deformation=dict(plugin="cloth",stream="panel",meshId=fine["cooked"]["meshId"])
    # Both levels sample the same tick pair. Pressure, mass, stitches and
    # contacts never need to be resampled when a camera crosses a threshold.
    for stream,first,base_vertex,count in [(secondary,0,offset,sizes[0]),
            (result["stream"],sizes[0],0,sizes[1])]:
        lod=stream["target"]["lod"]
        deformation[lod]=dict(first=slot*512+first,count=count)
        for lane in stream["lanes"]:
            i=lane["streamIndex"]
            require(0<=i<count and indices[first+i]==0xffffffff,"scatter.index",i,
                    "Expected one assignment per stream vertex")
            indices[first+i]=base_vertex+lane["render"]
    records["Scatter"]=dict(slot=slot,count=used,map=indices)
    result.update(secondary=secondary,deformation=deformation)
    result["bindingSha256"]=digest([result["bindingSha256"],result["stream"],secondary,
                                     records["Render"],records["Scatter"],deformation])
    records["Surface"]["binding"]=stable(result["bindingSha256"])
    result["assetSha256"]=digest(records)
    report=result["report"]
    report.update(coarseMapping=quality,streamVertices=used,cost=estimate(records))
    report["counts"]["renderVertices"]=render["vertices"]
    result["ids"]["renderSources"].extend("coarse:"+view.ids[v] for v,_ in view.render_verts)
    return result
