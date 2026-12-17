"""Preflight WGSL, test atomic replacement and check WebGPU measurements."""
from pathlib import Path
import argparse, json, sys, os, copy, subprocess, uuid
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root
from toolsets import Bridge
p=argparse.ArgumentParser()
p.add_argument("--engine",type=Path,default=root/"target/release/engine")
p.add_argument("--folder",type=Path,required=True)
p.add_argument("--reuse",action="store_true")
p.add_argument("--native",action="store_true")
args=p.parse_args()
folder=args.folder.resolve()
if not args.reuse:
    subprocess.run([sys.executable,"scripts/author.py","tests/fixtures/graphics.psy","--engine",args.engine,
        "--out",folder,*([] if args.native else ["--browser"])],cwd=root,check=True)
report=json.loads((folder/"author.json").read_text())
c=Client(args.engine.resolve(),folder/"state")
c.session=report["session"]
init=c("gpu.inspect")
assert init["enabled"] and init["analysis"]["scratchBytes"]==36864000
assert init["analysis"]["timing"]["gpuMs"] is None
b=Bridge(c,c.session)
try:
    via=b.use("gpu.inspect",c.session)
    assert via["analysis"]==init["analysis"]
finally:b.close()
r=c("run.start",seat=0,build=report["build"],requestKey=str(uuid.uuid4()))["run"]
state=c("run.step",run=r,expectedTick=0,ticks=15,requestKey=str(uuid.uuid4()))
prior=init["revision"]
testcases=[
    ("syntax",lambda g:g["materials"][0].update(source="return unknown(p);"),"unknown"),
    ("resources",lambda g:g["passes"][0].update(source="@group(1) @binding(0) var external: texture_2d<f32>;"),"bindings"),
    ("loop",lambda g:g["passes"][1].update(source="var k=p.color;for(var j=0;j<9;j++){ k+=vec3f(.01); }return k;"),"loop"),
    ("forward",lambda g:g["passes"][0].update(inputs=["image"]),"earlier"),
    ("memory",lambda g:g["budget"].update(bytes=500),"bytes"),
    ("static",lambda g:g["budget"].update(operationsPerPixel=10),"cost"),
    ("target",lambda g:g["materials"][0].update(entities=["nowhere"]),"missing Visual"),
]
errors={}
for name,break_it,message in testcases:
    bad=copy.deepcopy(init["graph"])
    break_it(bad)
    try:
        c("gpu.install",base=prior,graph=bad,requestKey=str(uuid.uuid4()))
    except RuntimeError as e:
        assert message.lower() in str(e).lower(),(name,e)
        errors[name]=str(e)
    else:raise AssertionError(name+" accepted")
    assert c("session.attach")["revision"]==prior
assert c("gpu.inspect")==init and c("run.inspect",run=r)["digest"]==state["digest"]
assert c("run.step",run=r,expectedTick=15,ticks=30,requestKey=str(uuid.uuid4()))["tick"]==45
key=str(uuid.uuid4())
preview=c("gpu.install",base=prior,clear=True,dryRun=True)
assert c("gpu.inspect")==init
assert c("gpu.install",base=prior,graph=init["graph"],requestKey=key)==c("gpu.install",base=prior,graph=init["graph"],requestKey=key)
(folder/"preflight.json").write_text(json.dumps(dict(initial=init,failures=errors,preserved=state["digest"]),indent=2))
print("Graph, MCP, preflight and rollback",list(errors),flush=True)
if not args.native:
    subprocess.run(["node","tests/graphics.mjs"],cwd=root,env=dict(os.environ,REPORT=str(folder),FRAMES=str(folder/"frames"),W="1152",H="648"),check=True)
