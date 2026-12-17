"""Read exact cooked skin streams. Also import a project-owned example leaf."""
import base64
from collections import Counter
import json
import math
from pathlib import Path
import struct
from authoring.workshop import save


def source_leaf(project):
    vertices=[(0,0,0),(-.25,.52,.09),(.25,.52,.09),(0,1,.02)]
    data=b"".join(struct.pack("<3f",*v) for v in vertices)+struct.pack("<6H",0,2,1,1,2,3)
    gltf={"asset":{"version":"2.0","generator":"Vegetation standalone blade"},
          "scenes":[dict(nodes=[0])],"scene":0,"nodes":[dict(name="blade",mesh=0)],
          "meshes":[dict(primitives=[dict(attributes=dict(POSITION=0),indices=1,material=0)])],
          "materials":[dict(name="leaf",doubleSided=True,pbrMetallicRoughness=dict(
              baseColorFactor=[.09,.47,.19,1],metallicFactor=0,roughnessFactor=.7))],
          "buffers":[dict(uri="data:application/octet-stream;base64,"+base64.b64encode(data).decode(),
                          byteLength=len(data))],
          "bufferViews":[dict(buffer=0,byteOffset=0,byteLength=48,target=34962),
                         dict(buffer=0,byteOffset=48,byteLength=12,target=34963)],
          "accessors":[dict(bufferView=0,componentType=5126,count=4,type="VEC3",min=[-.25,0,0],max=[.25,1,.09]),
                       dict(bufferView=1,componentType=5123,count=6,type="SCALAR")]}
    path=Path(project)/"assets"/"sample-leaf.gltf"
    save(path,gltf)
    return path.relative_to(project).as_posix()


def imported(workshop):
    p=workshop.client
    raw=p.call("asset.import",id="local-leaf",path=source_leaf(p.root),settings=dict(visual=True),
               license="Original sample leaf",author="OuterEngine Vegetation",distribute=True,
               base=workshop.base,requestKey="leaf-input")
    workshop.base=raw["revision"]
    results={}
    for key,rig in (("unweighted",None),("bound",dict(type="custom",testPose=True,joints=[
         dict(name="base",position=[0,0,0],tip=[0,.4,0]),
         dict(name="tip",parent="base",position=[0,.4,0],tip=[0,1,0])]))):
        x=workshop.run("return await vegetation.imported({...ctx.input,base:ctx.revision})",
                         dict(id="leaf-"+key,source="local-leaf",rig=rig,clip="rig-check" if rig else None),
                         "import-"+key)
        workshop.base=x["revision"]
        assert x["inputs"] and x["inputs"][0]["license"]=="Original sample leaf"
        results[key]=x
    assert results["unweighted"]["unskinned"]==[0]
    assert not results["bound"]["unskinned"]
    save(workshop.folder/"import.json",results)


def mesh_check(workshop,plant):
    p=workshop.client
    reports={}
    for kind,ref in plant["refs"].items():
        h=p.call("models.mesh",revision=workshop.base,id=ref["id"],limit=128)
        assert h["version"]==1 and h["digest"]==ref["digest"]
        frame=dict(revision=h["revision"],id=h["asset"],pin=h["pin"])
        def rows(kind,piece=0,lod="fine"):
            args=dict(frame,table=kind,piece=piece,lod=lod,limit=4096)
            at=0
            while True:
                current=p.call("models.mesh",**args)
                assert current["start"]==at and current["meshId"]==h["meshId"]
                yield from current["rows"]
                at+=len(current["rows"])
                if not current["truncated"]:
                    assert at==current["total"]
                    break
                args["cursor"]=current["cursor"]
        joints={(x["skin"],x["joint"]):x for x in rows("joints")}
        assert joints
        tally=Counter()
        weighted=[]
        masks=set()
        # Read every piece, both streams, using the exact public cooker pin.
        for lod in ("fine","coarse"):
            for mesh in rows("pieces",lod=lod):
                skin=mesh["skin"]
                assert skin is not None
                masks.add(mesh["material"]["cutoff"])
                for v in rows("vertices",mesh["index"],lod):
                    assert sum(v["weights"])==255
                    assert all((skin,i) in joints for i,w in zip(v["joints"],v["weights"]) if w)
                    assert all(math.isfinite(x) for x in v["position"]+v["uv"]+v["normal"])
                    tally[lod]+=1
                    if lod=="fine" and v["index"]%3==0:
                        weighted.append([*v["restPosition"],max(v["weights"])/255])
        if kind=="crown":
            assert masks=={.5}
        poses=[]
        for seconds in (0,.5,1):
            pose=p.call("models.pose",revision=h["revision"],id=h["asset"],clip="gust-x",seconds=seconds,
                        looping=False,table="bones",limit=128)
            poses.append(pose["rows"])
        assert poses[0]!=poses[1]!=poses[2]
        reports[kind]=dict(pin=h["pin"],meshId=h["meshId"],joints=len(joints),coverage=list(masks),
                           checked=dict(tally),weights=weighted,poses=poses)
    save(workshop.folder/"weights.json",reports)
    return reports
