"""Check opt-in opaque attachment formats, grants, reads, IDs, resize and film.

Run python3 -B tests/gpu-signals.py target/signals --browser.
"""
import argparse
from pathlib import Path
import subprocess
from gpu_fixture import Client, root, record, build, key, digest

# These positions are internal-resolution pixel probes, with no interpolation.
POINTS = [[.5,.5],[.5,.075],[.5,.91],[.75,.5],[.59,.39],[.08,.77],[.92,.32],[.3,.83]]
VERTEX = """
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
"""


def guest(normals, ids, materials=False):
    inputs = []
    if normals:
        inputs.append(dict(resource="@normals",name="gNormal"))
    if ids:
        inputs.append(dict(resource="@ids",name="gIds"))
    if materials:
        inputs.append(dict(resource="@materialIds",name="gMaterials"))
    sample = """
fn readPixel(p:vec2i)->vec4f {
    let n=NORMAL;
    let tag=IDENTITY;
    return vec4f(n,f32(tag));
}
""".replace("NORMAL","oe_scene_normal(textureLoad(gNormal,p,0))" if normals else "vec3f(0.)"
    ).replace("IDENTITY","textureLoad(gIds,p,0).x" if ids else "0u")
    points = ",".join("vec2f("+str(u)+","+str(v)+")" for u,v in POINTS)
    kernel = sample + """
@compute @workgroup_size(8) fn cs_main(@builtin(global_invocation_id) g:vec3u) {
    let uv=array<vec2f,8>(POINTS)[g.x];
    let p=vec2i(uv*oe.screen.xy);
    measurements[g.x]=readPixel(p);
    measurements[g.x+8u]=vec4f(f32(SURFACE));
}
""".replace("POINTS",points).replace("SURFACE","textureLoad(gMaterials,p,0).x" if materials else "0u")

    composite = VERTEX + sample + """
@fragment fn fs_main(@builtin(position) p:vec4f)->@location(0) vec4f {
    let value=readPixel(vec2i(p.xy));
    let kind=POST_KIND;
    return vec4f(select(abs(value.y),.25,kind>0u),abs(value.z),select(.05,.8,value.w>0.),4.);
}
"""
    composite=composite.replace("POST_KIND","textureLoad(gMaterials,vec2i(p.xy),0).x" if materials else "0u")
    storage = dict(name="measurements",resource="samples",access="readWrite")
    grant = ["gpu.frame","gpu.render","gpu.compute","gpu.storage"]
    if inputs:
        grant.append("gpu.scene")
    gpu = dict(abi=1,budget=dict(bytes=1024,invocations=8,vertices=3),
               resources={"samples":dict(kind="buffer",format="vec4f",bytes=256)},
               passes=[dict(id="diagnose",stage="compute",source=kernel,
                            groups=[1,1,1],workgroup=[8,1,1],bindings=[*inputs,storage]),
                       dict(id="mark",stage="post",vertices=3,depth="none",
                            source=composite,bindings=inputs)])
    manifest = dict(abi=2,version="1.0.0",profile="simulation-v2",targets=["headless","web"],
                    simulation=dict(stateBytes=0),imports=[],capabilities=grant,
                    limits=dict(fuel=10000,memoryPages=1,hostCalls=4,outputs=2),gpu=gpu)
    return dict(id="probe",manifest=manifest,grants=grant.copy())


def exercise(base, engine, check_only):
    project = base/"game"
    assert not project.exists(), f"use a fresh folder: {project}"
    base.mkdir(exist_ok=True,parents=True)
    c = Client(engine, base/"state")
    c.env.pop("ENGINE_SOCKET",None)
    c("project.create",template="blank",id="scene-signals",path=str(project),requestKey=key())
    c.session = c("session.open",project=str(project),branch="main",requestKey=key())["session"]
    catalog = c("plugin.inspect")["host"]["simulation"]["gpuScene"]
    assert catalog["version"]==1 and catalog["grant"]=="gpu.scene"

    def head():
        return c("session.attach")["revision"]

    objects = [
        ("tile",[0,1,0],dict(kind="box",size=[2,2,2],color="#fabd66")),
        ("ball",[2.2,1,0],dict(kind="sphere",size=[1.5,1.5,1.5],segments=32,color="#16accf")),
    ]
    ops = [dict(op="create",id=name,at=pos,components=dict(Visual=spec)) for name,pos,spec in objects]
    c("scene.patch",base=head(),ops=ops,requestKey=key())
    receipts,refused = {},{}

    def deny(case,params,reason):
        before = head()
        try:
            c("plugin.install",base=before,requestKey=key(),**params)
        except RuntimeError as error:
            assert reason in str(error),str(error)
            assert before==head()
            refused[case] = reason
        else:
            raise AssertionError("accepted malformed input "+case)

    assert catalog["@materialIds"]["field"]=="materialKindPlusOne"
    for label,normal,ids,materials in [
        ("control",False,False,False),("normals",True,False,False),
        ("ids",False,True,False),("both",True,True,False),
        ("materials",False,False,True),("surface",True,False,True),
        ("identities",False,True,True),("all",True,True,True),
    ]:
        if normal or ids or materials:
            unauthorized = guest(normal,ids,materials)
            unauthorized["grants"].remove("gpu.scene")
            deny(label+"Grant",unauthorized,"gpu.scene")
            write = guest(normal,ids,materials)
            write["manifest"]["gpu"]["passes"][0]["bindings"][0]["access"]="readWrite"
            deny(label+"Write",write,"read-only")
        args = guest(normal,ids,materials)
        edit = c("plugin.install",base=head(),requestKey=key(),**args)
        plan = c("plugin.inspect")
        estimate = plan["plugins"][0]["gpu"]["estimate"]
        assert estimate["normalBytesPerPixel"]==4*normal
        assert estimate["idBytesPerPixel"]==4*ids
        assert estimate["materialIdBytesPerPixel"]==4*materials
        assert estimate["sceneCopies"]==estimate["depthCopies"]==0

        if not check_only:
            receipts[label] = dict(build(c,project,edit["revision"],plan),
                                   normals=normal,ids=ids,materials=materials,estimate=estimate)
    unknown = guest(True,True)
    unknown["manifest"]["gpu"]["passes"][0]["bindings"][1]["resource"]="@private"
    deny("absentSignal",unknown,"unknown host input")
    if receipts:
        assert len({v["playerSha256"] for v in receipts.values()})==1
    record(base/"signals.json",dict(engineSha256=digest(engine),catalog=catalog,
          rejections=refused,builds=receipts,points=POINTS))
    print(len(refused),"refusals,",len(receipts),"verified static builds",flush=True)


if __name__=="__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check-only",action="store_true")
    mode.add_argument("--browser",action="store_true")
    args = parser.parse_args()
    exercise(args.folder.resolve(),args.engine.resolve(),args.check_only)
    if args.browser:
        subprocess.run(["node",root/"tests/gpu-signals.mjs",args.folder.resolve()],check=True,cwd=root)
