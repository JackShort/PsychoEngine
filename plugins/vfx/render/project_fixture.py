"""Exercise the public geometry cooker on an original faceted spindle."""
import argparse
import base64
import json
import math
from pathlib import Path
import struct
import sys

sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from render.assets import project_mesh, geometry_buffer


def spindle():
    vertices = [(0., .79, .09), (0., -.87, -.08)]
    for i in range(10):
        a = math.pi * i / 5
        r = .61 if i % 2 == 0 else .26
        vertices.append((r * math.cos(a), .0, r * math.sin(a)))
    triangles = []
    for i in range(10):
        a, b = 2 + i, 2 + (i + 1) % 10
        triangles.extend([(0, b, a), (1, a, b)])
    verts = b"".join(struct.pack("<fff",*v) for v in vertices)
    indices = b"".join(struct.pack("<HHH",*triangle) for triangle in triangles)
    data = verts + indices
    encoded = "data:application/octet-stream;base64," + base64.b64encode(data).decode()
    return dict(
        asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])],
        nodes=[dict(mesh=0)], meshes=[dict(primitives=[dict(attributes={"POSITION":0},indices=1)])],
        buffers=[dict(byteLength=len(data),uri=encoded)],
        bufferViews=[dict(buffer=0,byteLength=len(verts)),
                     dict(buffer=0,byteOffset=len(verts),byteLength=len(indices))],
        accessors=[dict(bufferView=0,componentType=5126,count=len(vertices),type="VEC3",
                        min=list(map(min,zip(*vertices))),max=list(map(max,zip(*vertices)))),
                   dict(bufferView=1,componentType=5123,count=len(triangles)*3,type="SCALAR")])


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sdk",type=Path)
    parser.add_argument("folder",type=Path)
    args=parser.parse_args()
    sdk=args.sdk.resolve()
    out=args.folder.resolve()
    out.mkdir(exist_ok=False,parents=True)
    sys.path.insert(0,str(sdk / "scripts"))
    from author import Client
    client=Client(sdk/"engine",out/"state")
    folder=out/"project"
    client("project.create", path=str(folder), template="blank", requestKey="create")
    session=client("session.open",project=str(folder),requestKey="open")
    client.session=session["session"]
    source=folder/"assets/spindle.gltf"
    source.parent.mkdir(exist_ok=True)
    source.write_text(json.dumps(spindle()))
    imported=client("asset.import",id="spindle",path="assets/spindle.gltf",
                    author="PsychoEngine test",license="Original generated geometry",distribute=False,
                    settings=dict(visual=True,triangles=512,coarseTriangles=256),
                    base=session["revision"],requestKey="import")
    geometry=project_mesh(client,"spindle",revision=imported["revision"])
    assert len(geometry["fine"])==60
    result=geometry_buffer(geometry)
    result.pop("resource")
    (out/"geometry.json").write_text(json.dumps(geometry))
    (out/"pin.json").write_text(json.dumps(result,indent=2))
    print(result)


if __name__=="__main__":
    main()
