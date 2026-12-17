"""Independent compute-only consumer in the VFX fixture. No package changes."""
from pathlib import Path
import sys

tests,package,home,engine=map(Path,sys.argv[1:])
sys.path.insert(0,str(tests))
from input_surfaces import Project, prepare, key, write

def add_reader(p):
    kernel="""
@compute @workgroup_size(2) fn cs_main(@builtin(global_invocation_id) g:vec3u) {
    let point=vec2i(vec2f(select(.42,.58,g.x==1u),.5)*oe.screen.xy);
    witness[g.x]=vec4f(f32(textureLoad(opaque,point,0).x),oe.screen.xy,1.);
}
"""
    caps=["gpu.compute","gpu.frame","gpu.scene","gpu.storage"]
    read=dict(name="opaque",resource="@materialIds")
    out=dict(name="witness",resource="samples",access="readWrite")
    step=dict(id="sense",stage="compute",source=kernel,groups=[1,1,1],workgroup=[2,1,1],bindings=[read,out])
    gpu=dict(abi=1,budget=dict(bytes=1024,invocations=8,vertices=3),
             resources=dict(samples=dict(kind="buffer",format="vec4f",bytes=32)),passes=[step])
    manifest=dict(abi=2,version="1.0.0",profile="simulation-v2",targets=["headless","web"],
        simulation=dict(stateBytes=0),imports=[],capabilities=caps,
        limits=dict(fuel=10000,memoryPages=1,hostCalls=4,outputs=2),gpu=gpu)
    request=dict(id="inspector",manifest=manifest,grants=caps)
    c=p.client
    host=c("plugin.inspect")["host"]["simulation"]["productVariant"]
    assert host["version"]==1 and host["feature"]=="gpu.productVariant.v1"
    install=c("plugin.install",base=c("session.attach")["revision"],requestKey=key(),**request)
    write(p.out/"reader.json",dict(host=host,request=request,install=install))

p=Project(package,home,engine,before_install=add_reader)
assert sorted(x["id"] for x in p.client("plugin.inspect")["plugins"])==["inspector","vfx"]
prepare(p)
