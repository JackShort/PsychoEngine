"""Reconstruct emission windows and compare the simulated slots to GPU readback."""
import sys, os, subprocess, argparse, json, uuid
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root
from toolsets import Bridge
flags=argparse.ArgumentParser()
flags.add_argument("--folder",type=Path,required=True)
flags.add_argument("--engine",type=Path,default=root/"target/release/engine")
flags.add_argument("--reuse",action="store_true")
flags.add_argument("--native",action="store_true")
args=flags.parse_args()
folder=args.folder.resolve()
if not args.reuse:
    subprocess.run([sys.executable,"scripts/author.py","tests/fixtures/particles.psy","--engine",args.engine,
        "--out",folder,*([] if args.native else ["--browser"])],cwd=root,check=True)
build=json.loads((folder/"author.json").read_text())
c=Client(args.engine.resolve(),folder/"state")
c.session=build["session"]
def sample(t):
    return c("particles.inspect",seconds=t)
samples=[sample(t) for t in [4,0,.26,2,86400,4]]
assert samples[0]==samples[-1]
assert samples[0]["active"]==samples[0]["capacity"]==256
assert samples[0]["drops"]==272 and samples[0]["source"]=="modeled"
assert samples[0]["observation"]["gpuMs"] is None
assert samples[1]["active"]==3 and samples[1]["drops"]==0
assert samples[4]["drops"]>5000000
bridge=Bridge(c,c.session)
try:
    assert bridge.use("particles.inspect",c.session,seconds=4)==samples[0]
finally:bridge.close()
rejected=[]
for config in [{"lifetime":0},{"capacity":8193},{"spread":[-2,1,0]},{"collision":{"floor":1}}]:
    try:
        c("scene.patch",base=build["revision"],ops=[dict(op="set",entity="cascade",component="Emitter",field="simulation",value=config)],requestKey=str(uuid.uuid4()))
    except RuntimeError as error:
        msg=str(error)
        assert "emitter.simulation" in msg or "collision" in msg.lower() or "capacity" in msg.lower() or "volume" in msg.lower(),msg
        rejected.append(msg[:400])
    else:raise AssertionError("invalid simulation config committed")
assert sample(4)==samples[0]
(folder/"headless.json").write_text(json.dumps(dict(samples=samples,errors=rejected),indent=2))
print("Model at 4 s / 3 emitters:",samples[0]["active"],"active",samples[0]["drops"],"drops. CLI, MCP, Psychoscript and atomic edits passed.",flush=True)
if not args.native:
    subprocess.run(["node","tests/particles.mjs"],cwd=root,env=dict(os.environ,REPORT=str(folder),FRAMES=str(folder/"frames"),W="1152",H="648"),check=True)
    obs=json.loads((folder/"frames"/"proof.json").read_text())["proof"]["sim"]["observation"]
    exp=sample(obs["seconds"])
    assert (obs["modeled"]["drops"],obs["evaluated"])==(exp["drops"],exp["active"]),(obs,exp)
    print("Matched GPU sample",obs["frame"],obs["seconds"],"s")
