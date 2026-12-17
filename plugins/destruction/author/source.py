"""Snapshot a registered mesh through the public cooker, including its bind pose."""
from pathlib import Path
import sys
from solid import check,unit,dot,cross,scale,vec,plus,length

TOOLS=Path(__file__).resolve().parents[3]/"tools"
sys.path.insert(0,str(TOOLS))
from cooked import Cooked


def fitted_normal(m,n,path):
    """Apply the inverse transpose, retaining the sign for mirrored nodes."""
    a,b,c=(vec(m[i:i+3]) for i in (0,4,8))
    v,w,z=cross(b,c),cross(c,a),cross(a,b)
    det=dot(a,v)
    check(abs(det)>1.e-10*length(a)*length(b)*length(c) and abs(det)>1.e-20,
          "mesh.singular",path,"A singular bind transform has no usable normal")
    mapped=plus(plus(scale(v,n[0]),scale(w,n[1])),scale(z,n[2]))
    return unit(scale(mapped,1./det),path=path),det<0


def blend(row,joints,skin,path):
    pairs=[]
    for k,weight in zip(row["joints"],row["weights"]):
        if weight:
            check((skin,k) in joints,"mesh.joint",path,"Skin references an unknown joint",joint=k)
            pairs.append((weight/255.,joints[skin,k]))
    check(sum(row["weights"])==255 and pairs,"mesh.weights",path,"Expected normalized skin weights")
    return [sum(w*m[i] for w,m in pairs) for i in range(16)]


def grant(registered,request):
    rights=dict(author=registered.get("author"),license=registered.get("license"),
                distribute=registered.get("distribute") is True)
    request={} if request is None else request
    check(isinstance(request,dict) and set(request)<={"distribute","license","author"},
          "mesh.rights","rights","Use a distribution preference and existing source credits")
    for k in ("license","author"):
        check(k not in request or request[k]==rights[k],"mesh.credit",k,
              "A derived source must retain the registered attribution")
    desired=request.get("distribute",False)
    check(type(desired) is bool and (not desired or rights["distribute"]),"mesh.rights","distribute",
          "No release grant exists on the registered source")
    return dict(rights,distribute=desired)


def cooked_source(call,model,*,piece=0,lod="fine",revision=None,rights=None):
    """One piece, a list of pieces, or None for every material piece.

    Geometry returned by models.mesh is in fitted metres. Never assume the
    packed normals have already been corrected, skinned or rest-morphed.
    """
    reader=Cooked(call,model,revision=revision,page_size=2048)
    pieces=reader.rows("pieces",lod=lod,max_rows=2048)
    summary=reader.summary
    selected=list(range(len(pieces))) if piece is None else piece if isinstance(piece,list) else [piece]
    check(selected and all(type(k) is int and 0<=k<len(pieces) for k in selected)
          and len(set(selected))==len(selected),"mesh.piece",model,"Expected unique piece indices")
    selected=sorted(selected)
    asset=call("asset.inspect",id=model,revision=reader.revision,verify=True)["asset"]
    check(asset["digest"]==reader.identity["digest"],"mesh.identity",model,
          "Source revision changed during the read")
    rights=grant(asset,rights)
    nodes={n["index"]:n["matrix"] for n in reader.rows("nodes",lod=lod,max_rows=65536)}
    joints={(j["skin"],j["joint"]):j["palette"] for j in reader.rows("joints",lod=lod,max_rows=65536)}
    positions,normals,triangles,uv,materials=[],[],[],[],[]
    slots={}
    warnings=[]
    for k in selected:
        shape=pieces[k]
        check(shape["index"]==k,"mesh.order",model,"Unexpected piece order")
        rows=reader.rows("vertices",piece=k,lod=lod,max_rows=65536-len(positions))
        faces=reader.rows("triangles",piece=k,lod=lod,max_rows=65536-len(triangles))
        check(len(rows)==shape["vertices"] and len(faces)==shape["triangles"],"mesh.count",k,
              "Piece summary does not match the stream")
        node=shape.get("node")
        skin=shape.get("skin")
        rigid=summary["correction"] if node is None else nodes[node]
        offset=len(positions)
        slot=f"{model}.piece{k}"
        slots[slot]=dict(piece=k,materialIndex=shape.get("materialIndex"),node=node,skin=skin,
             finish=shape["material"],stream=reader.streams[lod,k,"vertices"],
             streamStart=offset,streamIndices=[v["streamIndex"] for v in rows])
        if any(v["color"]!=[255]*4 for v in rows):
            slots[slot]["colors"]=[v["color"] for v in rows]
            warnings.append(dict(code="source.vertexTint",slot=slot,
                detail="Bake vertex paint into a surface before publishing to preserve vertex colour"))
        setting=asset.get("settings",{}).get("surface")
        if isinstance(setting,str) and setting:
            slots[slot]["surface"]=setting
        elif shape.get("materialIndex") is not None or shape["material"].get("texture") is not None:
            warnings.append(dict(code="source.texture",slot=slot,
                detail="Bind an equivalent project surface to this material slot when publishing"))
        finish=shape["material"]
        if finish.get("cutoff") or finish.get("emissiveMap") is not None or max(finish.get("glow",[0.]))>0:
            warnings.append(dict(code="source.specialFinish",slot=slot,
                detail="The procedural finish represents emission as one scalar. Inspect alpha and emissive masks"))
        mirrored=[]
        for index,row in enumerate(rows):
            path=f"{slot}.vertex{index}"
            check(index==row["index"],"mesh.index",path,"Unexpected piece-local vertex ordering")
            matrix=rigid if skin is None else blend(row,joints,skin,path)
            normal,invert=fitted_normal(matrix,vec(row["morphedNormal"]),path)
            normals.append(normal)
            positions.append(row["restPosition"])
            uv.append(row["uv"])
            mirrored.append(invert)
        for face in faces:
            idx=face["indices"]
            check(len(idx)==3 and all(type(x) is int and 0<=x<len(rows) for x in idx)
                  and [rows[i]["streamIndex"] for i in idx]==face["streamIndices"],
                  "mesh.index",slot,"Triangle remapping disagrees with the immutable vertex stream")
            check(len({mirrored[i] for i in idx})==1,"mesh.mirror",slot,
                  "Mixed reflection signs cross a triangle. Bake the rest geometry first")
            if mirrored[idx[0]]:idx=idx[::-1]
            triangles.append([offset+i for i in idx])
            materials.append(slot)
    source=asset.get("settings",{})
    provenance=dict(**reader.receipt(),lod=lod,piece=piece,slots=slots,rights=rights,
                    inputDigest=source.get("sourceDigest"),warnings=warnings,
                    mapping="fitted-rest-inverse-transpose/1")
    return dict(kind="mesh",positions=positions,normals=normals,uv=uv,triangles=triangles,
                materials=materials,provenance=provenance)
