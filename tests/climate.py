"""Play, measure and replay an authored weather transition with public tools."""
from pathlib import Path
import argparse, json, os, subprocess, sys, uuid
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import root, Client
p=argparse.ArgumentParser()
p.add_argument("--engine",type=Path,default=root/"target/release/engine")
p.add_argument("--folder",type=Path,required=True)
p.add_argument("--reuse",action="store_true")
p.add_argument("--native",action="store_true")
args=p.parse_args()
folder=args.folder.resolve()
if not args.reuse:
    subprocess.run([sys.executable,"scripts/author.py","tests/fixtures/climate.psy","--engine",args.engine,"--out",folder,
        *([] if args.native else ["--browser"])],check=True,cwd=root)
report=json.loads((folder/"author.json").read_text())
c=Client(args.engine.resolve(),folder/"state")
c.session=report["session"]
put=lambda op,**a:c(op,requestKey=str(uuid.uuid4()),**a)
r=put("run.start",build=report["build"],seat=0)["run"]
observations=[]
t=0
for to in [20,80,104,125,172,244]:
    put("run.step",run=r,expectedTick=t,ticks=to-t)
    x=c("play.inspect",run=r,sightLines=[{"from":[0,1,4],"to":[0,1,-10]},{"from":[0,1,4],"to":[0,1,2]}])
    assert x["tick"]==to
    observations.append(x)
    t=to
assert 0.3<observations[2]["weather"]["rain"]<0.9
assert observations[3]["weather"]["rain"]==1 and observations[4]["weather"]["lightning"]==1
assert observations[5]["weather"]["snow"]==1
a,b=observations[0]["air"]["lines"]
assert a["transmittance"]<.78 and b["transmittance"]>.98,(a,b)
put("run.seek",run=r,tick=104,expectedTick=t)
assert put("run.step",run=r,ticks=t-104,expectedTick=104)["digest"]==x["digest"]
(folder/"observations.json").write_text(json.dumps(observations,indent=2))
print("Optical transmittance",a["transmittance"],b["transmittance"],"digest",x["digest"],flush=True)
if not args.native:
    env=dict(os.environ,REPORT=str(folder),FRAMES=str(folder/"frames"),W="1024",H="620")
    subprocess.run(["node","tests/climate.mjs"],env=env,check=True,cwd=root)
