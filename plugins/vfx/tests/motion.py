"""Compare the installed random-access tool, body of a public guest query and live stepper."""
from project import *

def test(p):
    c=p.client
    path=p.out/"scene.json"
    if path.exists():scene=json.loads(path.read_bytes())
    else:
        scene=c("script.run",source=with_libraries(PLUGIN/"examples/motion.psy"),
            input=dict(gameplay=(PLUGIN/"examples/motion.game.psy").read_text()),requestKey=key())["result"]
        p.rev=scene["revision"]
        write(path,scene)
    assert p.rev==scene["revision"]
    packet=scene["samples"]
    assert packet["allocatedSlots"]==packet["simulationSteps"]==0
    assert packet["rows"][2]==packet["rows"][4]
    assert not packet["rows"][-1]["alive"]
    sealed=build(c,p.path,p.rev,c("plugin.inspect"))
    bid=sealed["build"]
    base=f'dist/{bid}'
    if not (p.path/base).exists():c("export.web",build=bid,path=base,requestKey=key())
    write(p.out/"author.json",dict(**sealed,export=str(p.path/base),release=p.release))
    r=c("run.start",build=bid,seat=0,requestKey=key())["run"]
    prior=0
    commits=[]
    try:
        for tick in (1,2,6,32,121,122):
            row=c("run.step",run=r,ticks=tick-prior,expectedTick=prior,requestKey=key())
            prior=row["tick"]
            assert prior==tick
            commits.append(dict(tick=tick,digest=row["digest"]))
        state=c("play.inspect",run=r)["state"]
        seed=c("run.recording",run=r)["recording"]["seed"]
    finally:
        c("run.stop",run=r,expectedTick=prior,requestKey=key())
    write(p.out/"native.json",dict(state=state,seed=seed,commits=commits))
    assert state["expired"] and len(state["rows"])==4
    assert state["future"]==state["rows"][-1]["position"]
    reference={v["ageTicks"]:v for v in packet["rows"]}
    for row in state["rows"]:
        expected=reference[row["ageTicks"]]
        for field in ["position","tint"]:
            assert max(abs(x-y) for x,y in zip(expected[field],row[field]))<.000001
    print("Compared independent and stepped pollen",bid,"max error",max(e["error"] for e in state["rows"]))

if __name__=="__main__":
    test(Project(*sys.argv[1:3]))
