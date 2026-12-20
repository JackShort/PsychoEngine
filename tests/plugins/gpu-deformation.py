"""Exercise a six metre vertex displacement using only public APIs."""
import argparse, base64, copy, json, struct, subprocess
from pathlib import Path
from gpu_fixture import Client, root, record, build, key, digest


def prism(file):
    pts, normals, faces = [], [], []
    for k in range(3):
        for sign in [-1,1]:
            index = len(pts)
            for u,v in [(-1,-1),(1,-1),(1,1),(-1,1)]:
                p,n = [0.]*3,[0.]*3
                p[k]=n[k]=sign
                p[(k+1)%3],p[(k+2)%3]=sign*u,v
                pts.append([p[0]*.8,p[1],p[2]*.2])
                normals.append(n)
            faces.extend([index+i] for i in [0,1,2,0,2,3])
    data = bytearray()
    accessors,views=[],[]
    def attribute(rows,fmt,component,kind):
        chunk = b"".join(struct.pack(fmt,*p) for p in rows)
        i=len(views)
        views.append(dict(buffer=0,byteOffset=len(data),byteLength=len(chunk)))
        data.extend(chunk)
        coords=list(zip(*rows))
        accessors.append(dict(bufferView=i,componentType=component,count=len(rows),type=kind,
                              min=list(map(min,coords)),max=list(map(max,coords))))
        return i
    primitive=dict(attributes=dict(POSITION=attribute(pts,"<3f",5126,"VEC3"),
                                   NORMAL=attribute(normals,"<3f",5126,"VEC3")),
                   indices=attribute(faces,"<H",5123,"SCALAR"),material=0)
    uri="data:application/octet-stream;base64,"+base64.b64encode(data).decode()
    file.parent.mkdir(exist_ok=True)
    file.write_text(json.dumps(dict(asset=dict(version="2.0"),scene=0,scenes=[dict(nodes=[0])],
        nodes=[dict(name="panel",mesh=0)],meshes=[dict(primitives=[primitive])],
        materials=[dict(doubleSided=True,pbrMetallicRoughness=dict(baseColorFactor=[.84,.19,.04,1],metallicFactor=0))],
        buffers=[dict(uri=uri,byteLength=len(data))],bufferViews=views,accessors=accessors)))
def guest(n):
    grants=["gpu.frame","gpu.storage","gpu.compute","gpu.scene","gpu.deform"]
    kernel="""
@compute @workgroup_size(32) fn cs_main(@builtin(global_invocation_id) g:vec3u) {
    if g.x>=COUNTu{return;}
    let first=(3u+g.x)*4u;
    let x=-6.+.5*f32(oe.ids.x);
    let dx=select(x-.5,x,oe.ids.x==0u);
    outputShape[first]=vec4f(x,0.,0.,1.);
    outputShape[first+1u]=vec4f(.6,0.,.8,1.);
    outputShape[first+2u]=vec4f(dx,0.,0.,1.);
    outputShape[first+3u]=vec4f(.6,0.,.8,1.);
}
""".replace("COUNT",str(n))
    probe="""
@compute @workgroup_size(1) fn cs_main() {
    let p=vec2i(oe.screen.xy*.5);
    let normal=oe_scene_normal(textureLoad(geometryNormal,p,0));
    let tag=textureLoad(objectId,p,0).x;
    let z=textureLoad(sceneDepth,p,0);
    let world=oe.inverseClip*vec4f(0.,0.,z,1.);
    samples[0]=vec4f(normal,f32(tag));
    samples[1]=vec4f(world.xyz/world.w,1./world.w);
}
"""
    gpu=dict(abi=1,budget=dict(bytes=65536,invocations=1024,vertices=3),
        resources=dict(shape=dict(kind="buffer",format="vec4f",bytes=64*(3+n)),
                       samples=dict(kind="buffer",format="vec4f",bytes=32)),
        deformations=dict(sheet=dict(version=1,buffer="shape",space="offset",sample="tick",maxDisplacementMm=6500)),
        passes=[
          dict(id="bend",stage="compute",source=kernel,groups=[(n+31)//32,1,1],workgroup=[32,1,1],
               bindings=[dict(resource="shape",name="outputShape",access="readWrite")]),
          dict(id="observe",stage="compute",source=probe,groups=[1,1,1],workgroup=[1,1,1],
               bindings=[dict(resource="@normals",name="geometryNormal"),dict(resource="@ids",name="objectId"),
                         dict(resource="@depth",name="sceneDepth"),
                         dict(resource="samples",name="samples",access="readWrite")])])
    manifest=dict(version="1.0.0",abi=2,profile="simulation-v2",targets=["headless","web"],
                  capabilities=grants,simulation=dict(stateBytes=0),imports=[],
                  limits=dict(memoryPages=1,fuel=10000,hostCalls=8,outputs=4),gpu=gpu)
    return dict(id="surface",manifest=manifest,grants=grants.copy())
def exercise(folder,cli,check_only):
    project=folder/"game"
    assert not project.exists(),f"use a fresh folder: {folder}"
    folder.mkdir(parents=True,exist_ok=True)
    c=Client(cli,folder/"state")
    c.env.pop("ENGINE_SOCKET",None)
    c("project.create",template="blank",path=str(project),id="vertex-streams",requestKey=key())
    c.session=c("session.open",project=str(project),branch="main",requestKey=key())["session"]
    def head():
        return c("session.attach")["revision"]
    def write(op,**args):
        return c(op,base=head(),requestKey=key(),**args)
    catalog=c("plugin.inspect")["host"]["simulation"]["deformation"]
    assert catalog["stride"]==dict(frame=32,tick=64) and catalog["spanUnits"]=="vertices"
    prism(project/"assets/panel.gltf")
    write("asset.import",id="panel",path="assets/panel.gltf",author="PsychoEngine test",
          license="Original generated geometry",distribute=True,settings=dict(visual=True))
    m=c("models.mesh",id="panel",lod="coarse",table="vertices",limit=256)
    n=m["total"]
    assert n>0 and sorted(r["streamIndex"] for r in m["rows"])==list(range(n))
    print(m["meshId"],n,"packed vertices",flush=True)
    span=dict(first=3,count=n)
    binding=dict(plugin="surface",stream="sheet",meshId=m["meshId"],coarse=span)
    part=dict(kind="model",asset="panel",deformation=binding)
    write("scene.patch",ops=[dict(op="create",id="panel",at=[0,1.25,0],
          components=dict(Visual=dict(kind="group",parts=[part])))])
    results,denials={},{}
    def capture(name):
        plan=c("plugin.inspect")
        if not check_only:
            results[name]=build(c,project,head(),plan)
            print(name,results[name]["build"],flush=True)
    def deny(label,args,reason):
        before=head()
        try:
            write("plugin.install",**args)
        except RuntimeError as exc:
            assert reason in str(exc),str(exc)
            assert head()==before
            denials[label]=reason
            return
        raise AssertionError("unexpected commit "+label)
    def inspect(expected):
        value=c("plugin.deformation.inspect",entity="panel",plugin="surface")
        row,=value["rows"]
        assert row["status"]==expected and row["binding"]==binding and row["issue"] is None,row
        assert row["vertices"]["coarse"]==n and value["bound"]==int(expected=="bound")
        if expected=="bound":
            assert row["source"]["stride"]==64 and row["source"]["bytes"]==64*(3+n)
        return row
    dormant=inspect("dormant")
    good=guest(n)
    bad=copy.deepcopy(good)
    bad["grants"].remove("gpu.deform")
    deny("grant",bad,"gpu.deform")
    bad=copy.deepcopy(good)
    bad["manifest"]["gpu"]["passes"].reverse()
    deny("late",bad,"cannot consume opaque-frame data")
    bad=copy.deepcopy(good)
    bad["manifest"]["gpu"]["resources"]["shape"]["bytes"]-=64
    deny("span",bad,"span exceeds buffer")
    capture("reference")
    write("scene.patch",ops=[dict(op="set",entity="panel",component="Transform",field="translation",value=[6,1.25,0])])
    capture("base")
    write("plugin.install",**good)
    plan=c("plugin.inspect")
    assert plan["gpuOrder"]["beforeGeometry"]==1,plan["gpuOrder"]
    active=inspect("bound")
    for label,change,error in [
        ("stale",dict(meshId="0"*64),"meshId mismatch"),
        ("truncated",dict(coarse=dict(first=3,count=n-1)),"span needs exactly")]:
        before=head()
        try:
            write("scene.patch",ops=[dict(op="set",entity="panel",component="Visual",
                  field="parts.0.deformation",value={**binding,**change})])
        except RuntimeError as exc:
            assert error in str(exc),str(exc)
            assert head()==before
            denials[label]=error
        else:
            raise AssertionError(label)
    capture("moved")
    write("plugin.remove",id=good["id"])
    assert inspect("dormant")==dormant
    capture("removed")
    if results:
        assert len({r["playerSha256"] for r in results.values()})==1
    record(folder/"deformation.json",dict(engineSha256=digest(cli),session=c.session,n=n,binding=binding,guest=good,
           catalog=catalog,dormant=dormant,active=active,rejections=denials,builds=results))


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    mode=parser.add_mutually_exclusive_group()
    mode.add_argument("--check-only",action="store_true")
    mode.add_argument("--browser",action="store_true")
    args=parser.parse_args()
    exercise(args.folder.resolve(),args.engine.resolve(),args.check_only)
    if args.browser:
        subprocess.run(["node",root/"tests/plugins/gpu-deformation.mjs",args.folder.resolve()],check=True,cwd=root)
