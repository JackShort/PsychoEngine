"""Read a transformed public GLTF, keep seams and source provenance, then recook."""
from game import *
from solid import (box,cross,dot,sub,unit,Problem)
from recipe import cooked_source
import base64
import struct
import argparse
import math


def model(rigged=False):
    material=dict(name="blue ceramic",pbrMetallicRoughness=dict(
           baseColorFactor=[.13,.41,.69,1],metallicFactor=.21,roughnessFactor=.34))
    buffer=bytearray()
    views=[]
    accessors=[]
    def accessor(rows,data_type,dtype=5126):
        offset=len(buffer)
        fmt={5126:"f",5123:"H",5121:"B"}[dtype]
        for values in rows:
            buffer.extend(struct.pack("<"+fmt*len(values),*values))
        views.append(dict(buffer=0,byteOffset=offset,byteLength=len(buffer)-offset))
        buffer.extend(bytes(-len(buffer)%4))
        accessors.append(dict(bufferView=len(views)-1,componentType=dtype,type=data_type,count=len(rows),
                              min=[min(v) for v in zip(*rows)],max=[max(v) for v in zip(*rows)]))
        return len(accessors)-1
    faces=box([1.7,1.4,.75])
    positions=[c.p for f in faces for c in f.corners]
    normals=[c.normal for f in faces for c in f.corners]
    uv=[c.uv for f in faces for c in f.corners]
    indices=[[i*4+j] for i in range(6) for j in (0,1,2,0,2,3)]
    attr=dict(POSITION=accessor(positions,"VEC3"),NORMAL=accessor(normals,"VEC3"),
              TEXCOORD_0=accessor(uv,"VEC2"))
    node=dict(translation=[.3,.4,-.1],rotation=[0,math.sin(.226),0,math.cos(.226)],
              scale=[1.4,.86,1.22])
    data=dict(asset=dict(version="2.0"),scene=0,scenes=[dict(nodes=[0])],
              nodes=[dict(node,mesh=0)],materials=[material],accessors=accessors,bufferViews=views)
    if rigged:
        attr.update(JOINTS_0=accessor([[0,1,0,0]]*len(positions),"VEC4",5121),
                    WEIGHTS_0=accessor([[.64,.36,0.,0.]]*len(positions),"VEC4"))
        data["scenes"]=[dict(nodes=[0,1])]
        data["nodes"]=[dict(mesh=0,skin=0),dict(node,children=[2]),dict(
            rotation=[0,0,math.sin(-.12),math.cos(-.12)],translation=[.25,0,.17])]
        identity=[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]
        data["skins"]=[dict(joints=[1,2],inverseBindMatrices=accessor([identity]*2,"MAT4"))]
    primitive=dict(attributes=attr,material=0,indices=accessor(indices,"SCALAR",5123))
    data.update(meshes=[dict(primitives=[primitive])],buffers=[dict(byteLength=len(buffer),
       uri="data:application/octet-stream;base64,"+base64.b64encode(buffer).decode())])
    return data


def install(p,rigged=False):
    f=p.root/"assets"/"fitted.gltf"
    gb.write(f,model(rigged))
    rev=p.call("asset.import",base=p.base,id="fitted",path="assets/fitted.gltf",
        author="Test",license="Original generated geometry",distribute=False,
        settings=dict(visual=True,mergeStatic=False,clustered=False),requestKey="mesh")["revision"]
    return rev
def compare(source):
    angles=[]
    for tri in source["triangles"]:
        a,b,c=[source["positions"][k] for k in tri]
        expected=unit(cross(sub(b,a),sub(c,a)))
        for i in tri:
            angles.append(math.dist(expected,source["normals"][i]))
    assert max(angles)<.000003,max(angles)
    assert len(set(map(tuple,source["positions"])))==8 and len(source["uv"])==24
    return max(angles)


def test(rig):
    from publish import publish
    from library import Library
    import subprocess
    with gb.sandbox() as p:
        rev=install(p,rig)
        before=p.call("asset.inspect",id="fitted",revision=rev)
        model=cooked_source(p.call,"fitted",piece=None,revision=rev)
        src=model["provenance"]
        assert src["digest"]==before["asset"]["digest"]
        assert src["slots"]["fitted.piece0"]["skin"]==(0 if rig else None)
        assert src["rights"]==dict(author="Test",license="Original generated geometry",distribute=False)
        derived=p.temp/"input.json"
        cmd=[sys.executable,"-B",str(AUTHOR/"destruction.py"),"--out",str(derived),
             "source","--session",p.session,"--id","fitted","--revision",rev]
        subprocess.run(cmd,env=p.env,cwd=p.temp,check=True)
        decoded=json.loads(derived.read_text())
        assert decoded==json.loads(json.dumps(model))
        denied=subprocess.run(cmd+["--allow-distribution"],env=p.env,cwd=p.temp,text=True,capture_output=True)
        assert denied.returncode==2 and "mesh.rights" in denied.stderr
        assert decoded==json.loads(derived.read_text())
        max_err=compare(decoded)
        recipe=p.temp/"slabs.json"
        gb.write(recipe,dict(id="stone",material="ceramic",source=dict(file=derived.name),
                             fracture=dict(pattern="planar",spacing=1.)))
        lib=Library(p.temp/"derived")
        trial=lib.draft(recipe)
        asset=lib.asset(trial["asset"])
        assert len(asset["parts"])==3
        for item in asset["parts"].values():
            for v in item["mesh"]["vertices"]:
                assert abs(dot(v["normal"],v["tangent"]))<1.e-5
        assert not asset["regions"]["stone"]["provenance"]["rights"]["distribute"]
        # Publish this particular region as one rigid body, preserving separate
        # exterior and interior material streams with the same rights.
        actors=dict(base=dict(parts=list(asset["parts"]),pivot=asset["intact"]["centre"]))
        examined=publish(p,asset,actors,dry_run=True)
        assert p.call("session.attach")["revision"]==rev
        bound=publish(p,asset,actors)
        assert examined["models"]==bound["models"]
        again=publish(p,asset,actors)
        assert all(x["reused"] for x in again["models"].values())
        assert all(not x["distribute"] for x in again["models"].values())
        assert all(src["digest"] in json.dumps(x["inputs"]) for x in again["models"].values())
        surfaces=bound["bodies"]["base"]["slots"]
        outer=next(s for s in surfaces if not s["inside"])
        assert outer["slot"]=="fitted.piece0"
        readback=p.call("models.mesh",id=outer["asset"])["rows"]
        original=src["slots"][outer["slot"]]["finish"]
        colorError=max(abs(x-y) for row in readback for x,y in zip(original["color"],row["material"]["color"]))
        assert colorError<=1./255,colorError
        assert all(abs(original[k]-row["material"][k])<.000002 for k in ("roughness","metallic") for row in readback)
        assert before==p.call("asset.inspect",id="fitted",revision=rev)
        return dict(skin=rig,normalError=max_err,colorError=colorError,
                    slots=len(surfaces),model=src["digest"],mesh=src["meshId"],fragments=len(asset["parts"]),
                    repeat=again["revision"]==bound["revision"],credits=src["rights"])


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    opt=parser.parse_args()
    from source import fitted_normal
    reflected=fitted_normal([-1.,0,0,0,0,2.,0,0,0,0,1.,0,1.,2.,3.,1.],(1,1,0),"reflected")
    assert reflected[1] and math.dist(reflected[0],unit([-1,.5,0]))<1e-7
    try:
        fitted_normal([0.]*16,(0.,1.,0.),"singular")
        raise AssertionError("singular normal transform")
    except Problem as err:
        assert err.diagnostic["code"]=="mesh.singular"
    report=[test(rig) for rig in [False,True]]
    for row in report:print("Fitted",row["skin"],row["normalError"],row["colorError"])
    if opt.out:gb.write(opt.out,report)
