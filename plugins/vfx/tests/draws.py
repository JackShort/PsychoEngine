"""Validate prefix draws against a graph with full submission.
The two package copies differ only by instanceRows. A digital comparison
checks all four renderer clocks and the final PNG as well as draw counts.
"""
from project import *
import copy
import shutil
from falls import scene,export

def static(package,out):
    where=out/"full"
    if not where.exists():shutil.copytree(package,where)
    original=json.loads((package/"plugin.json").read_bytes())
    meta=copy.deepcopy(original)
    changes=[]
    for row in meta["wasm"]["manifest"]["gpu"]["passes"]:
        if "instanceRows" in row and row["instanceRows"]["resource"]!="sight":
            changes.append(row["id"])
            row.pop("instanceRows")
    assert len(changes)==7
    spec=where/"plugin.json"
    if json.loads(spec.read_bytes())==original:write(spec,meta)
    assert json.loads(spec.read_bytes())==meta
    for name in meta["files"]: assert digest(where/name)==digest(package/name)
    return where
def projects(pkg,out):
    return [Project(path,out/tag) for path,tag in [(static(pkg,out),"reference"),(pkg,"prefix")]]
def sweep(p,profile,kind):
    src=(PLUGIN/"examples/sweep.psy").read_text()
    times=[.1,.5,1,3]
    settings=dict(profile=profile,seconds=times,preset=kind,distancesM=[4,12],resolution=[608,342])
    if kind=="portal":
        settings.update(target=[0,0,0],position=[0,0,0])
    elif kind=="waterfall":settings["params"]=dict(flow=2)
    else:raise AssertionError(kind)
    c=p.client
    file=p.out/(profile+"-"+kind+".json")
    if file.exists():return json.loads(file.read_bytes())
    try:
        run=c("script.run",source=src,input=dict(settings=settings),requestKey=key())
        assert c("session.attach")["revision"]==p.rev
        return write(file,run["result"])
    finally:c("render.close")
def compare(a,b):
    for key in ("effect","profile","device","exposure"):assert a[key]==b[key],(key,a[key],b[key])
    counts=[]
    assert len(a["tiles"])==len(b["tiles"])==8
    for old,new in zip(a["tiles"],b["tiles"]):
        for key in ("seed","seat","lens","label","internal","tick","commandDigest","sha256"):
            assert old[key]==new[key],(key,old["label"],old[key],new[key])
        o,x=old["checks"][0]["words"],new["checks"][0]["words"]
        assert o[0]==x[0]==new["tick"] and o[2:]==x[2:]
        assert x[1]==new["frame"] and o[1]==old["frame"]
        live=x[2]
        def draws(t):
            result={}
            for p in t["passes"][0]["passes"]:
                if not p.get("vertices"):continue
                name=p["name"].split(".")[-1]
                if name.endswith(("Hits","Raw")):
                    assert p["submittedInstances"]==0 and not p["executed"]
                else:result[name]=p
            return result
        static,active=draws(old),draws(new)
        assert len(static)==len(active)==7
        report={}
        for name,(n,p) in enumerate(active.items()):
            m=static[n]
            assert m["submittedInstances"]==m["instances"]==p["instances"]
            assert p["ignoredTailBytes"]==0
            count=p["submittedInstances"]
            if n!="veil":assert count==min(live*(3 if n=="sprite" else 1),p["instances"]),(p,live)
            assert count<=p["instances"] and p["executed"]==(count>0)
            report[n]=p["vertices"]*count
        maximum=sum(v["vertices"]*v["instances"] for v in static.values())
        assert 0<sum(report.values())<maximum
        counts.append(dict(label=new["label"],tick=x[0],live=live,vertices=sum(report.values()),
            reserved=maximum,passes=report,sha256=new["sha256"]))
    return dict(profile=b["profile"],device=b["device"],rows=counts)
def verify(pkg,out,setup=False):
    result={"profiles":[]}
    pair=projects(pkg,out)
    for p in pair:
        source=p.out/"scene.json"
        authored=json.loads(source.read_bytes()) if source.exists() else scene(p)
        destination=p.out/"author.json"
        report=json.loads(destination.read_bytes()) if destination.exists() else export(p,authored)
        result[p.out.name]=dict(release=p.release,build=report["build"],player=report["playerSha256"],
            host=digest(p.client.binary),revision=p.rev)
    assert result["prefix"]["player"]==result["reference"]["player"]
    if setup:return
    for profile in ("standard","compact"):
        for kind in ("waterfall","portal"):
            q=compare(*(sweep(p,profile,kind) for p in pair))
            maximum=sum(v["reserved"] for v in q["rows"])
            submitted=sum(v["vertices"] for v in q["rows"])
            q.update(preset=kind,submitted=submitted,maximum=maximum,avoided=1-submitted/maximum)
            print(profile,kind,submitted,maximum,q["avoided"],flush=True)
            result["profiles"].append(q)
            write(out/"comparison.json",result)
if __name__=="__main__":
    verify(Path(sys.argv[1]),Path(sys.argv[2]),"--setup" in sys.argv)
