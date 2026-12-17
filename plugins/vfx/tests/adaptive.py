"""Verify per-emitter quality changes and recovery on a fixed observation path."""
from project import *

def observe(p,example,ticks):
    c=p.client
    if (p.out/"scene.json").exists():
        scene=json.loads((p.out/"scene.json").read_bytes())
    else:
        scene=c("script.run",source=with_libraries(PLUGIN/f"examples/{example}.psy"),
            input={"gameplay":(PLUGIN/f"examples/{example}.game.psy").read_text()},requestKey=key())["result"]
        write(p.out/"scene.json",scene)
        p.rev=scene["revision"]
    assert p.rev==scene["revision"]
    sealed=build(c,p.path,p.rev,c("plugin.inspect"))
    bid=sealed["build"]
    path="dist/"+bid
    if not (p.path/path).exists():c("export.web",build=bid,path=path,requestKey=key())
    write(p.out/"author.json",dict(**sealed,export=str(p.path/path),release=p.release))
    r=c("run.start",build=bid,seat=0,requestKey=key())["run"]
    prior=0
    commits=[]
    try:
        for tick in ticks:
            row=c("run.step",run=r,ticks=tick-prior,expectedTick=prior,requestKey=key())
            prior=row["tick"]
            assert prior==tick,row
            commits.append(dict(tick=tick,digest=row["digest"]))
        history=c("play.inspect",run=r)["state"]["history"]
        seed=c("run.recording",run=r)["recording"]["seed"]
    finally:
        c("run.stop",run=r,expectedTick=prior,requestKey=key())
    write(p.out/"native.json",dict(history=history,seed=seed,commits=commits))
    return history

def author(p):
    history=observe(p,'adaptive',(60,61,121,122,123,124,125,129,150,151,180,181))
    print("Tiers",[(t["tick"],t["tier"]) for t in history],flush=True)
    assert [t["tier"] for t in history]==[3,0,0,1,1,2,3,3,3,3,3]
    for row in history:
        m,h=row["emitters"]
        small=row["tier"]<=1
        quiet=129<=row["tick"]<151
        assert row["reducedFlash"]==quiet
        assert m["fallback"]==h["fallback"]==int(small)
        assert m["flags"]&63==(1 if small or quiet else 18)
        assert h["flags"]&63==4
        if quiet:
            assert m["flags"]&0xf0==h["flags"]&0xf0==0
            assert max(h["alpha"],m["alpha"])<=.55001
        else:assert h["alpha"]==(0 if small else 1),h
        assert m["rate"]==max(.25,row["scale"])
        assert h["rate"]==max(.5,row["scale"])
        assert m["denied"]+h["denied"]==row["denied"]
        for e in (m,h):assert e["requested"]==e["admitted"]+e["denied"]
    a,b=[t["emitters"] for t in history[:2]]
    assert [e["id"] for e in a]==[e["id"] for e in b]
    assert [e["denied"] for e in history[2]["emitters"]]==[46,31]
    print("Confirmed critical floors, live renderer changes, tail and recovery",flush=True)
if __name__=="__main__":author(Project(*sys.argv[1:3]))
