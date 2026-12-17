"""Verify optional surface reads through the public tools, including a second reader."""
import argparse
from copy import deepcopy
from pathlib import Path

from gpu_fixture import Client, build, digest, key, record, root

POST = """
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
@fragment fn fs_main(@builtin(position) p:vec4f)->@location(0) vec4f {
    return vec4f(.125 + TERM,.25,.5,4.);
}
"""
PRODUCT = "table[0].x * f32(textureLoad(kinds,vec2i(p.xy),0).x)"


def guest(reader):
    inputs = [dict(name="kinds",resource="@materialIds")]
    caps = ["gpu.frame","gpu.render","gpu.scene"]
    mark = dict(id="mark",stage="post",vertices=3,depth="none",bindings=inputs,
                source=POST.replace("TERM","0." if reader else PRODUCT))
    gpu = dict(abi=1,budget=dict(bytes=1024,invocations=8,vertices=3),passes=[mark])
    if reader:
        mark["source"] = POST.replace("TERM","0. * f32(textureLoad(kinds,vec2i(p.xy),0).x)")
    else:
        caps.extend(["gpu.storage","config.read"])
        inputs.insert(0,dict(name="table",resource="palette"))
        gpu["resources"] = dict(palette=dict(kind="buffer",format="vec4f",bytes=64,product="selectors"))
        gpu["shaders"] = dict(plain=POST.replace("TERM","0."))
        gpu["productVariant"] = dict(version=1,product="selectors",
                                    absent=dict(mark=dict(shader="plain",omitBindings=["table","kinds"])))
    m = dict(abi=2,version="1.0.0",profile="simulation-v2",targets=["headless","web"],
             simulation=dict(stateBytes=0),imports=[],capabilities=caps,
             limits=dict(fuel=10000,memoryPages=1,hostCalls=4,outputs=2),gpu=gpu)
    return dict(id="second" if reader else "first",manifest=m,grants=caps.copy())


def with_meter(spec):
    # Require selection on both an ordinary post and an instrumentable draw.
    graph = spec["manifest"]["gpu"]
    graph["budget"]["vertices"] += 3
    def draw(source):
        return source.replace("->@location(0) vec4f", "->OESurface").replace(
            "return vec4f(.125", "return OESurface(vec4f(.125").replace(".5,4.);", ".5,1.),vec4f(0.));")
    mark = graph["passes"][0]
    graph["passes"].insert(0,dict(mark,id="plane",stage="draw",blend="replace",source=draw(mark["source"])))
    graph["shaders"]["bare"] = draw(graph["shaders"]["plain"])
    choices = graph["productVariant"]["absent"]
    choices["plane"] = dict(choices["mark"],shader="bare")
    return spec


def proof(base, engine, check_only):
    base.mkdir(exist_ok=True,parents=True)
    project = base/"game"
    assert not project.exists()
    c = Client(engine,base/"state")
    c.env.pop("ENGINE_SOCKET",None)
    c("project.create",template="blank",id="product-selection",path=str(project),requestKey=key())
    c.session = c("session.open",project=str(project),branch="main",requestKey=key())["session"]
    feature = c("plugin.inspect")["host"]["simulation"]["productVariant"]
    assert feature["feature"]=="gpu.productVariant.v1" and feature["version"]==1
    def head():
        return c("session.attach")["revision"]

    def install(spec):
        return c("plugin.install",base=head(),requestKey=key(),**spec)["revision"]

    denials = []
    for fault in ("permission","noConfig","unknownProduct","missingShader","invalidShader","notCovered","orphan","initializer"):
        spec = guest(False)
        gpu = spec["manifest"]["gpu"]
        v = gpu["productVariant"]
        if fault=="permission":
            spec["grants"].remove("gpu.scene")
        elif fault=="noConfig":
            spec["grants"].remove("config.read")
        elif fault=="unknownProduct":
            v["product"]="palette"
        elif fault=="missingShader":
            v["absent"]["mark"]["shader"]="other"
        elif fault=="invalidShader":
            gpu["shaders"]["plain"]=POST.replace("TERM","table[0].x")
        elif fault=="notCovered":
            gpu["budget"]["vertices"]=6
            gpu["passes"].append(dict(deepcopy(gpu["passes"][0]),id="miss"))
        elif fault=="initializer":
            gpu["resources"]["palette"]["data"]="AAAAAAAAAAAAAAAAAAAAAA=="
        else:
            v["absent"]["mark"]["omitBindings"]=["kinds"]
        before = head()
        try:
            install(spec)
        except RuntimeError as exc:
            assert head()==before
            denials.append([fault,str(exc)[:256]])
        else:
            raise AssertionError(f"accepted invalid {fault}")
    builds = {}
    for second in (False,True):
        revision = install(guest(True) if second else with_meter(guest(False)))
        plan = c("plugin.inspect")
        assert len(plan["plugins"])==1+second
        assert all(p["gpu"]["estimate"]["materialIdBytesPerPixel"]==4 for p in plan["plugins"])
        if not check_only:
            receipt = build(c,project,revision,plan)
            for fixed in (False,True):
                label = ("shared" if second else "alone") + ("Fixed" if fixed else "Live")
                builds[label] = dict(receipt,fixedProducts=fixed,shared=second)
    record(base/"products.json",dict(feature=feature,engineSha256=digest(engine),
                                    denials=denials,builds=builds))
    print(len(denials),"invalid packages rejected before commit,",len(builds),"player cases")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--check-only",action="store_true")
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    args=parser.parse_args()
    proof(args.folder.resolve(),args.engine.resolve(),args.check_only)
