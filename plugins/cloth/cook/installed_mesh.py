"""Exercise the public immutable asset and fixed-tick rig handshake."""
from pathlib import Path
import sys
import struct
import json

HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parents[2]/"tools"))
import guestbuild as gb
from mesh import read, surface, rig, prepare_snapshot, scatter, placement
from fabric import prepare
from topology import FabricError
from example import sheet


def run(p):
    src=sheet(6,6,2.4,1.8)
    geometry=dict(kind="mesh",positions=src["positions"],uv=src["uv"],
                  indices=[v for f in src["triangles"] for v in f],
                  color="#ccae7a",roughness=.72)
    published=p.call("models.prepare",base=p.base,id="mantle",geometry=geometry,
        author="OuterEngine plugin fixtures",license="Original test sheet",distribute=True,
        settings=dict(rig=dict(type="chain",axis="Y",segments=4),topology="repair",
                      coarseTriangles=50),requestKey="sheet")
    rev=published["revision"]
    before=p.call("project.inspect")
    fine=read(p.call,"mantle",rev,lod="fine",rig=True,limit=11)
    coarse=read(p.call,"mantle",rev,lod="coarse",rig=True,limit=13)
    assert before==p.call("project.inspect")
    assert fine["cooked"]["pin"]==coarse["cooked"]["pin"]
    assert fine["cooked"]["meshId"]==coarse["cooked"]["meshId"]
    return rev,fine,coarse
def handshake(p,rev,fine,coarse):
    source=fine["cooked"]
    link=p.call("plugin.animation.bind",base=rev,asset="mantle",
                meshId=source["meshId"],requestKey="pin")
    visual=dict(kind="model",asset="mantle")
    result=p.call("scene.patch",base=link["revision"],requestKey="place",ops=[
        dict(op="create",id="performer",components=dict(Visual=visual))])
    audit=p.call("plugin.animation.inspect",entity="performer",asset="mantle",
                 revision=result["revision"])
    binding=placement(fine,audit)
    assert binding["bone"]["@0"]["poseKey"]==0
    result=[]
    for snapshot in [coarse,fine]:
        top=max(row["restPosition"][1] for row in snapshot["vertices"])
        rail=[row["streamIndex"] for row in snapshot["vertices"]
              if abs(row["restPosition"][1]-top)<.001]
        selection=dict(groups={"rail":rail})
        anchor=dict(id="collar",bone="@0",target="performer",group="rail",
                    transform={"offset":[0,1.8,0]})
        data=prepare_snapshot(snapshot,selection=selection,rig=binding,poses=True,
                   material={"preset":"cotton"},attachments=[anchor])
        data=scatter(data,slot=2,count=snapshot["streamCount"])
        a=data["records"]["Anchors"]
        assert a["nodes"][0]==0 and a["assets"][0]==source["assetKey"]
        assert a["parts"][0]==audit["rows"][0]["partKey"]
        assert a["meshWords"][:8]==list(struct.unpack("<8I",bytes.fromhex(source["meshId"])))
        assert sum(a["slots"])==len(rail)
        details=data["report"]
        result.append(dict(lod=snapshot["lod"],count=snapshot["streamCount"],
                            pages=snapshot["cooked"]["requests"],anchors=len(rail),
                            mass=details["massKg"],mapping=details["mapping"],
                            deformation=data["deformation"]))
    return dict(meshId=source["meshId"],rigId=source["rigId"],streams=result)
if __name__=="__main__":
    with gb.sandbox() as project:
        evidence=handshake(project,*run(project))
        print(json.dumps(evidence,indent=2))
