"""Test disjoint frame addresses and world mode on a skinned morphing model."""
import argparse, base64, struct, subprocess
from pathlib import Path
from gpu_fixture import Client, record, root, build, key, digest
from model_mesh import make_source


def cook(c,lod,data,shift):
    args=dict(id="flower",table="vertices",lod=lod,limit=4096)
    vertices={}
    while True:
        m=c("models.mesh",**args)
        for row in m["rows"]:
            x,y,z=row["restPosition"]
            vertices[row["streamIndex"]]=struct.pack("<8f",x+shift,y+1.25,z,1,0,0,1,1)
        if not m["truncated"]:
            break
        args.update(cursor=m["cursor"],pin=m["pin"])
    n=m["summary"]["streamVertices"]
    assert m["stream"]==lod and len(vertices)==n
    span=dict(first=len(data)//32,count=n)
    for i in range(n):
        data.extend(vertices[i])
    return m["meshId"],span


def author(folder,cli):
    project=folder/"game"
    assert not project.exists(),f"use a fresh folder: {project}"
    folder.mkdir(parents=True,exist_ok=True)
    c=Client(cli,folder/"state")
    c.env.pop("ENGINE_SOCKET",None)
    c("project.create",template="blank",path=str(project),id="lod-streams",requestKey=key())
    c.session=c("session.open",project=str(project),branch="main",requestKey=key())["session"]
    def write(op,**args):
        return c(op,base=c("session.attach")["revision"],requestKey=key(),**args)
    path=project/"assets/flower.gltf"
    path.parent.mkdir(exist_ok=True)
    make_source(path)
    write("asset.import",id="flower",path="assets/flower.gltf",author="PsychoEngine test",
          license="Original generated geometry",distribute=True,
          settings=dict(visual=True,triangles=6000,coarseTriangles=420))
    data=bytearray(32*7)
    mesh,low=cook(c,"coarse",data,-1)
    other,high=cook(c,"fine",data,1)
    assert other==mesh
    caps=["gpu.frame","gpu.storage","gpu.deform"]
    gpu=dict(abi=1,budget=dict(bytes=409600,invocations=0,vertices=0),passes=[],
             resources=dict(verts=dict(kind="buffer",format="vec4f",bytes=len(data),
                 data=base64.b64encode(data).decode())),
             deformations=dict(travel=dict(version=1,buffer="verts",space="world",
                 sample="frame",maxDisplacementMm=10000)))
    package=dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
                 simulation=dict(stateBytes=0),imports=[],capabilities=caps,
                 limits=dict(memoryPages=1,fuel=10000,hostCalls=8,outputs=4),gpu=gpu)
    write("plugin.install",id="offset",manifest=package,grants=caps)
    spec=dict(plugin="offset",stream="travel",meshId=mesh,coarse=low,fine=high)
    rev=write("scene.patch",ops=[
        dict(op="create",id="before",at=[0,-3,0],components=dict(Visual=dict(kind="box"))),
        dict(op="create",id="flower",at=[6,1.25,0],components=dict(Visual=dict(
            kind="model",asset="flower",clip="bloom",deformation=spec)))])["revision"]
    receipt=build(c,project,rev,c("plugin.inspect"))
    record(folder/"lod.json",dict(build=receipt,spec=spec,bytes=len(data),engineSha256=digest(cli)))
    print(receipt["build"],low,high,flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--browser",action="store_true")
    args=parser.parse_args()
    author(args.folder.resolve(),args.engine.resolve())
    if args.browser:
        subprocess.run(["node",root/"tests/gpu-vertex-lod.mjs",args.folder.resolve()],check=True,cwd=root)
