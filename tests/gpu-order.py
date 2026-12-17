"""Author and verify ordered, unpaired, and legacy GPU extensions on a new game.

Run python3 -B tests/gpu-order.py target/order-test --browser.
Requires the CLI and a matching WebGPU client. No external packages or uploads.
"""
import argparse
import json
from pathlib import Path
import subprocess
from gpu_fixture import Client, root, record, build, key, digest


VERTEX = """
@vertex fn vs_main(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.))[i],0.,1.);
}
"""
DRAW = VERTEX + """
@fragment fn fs_main()->OESurface {
    return OESurface(vec4f(1.1,.2,.05,4.),vec4f(0.,0.,1.,0.));
}
"""
COMP = "@compute @workgroup_size(1) fn cs_main(){let tick=oe.ids.x;}"
A = ["alpha.seed","alpha.move","alpha.base","alpha.show"]
Z = ["z.layer.seed","z.layer.prepare","z.layer.coat"]
ORDER = [A[0],Z[0],A[1],Z[1],A[2],Z[2],A[3]]
OPTIONAL = [{"pass":"base","before":Z[2],"optional":True},
            {"pass":"show","after":Z[2],"optional":True}]
PS = """
const edit = await call("plugin.install", {
    id:ctx.input.id, manifest:ctx.input.manifest, grants:ctx.input.grants,
    base:ctx.revision, requestKey:ctx.task+"/install"
})
const report = await call("plugin.inspect", {revision:edit.revision})
return {revision:edit.revision,order:report.gpuOrder}
"""


def post(name, rgb):
    shader = VERTEX + """
@fragment fn fs_main(@builtin(position) p:vec4f)->@location(0) vec4f {
    let q=textureLoad(layer,vec2i(p.xy),0);
    let d=textureLoad(zDepth,vec2i(p.xy),0);
    return vec4f(RGB,q.a+min(0.,d));
}
""".replace("RGB", rgb)
    return dict(id=name,stage="post",vertices=3,depth="none",source=shader,
                bindings=[dict(resource="@scene",name="layer"),dict(resource="@depth",name="zDepth")])


def compute(name, stage):
    return dict(id=name,stage=stage,groups=[1,1,1],workgroup=[1,1,1],source=COMP)


def plugin(name, edges=None, version=1):
    passes = [compute("seed","init")]
    if name=="alpha":
        passes.extend([compute("move","update"),
                       dict(id="base",stage="draw",vertices=3,depth="none",source=DRAW),
                       post("show","q.g,q.r,q.b+.2")])
    else:
        passes.extend([compute("prepare","compute"),post("coat","q.r*.5,.8,q.b")])
    gpu = dict(abi=1,budget=dict(bytes=1024,invocations=2,vertices=6),passes=passes)
    if edges is not None:
        gpu["order"] = dict(version=version,edges=edges)
    grants = ["gpu.frame","gpu.compute","gpu.render","gpu.scene"]
    manifest = dict(abi=2,version="1.0.0",profile="simulation-v2",targets=["headless","web"],
                    imports=[],capabilities=grants,simulation=dict(stateBytes=0),gpu=gpu,
                    limits=dict(fuel=10000,memoryPages=1,hostCalls=4,outputs=2))
    return dict(id=name,manifest=manifest,grants=grants)


def inspect_mcp(client):
    rows = [
        {"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":"2025-11-25","capabilities":{},
            "clientInfo":{"name":"order-check","version":"1"}}},
        {"jsonrpc":"2.0","method":"notifications/initialized","params":{}},
        {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"plugin_inspect",
            "arguments":{"session":client.session,"id":"alpha"}}},
    ]
    data = "".join(json.dumps(r)+"\n" for r in rows)
    p = subprocess.run([client.binary,"mcp","--tools","plugin"],text=True,capture_output=True,
                       cwd=root,env=client.env,input=data,timeout=60,check=True)
    out = next(r["result"]["structuredContent"] for r in map(json.loads,p.stdout.splitlines()) if r.get("id")==2)
    return out["gpuOrder"]


def exercise(base, engine, check_only):
    base.mkdir(exist_ok=True,parents=True)
    project = base/"game"
    assert not project.exists(),f"Use a fresh path, already exists: {project}"
    c = Client(engine, base/"state")
    c.env.pop("ENGINE_SOCKET",None)
    c("project.create",template="blank",id="order-test",path=str(project),requestKey=key())
    c.session = c("session.open",project=str(project),branch="main",requestKey=key())["session"]
    catalog = c("plugin.inspect")["host"]["simulation"]["gpuOrder"]
    assert catalog["version"]==1 and catalog["maxEdges"]==128
    rejections,receipts = {},{}

    def head():
        return c("session.attach")["revision"]

    def edit(spec, **opts):
        return c("plugin.install" if "manifest" in spec else "plugin.remove",
                 base=head(),requestKey=key(),**spec,**opts)

    def refuse(label, reason, spec):
        before = head()
        try:
            edit(spec)
        except RuntimeError as error:
            assert reason in str(error), (label,error)
            assert head()==before
            rejections[label] = reason
            return
        raise AssertionError(label+" unexpectedly committed")

    def expect(case, expected, enabled=False):
        plan = c("plugin.inspect")
        order = plan["gpuOrder"]
        assert order["passes"]==expected,order
        assert order["mode"]==("package" if case=="legacy" else "ordered")
        assert [e["active"] for e in order["edges"]]==([] if case=="legacy" else [enabled]*2)
        if case=="ordered":
            assert inspect_mcp(c)==order
        if not check_only:
            receipts[case] = build(c,project,head(),plan)
        return order

    alpha = plugin("alpha",OPTIONAL)
    required = plugin("alpha",[{k:v for k,v in e.items() if k!="optional"} for e in OPTIONAL])
    peer = plugin("z.layer")
    before = head()
    edit(alpha,dryRun=True)
    assert head()==before
    refuse("requiredMissing","missing required GPU dependency",required)
    for tag,why,edges in [
        ("ambiguous","exactly one", [dict(OPTIONAL[0],after="z.layer.coat")]),
        ("local","unknown local pass", [dict(OPTIONAL[0],**{"pass":"other"})]),
        ("duplicate","duplicate edge", [OPTIONAL[1]]*2),
        ("sameOwner","within a single plugin", [dict(OPTIONAL[1],after="alpha.base")]),
        ("unqualified","qualified plugin.pass", [dict(OPTIONAL[1],after="coat")]),
    ]:
        refuse(tag,why,plugin("alpha",edges))
    refuse("version","requires version 1",plugin("alpha",OPTIONAL,version=2))
    first = c("script.run",source=PS,input=alpha,requestKey=key())["result"]
    assert first["revision"]==head()
    assert first["order"]==expect("single",A)
    wrong = plugin("z.layer")
    wrong["manifest"]["gpu"]["passes"][-1]["id"]="different"
    refuse("presentMissingPass","does not expose GPU pass",wrong)
    refuse("barrier","reverses the stage barrier",plugin("z.layer",[{"pass":"seed","after":"alpha.base"}]))
    refuse("cycle","alpha.show -> z.layer.coat -> alpha.show",
           plugin("z.layer",[{"pass":"coat","after":"alpha.show"}]))
    edit(peer)
    ordered = expect("ordered",ORDER,True)
    edit(required)
    installed = c("plugin.inspect")["gpuOrder"]
    assert installed["passes"]==ORDER and all(not e["optional"] for e in installed["edges"])

    refuse("requiredRemoval","missing required GPU dependency",dict(id="z.layer"))
    edit(plugin("alpha"))
    expect("legacy",A+Z)
    edit(alpha)
    edit(dict(id="z.layer"))
    assert c("plugin.inspect")["gpuOrder"]==first["order"]
    # Changing installation order must not alter scheduling.
    edit(dict(id="alpha"))
    edit(peer)
    edit(alpha)
    assert c("plugin.inspect")["gpuOrder"]==ordered
    if not check_only:
        assert len({row["playerSha256"] for row in receipts.values()})==1
        assert receipts["ordered"]["manifests"]["alpha"]==receipts["single"]["manifests"]["alpha"]
        assert receipts["ordered"]["manifests"]["z.layer"]==receipts["legacy"]["manifests"]["z.layer"]
        assert receipts["ordered"]["manifests"]["alpha"]!=receipts["legacy"]["manifests"]["alpha"]
    record(base/"order.json",dict(engineSha256=digest(engine),rejections=rejections,catalog=catalog,
                                  checks=["PS","MCP","dryRun","reverseInstall","optionalRemoval"],builds=receipts))
    print(len(rejections),"rejections,",len(receipts),"verified builds,",ordered["passes"],flush=True)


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
        subprocess.run(["node",root/"tests/gpu-order.mjs",args.folder.resolve()],check=True,cwd=root)
