"""Compare all signed timing deltas in an ABBA study from benchmark.py."""
import gzip, hashlib, json, math, statistics, sys
from pathlib import Path
from author import record

def stats(v):
    data=sorted(v)
    median=statistics.median(data)
    return dict(n=len(v),p50=median,mad=statistics.median(abs(x-median)for x in v),
                p95=data[math.ceil(len(v)*.95)-1],worst=data[-1])

def compare(folder):
    rows=[]
    for i in range(4):
        files=list((folder/("rep"+str(i))).glob("*-gi-01.json.gz"))
        assert len(files)==1,files
        raw=gzip.open(files[0],"rb").read()
        r=json.loads(raw)
        assert r["pairs"] and r["metrics"]["coverage"]>=.95
        assert all(v["pass"]for v in r["checks"]if v["assert"]!="p95.combined")
        rows.append((r,dict(path=str(files[0].relative_to(folder)),sha256=hashlib.sha256(raw).hexdigest(),
            metrics=r["metrics"],verdict=r["verdict"],samples=len(r["pairs"]),summary=r["summary"])))
    base=rows[0][0]
    candidate=rows[1][0]
    assert base["build"]!=candidate["build"]
    for i,(r,_)in enumerate(rows):
        assert r["build"]==[base,candidate,candidate,base][i]["build"],"Expected ABBA order"
        for k in ("camera","viewport","tick","browser","adapter","profile","shot","costHarness","revision"):
            assert r[k]==base[k],k
        for k in ("digest","scale","internal","probes","people","mounts","siege"):
            assert r["summary"][k]==base["summary"][k],k
        assert r["summary"]["unchanged"]
    result=dict(order="ABBA",camera=base["camera"],digest=base["summary"]["digest"],
                adapter=base["adapter"],runs=[info for _,info in rows])
# Pool raw pairs within build, leaving individual verdicts intact.
    for key,build in [("before",base["build"]),("after",candidate["build"])]:
        pairs=[p for r,_ in rows if r["build"]==build for p in r["pairs"]]
        summary={k:stats([p[k] for p in pairs])for k in
                 ("forward","direct","update","controlUpdate","integration","combined","gpu")}
        result[key]=dict(build=build,**summary)
        print(key,build,summary["combined"],"GPU",summary["gpu"])
    record(folder/"trial.json",result)

if __name__=="__main__":
    compare(Path(sys.argv[1]).resolve())
