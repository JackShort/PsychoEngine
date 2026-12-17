"""Additional compatibility controls via the installed public methods only."""
from pathlib import Path
import argparse,sys,json,hashlib
parser=argparse.ArgumentParser(description=__doc__)
for name in ("testdir","previous","candidate","output"):parser.add_argument(name,type=Path)
args=parser.parse_args()
if args.output.exists():parser.error("Choose a fresh output directory")
sys.path.insert(0,str(args.testdir.resolve()))
from project import Project,artifact_bytes,write
h=lambda raw:hashlib.sha256(raw).hexdigest()
paths=lambda package:{p.name:h(p.read_bytes()) for p in sorted((package/"presets").glob("*.json"))}
assert paths(args.previous)==paths(args.candidate)
summary={}
for name,source in paths(args.previous).items():
    observed=[]
    fuel=[]
    for kind,root in [("previous",args.previous),("candidate",args.candidate)]:
        p=Project(root,args.output/Path(name).stem/kind)
        recipe=json.loads((root/"presets"/name).read_bytes())
        plan=p.cook("create",dict(effect=recipe))
        c=p.client
        config=h(artifact_bytes(c,plan["files"]["config"]["id"]))
        p.bind(plan)
        samples=[]
        costs=[]
        handle=None
        for tick in (1,17,61):
            calls=[dict(tick=1,method="play",args=dict(request=1,seed=73,position=[1,.3,-.5]))]
            if name in ("wheel-spray.json","trail.json"):
                for t in range(5,tick+1,5):
                    calls.append(dict(tick=t,method="place",args=dict(handle=handle,position=[1+.08*t,.3,-.5])))
            run=c("plugin.run",id="vfx",case=dict(ticks=tick,calls=calls))["report"]
            assert run["tick"]==tick and len(run["methods"])==len(calls)
            if handle is None: handle=run["methods"][0]["result"]["handle"]
            assert all(m["result"]==dict(status=1,handle=handle) for m in run["methods"])
            channels={k:{a:v[a] for a in ("used","digest")} for k,v in run["channels"].items()}
            samples.append(dict(tick=tick,state=run["stateDigest"],channels=channels,rows=channels["particles"]["used"]//64))
            costs.append(max(step["postPhysics"]["fuel"] for step in run["hooks"]))
        observed.append(dict(config=config,document=plan["report"]["digest"],samples=samples))
        fuel.append(max(costs))
    assert observed[0]==observed[1],name
    samples=observed[0]["samples"]
    assert max(s["rows"] for s in samples)>0,name
    summary[name]=dict(source=source,config=config,indices=[x["tick"] for x in samples],
        particles=[x["rows"] for x in samples],peakFuel=fuel,matchingStateAndChannels=h(json.dumps(samples,sort_keys=True).encode()))
    print(name,summary[name]["particles"],fuel,flush=True)
    write(args.output/"samples.json",summary)
print("All presets passed",len(summary),flush=True)
