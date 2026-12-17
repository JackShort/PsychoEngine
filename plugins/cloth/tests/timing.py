"""Review raw, sealed-player SDK trials in one directory, separately by build."""
from pathlib import Path
from hashlib import sha256
from statistics import median
import json,sys
base=Path(sys.argv[1]).resolve()
def read(p):return json.loads(p.read_text())
def value(z):return "unavailable" if z is None else f"{z:.2f}"
results={}
work=base/"performance"
if (base/"measurements.json").exists():
 ref=read(base/"measurements.json")["package"]["package"]
else:
 ref=read(base/"ensemble.json")["package"]
evidence={}
rows=["# Frame and startup evidence","",f"Cloth lock `{ref}`","",
      "Each row links the original WebGPU harness observations. Times are milliseconds. The median cold start uses the first accepted input. Warm frame columns give the worst per-trial percentile. Counts add slow frames across warm trials. A short diagnostic does not qualify a device.","",
      "| Fixture | Mode | Cold / warm | Median / worst cold | Frame p50 / p95 / p99 | Above 50 / 100 ms | Tick | VM | Encode | GPU | GI cost |",
      "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"]
for report in sorted(work.glob("*/*/summary.json")):
 name,mode=report.parts[-3:-1]
 batch=read(report)
 docs=[]
 for item in batch:
  p=base/item["raw"]
  data=read(p)
  assert data["build"]==item["build"]==read(base/(name+".json"))["build"]
  assert item["result"]==data["verdict"]
  evidence[item["raw"]]=sha256(p.read_bytes()).hexdigest()
  docs.append((item["kind"],data))
 parts={kind:[d for k,d in docs if k==kind and d.get("metrics")] for kind in ["cold","warm","gi"]}
 def collect(name,select="warm"):
  return [d["metrics"][name] for d in parts[select] if d["metrics"].get(name) is not None]
 def high(name,select="warm"):
  return max(collect(name,select),default=None)
 def quantile(name):
  return max((d["quantiles"][name]["p95"] for d in parts["warm"] if name in d.get("quantiles",{})),default=None)
 cold=collect("firstMs","cold")
 facts=dict(link=str(report.relative_to(base)),build=batch[0]["build"],
  acceptedMedian=median(cold) if cold else None,acceptedWorst=high("firstMs","cold"),
  acceptedInputLatency=high("inputMs","cold"),cold=len(cold),warm=len(parts["warm"]),
  slow50=sum(collect("over50")),slow100=sum(collect("over100")),
  warmDuration=collect("seconds"),worst={k:high(k) for k in ("p50","p95","p99","simulation","vm","gpu","gpuBytes","probeBytes","wasm")},
  cost=high("gi","gi"),passes={name:quantile(name) for name in ("encode","pose","streaming","instances","worker","hud","culling","shadowNear","shadowFar","forward","giUpdate","atmosphere","reconstruct","bloom")},failures={})
 for k,d in docs:
  for refusal in d.get("checks",[]):
   if refusal.get("pass") is not True:
    key=k+"/"+str(refusal.get("assert"))
    facts["failures"][key]=facts["failures"].get(key,0)+1
 results[name+"/"+mode]=facts
 rows.append("| "+" | ".join([f"[{name}]({facts['link']})",mode,
   f"{facts['cold']} / {facts['warm']}",
   value(facts["acceptedMedian"])+" / "+value(facts["acceptedWorst"]),
   " / ".join(value(facts["worst"][k]) for k in ("p50","p95","p99")),
   f"{facts['slow50']} / {facts['slow100']}",value(high("simulation")),value(high("vm")),
   value(quantile("encode")),value(high("gpu")),value(facts["cost"])])+" |")
rows.extend(["","## Missed checks",""])
for label,v in results.items():
 missed=", ".join(k+" × "+str(n) for k,n in v["failures"].items())
 rows.append("- "+label+" · "+(missed or "No failed comparison recorded"))
rows.extend(["","[Raw report hashes, timings by pass and per-route checks](timing.json)","","No isolated formation is a full Four Banners run. Startup, GPU and frame interval measurements include the browser, scheduler and other machine activity. Shader cost, simulation time, encoded work and display intervals overlap. Do not sum these numbers."])
(base/"TIMING.md").write_text("\n".join(rows)+"\n")
(base/"timing.json").write_text(json.dumps(dict(package=ref,plans=results,evidence=evidence),indent=2)+"\n")
