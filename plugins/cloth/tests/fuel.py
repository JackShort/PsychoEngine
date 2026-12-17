"""Compare installed guest costs for direct vectors and the airflow command."""
from pathlib import Path
import json
import sys
from verify import add,guestbuild,mantle,sail,banner,actor
from numerics import probe,method,capsule,prepare,sheet
from records import compact
folder=Path(sys.argv[1])
summary={}
def small(n=2,iterations=1,steps=1):
 a=prepare(sheet(n,n,1.8,1.97),material=dict(preset="linen"),
   attachments=[dict(id="rail",group="rail")],
   fabric=dict(width=1.8,height=1.97,motif=2,kind=2,trim=[.91,.64,.21],climate=[0,0,0],
        advection=0,terrain=False,wind=[1.35,0,3.8]),
   solver=dict(iterations=iterations,substeps=steps))
 a["records"]=compact(a["records"])
 return a
def distribution(v):
 v=sorted(v)
 return dict(min=v[0],p50=v[len(v)//2],p95=v[int(.95*len(v))],peak=v[-1])
with guestbuild.sandbox() as p:
 add(p,p.base,"install")
 lock=p.call("plugin.package.list")["lock"]["cloth"]["sha256"]
 assert lock==json.loads((folder/"measurements.json").read_text())["package"]["package"]
 def test(label, rows, input=True):
  calls=[method(5,target=rows[0]["id"])]
  if input:calls.extend([method(7,"airflow",rows[0]["id"],enabled=True,mean=[1.35,0,3.8],gust=[0,0,0],
   sourceTick=6,responseTicks=0),method(8,"flow",rows[0]["id"])])
  r=probe(p,rows,42,calls)
  h=[x["postPhysics"] for x in r["hooks"]]
  stats=dict(fuel=distribution([k["fuel"] for k in h]),host=distribution([k["hostCalls"] for k in h]),
      bytes=distribution([k["transferBytes"] for k in h]),methods=[dict(method=c["method"],fuel=x["cost"]["fuel"]) for c,x in zip(calls,r["methods"])])
  summary[label]=stats
  print(label,stats["fuel"],stats["methods"],flush=True)
  guestbuild.write(folder/"fuel.json",dict(package=lock,ticks=42,cases=summary))
 for name,n,i,s in [("mini1",1,1,1),("mini2",2,1,1),("mini3",3,1,1),("mini3double",3,2,2)]:
  test(name,[actor(small(n,i,s))])
 test("fourMini2",[actor(small(),name="pole"+str(i),at=(i*2,4,0)) for i in range(4)])
 test("legacy",[dict(id="rig",at=[0,3,0],components={"Fabric":dict(kind=2,pins=49,width=3,height=2,wind=[0,0,5],climate=[0,0,0],density=.66)})])
 test("banner",[actor(banner())])
 test("sail",[actor(sail(threshold=0))])
 foot=dict(id="foot",at=[1.96,.695,.21],body=capsule(.105,.473))
 cloak=actor(mantle(),capsule(.282,.365),at=(1.96,1.79,.21),name="cloak")
 test("mantle",[cloak,foot])
 test("pair",[actor(sail(threshold=0)),cloak,foot])
