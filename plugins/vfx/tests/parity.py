"""Cosmetic effects on and off. Compare the public gameplay projection.
The full engine digest must differ, as it includes extension state.
"""
from project import *
import shutil
from author import await_build
NAME="witchlight"
PROGRAM=ROOT/"examples/programs"/(NAME+".psy")
def prepare(p):
    p.client("project.create",template="blank",id=NAME,path=str(p.path),requestKey="project")
    root=ROOT/"examples"/NAME/"assets"
    pins={}
    for record in sorted(root.glob("*.asset.json")):
        meta=json.loads(record.read_bytes())
        rel=Path(meta["source"])
        assert rel.parts[:2]==("assets","data") and ".." not in rel.parts
        assert meta["license"]=="Fab Standard" and meta["distribute"] is True
        assert meta["settings"]["provenance"]["provider"]=="Fab"
        (p.path/rel).parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(record,p.path/"assets"/record.name)
        shutil.copyfile(root.parent/rel,p.path/rel)
        pins[record.name]=meta["digest"]
    write(p.out/"sources.json",pins)
def seal(p,stage,revision):
    folder=p.out/stage
    c=p.client
    report=build(c,p.path,revision,c("plugin.inspect"))
    export="dist/"+report["build"]
    c("export.web",build=report["build"],path=export,requestKey=key())
    report.update(export=str(p.path/export),engine=digest(c.binary))
    print("Sealed",stage,report["build"],flush=True)
    return write(folder/"author.json",report)
def baseline(p):
    c=p.client
    assert not c("plugin.inspect")["plugins"]
    state=c("workspace.status")
    assert all(k.startswith("assets/") for k in state["dirty"])
    c("workspace.import",base=state["revision"],disk=state["disk"],requestKey=key())
    script=with_libraries(PROGRAM.with_suffix(".game.psy"))
    answer=c("script.run",source=with_libraries(PROGRAM),input=dict(gameplay=script,modules={}),requestKey=key())["result"]
    interface=PROGRAM.with_suffix(".ui")
    ui=json.loads((interface/"config.json").read_bytes())
    ui.update(jsx=with_libraries(interface/"game.jsx"),css=with_libraries(interface/"game.css"))
    rev=c("ui.set",base=answer["revision"],source=ui,requestKey=key())["revision"]
    print("Authored base",rev,flush=True)
    seal(p,"base",rev)
def project(package,out):
    return Project(package,out,prepare=prepare,before_install=baseline)
def link(p):
    c=p.client
    path=p.out/"linked.json"
    if not path.is_file():
        params=dict(gameplay=with_libraries(PROGRAM.with_suffix(".game.psy")),
            particles=(PLUGIN/"examples/link.game.psy").read_text())
        result=c("script.run",source=(PLUGIN/"examples/link.psy").read_text(),input=params,requestKey=key())
        p.rev=write(path,result["result"])["revision"]
        print("Layer ready",p.rev,flush=True)
    if not (p.out/"effect/author.json").is_file():seal(p,"effect",p.rev)
def read(path):return json.loads(path.read_bytes())
def go(p,stage):
    c=p.client
    root=p.out/stage
    bid=read(root/"author.json")["build"]
    route=read(p.path/"routes/ascent.json")
    h=c("run.start",build=bid,seat=route["seat"],requestKey=key())["run"]
    for cmd in route["commands"]:
        c("run.input",run=h,expectedTick=0,command=cmd,requestKey=key())
    print("Route",stage,bid,h,flush=True)
    return h
def probe(p,stage,h,t,n,queries=None):
    c=p.client
    x=c("run.step",run=h,expectedTick=t,ticks=n-t,requestKey=key())
    write(p.out/stage/"step"/(str(n)+".json"),x)
    assert (x["tick"]==n or x.get("outcome") and n==560 and x["outcome"]["tick"]==x["tick"]) and not x["error"],str(x.get("error") or x)[:660]
    a=c("play.inspect",run=h,**(dict(extensionQueries=queries) if queries else {}))
    write(p.out/stage/"tick"/(str(n)+".json"),a)
    return a,x
def parity(p):
    c=p.client
    sides=["base","effect"]
    runs={k:go(p,k) for k in sides}
    queries=p.cook("inspect",{},[dict(id="source",document="ascent")])["report"]["query"]["extensionQueries"]
    proof={}
    t=0
    for n in [1,2,23,75,91,119,144,180,220,265,281,321,326,366,401,460,510,560]:
        snapshots={}
        for k,h in runs.items():
            a,x=probe(p,k,h,t,n,queries if k=="effect" else None)
            actors=c("play.actors",run=h,limit=64)
            assert actors.get("next") is None
            snapshot=dict(game={k:v for k,v in a.items() if k not in ["extensions","extensionQueries","digest"]},
                actors=actors["rows"],events=x["events"])
            write(p.out/k/"gameplay"/(str(n)+".json"),snapshot)
            snapshots[k]=snapshot
        if snapshots["base"]!=snapshots["effect"]:
            raise RuntimeError("Divergence t"+str(n)+": "+str([k for k in snapshot if snapshots["base"][k]!=snapshot[k]]))
        game=snapshots["base"]["game"]
        raw=json.dumps(snapshot,sort_keys=True,separators=(",",":")).encode()
        assert a["tick"]==x["tick"]
        proof[str(n)]=dict(tick=a["tick"],sha256=hashlib.sha256(raw).hexdigest(),actors=len(snapshot["actors"]),
            level=game["level"]["id"],stage=game["state"]["stage"],events=snapshot["events"],
            live=a["extensions"]["vfx"]["channels"]["particles"]["used"]//64)
        print(n,proof[str(n)],flush=True)
        t=n
    assert game["outcome"]["winner"]==0
    assert game["state"]["stage"]==3 and game["level"]["id"]=="summit"
    write(p.out/"parity.json",dict(builds={k:read(p.out/k/"author.json")["build"] for k in sides},runs=runs,checks=proof))
    # A level changed, but the visual producer must still be live. The
    # second fire starts on objective completion, never on island entry.
    def samples(t):
        q=read(p.out/"effect/tick"/(str(t)+".json"))["extensionQueries"]
        assert q["tick"]==t
        return [r["value"]["live"] for r in q["rows"]]
    assert samples(180)[0]>0 and samples(180)[4]>0 and samples(180)[5]>0
    assert samples(321)[:5]==[0]*5 and samples(321)[5]>0
    assert samples(460)[0]>0 and samples(460)[4]==0
    print("Matched",len(proof),"observations through committed tick",a["tick"],flush=True)

if __name__=="__main__":
    p=project(sys.argv[1],sys.argv[2])
    link(p)
    parity(p)
