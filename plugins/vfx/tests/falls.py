"""Qualify a plan on the public simulation and the sealed WebGPU player."""
from project import *

def scene(p,capacity=384):
    c=p.client
    source=with_libraries(PLUGIN/"examples/falls.psy")
    params=dict(release=p.release,gameplay=(PLUGIN/"examples/falls.game.psy").read_text(),capacity=capacity)
    game=write(p.out/"scene.json",c("script.run",source=source,input=params,requestKey="assemble")["result"])
    p.rev=game["revision"]
    print("Authored",p.rev,flush=True)
    return game

def export(p,game):
    c=p.client
    docs=write(p.out/"source.json",c("plugin.documents",document="falls",revision=p.rev))
    assert docs["rows"][0]["active"]
    assert docs["rows"][0]["digest"]==game["effect"]
    props=write(p.out/"installed.json",c("plugin.inspect",revision=p.rev))
    sealed=build(c,p.path,p.rev,props)
    bid=sealed["build"]
    path="dist/"+bid
    web=c("export.web",path=path,build=bid,requestKey="seal-"+bid)
    assert web["build"]==bid
    output=p.path/path
    shipped=list(output.rglob("*.wasm"))
    assert shipped and all(x.name=="player_bg.wasm" for x in shipped)
    world=json.loads(next(output.rglob("world.json")).read_bytes())
    assert "documents" not in world and "pluginInputs" in world["game"]["play"]
    sealed.update(export=str(output),project=str(p.path),release=p.release,source=game)
    print("Exported",bid,flush=True)
    return write(p.out/"author.json",sealed)
def play(p,auth,capacity):
    c=p.client
    h=c("run.start",build=auth["build"],seat=0,requestKey=key())["run"]
    steps=[]
    t=0
    for n in [1,2,16,61,181,241,242]:
        result=c("run.step",run=h,expectedTick=t,ticks=n-t,requestKey=key())
        inspect=c("play.inspect",run=h)
        if result["tick"]!=n:
            write(p.out/"failure.json",{"step":result,"live":inspect})
            raise RuntimeError("step halted "+str(result)[:480])
        steps.append(dict(tick=n,digest=result["digest"],state=inspect.get("state"),extension=inspect["extensions"]["vfx"]))
        t=n
    write(p.out/"commits.json",steps)
    summary=steps[-1]["state"]["observed"]
    print("Observed",summary,flush=True)
    assert summary["requested"]==640 and summary["hits"]==530
    assert summary["spray"]==min(capacity,288)
    ledger=c("run.recording",run=h)["recording"]
    write(p.out/"recording.json",ledger)
    c("run.stop",run=h,expectedTick=t,requestKey=key())

if __name__=="__main__":
    capacity=int(sys.argv[3]) if len(sys.argv)>3 else 384
    p=Project(sys.argv[1],sys.argv[2])
    edit=scene(p,capacity)
    seal=export(p,edit)
    play(p,seal,capacity)
