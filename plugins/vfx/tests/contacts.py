"""Scene casts, sample-grid contacts, misses and query budgets on a release."""
from project import *


def test(p):
    c=p.client
    path=p.out/"scene.json"
    if path.exists():meta=json.loads(path.read_bytes())
    else:
        scene=c("script.run",source=with_libraries(PLUGIN/"examples/contacts.psy"),input=dict(
            gameplay=(PLUGIN/"examples/contacts.game.psy").read_text()),requestKey=key())["result"]
        p.rev=scene["revision"]
        meta=write(path,scene)
    assert meta["revision"]==p.rev
    sealed=build(c,p.path,p.rev,c("plugin.inspect"))
    bid=sealed["build"]
    r=c("run.start",build=bid,seat=0,requestKey=key())["run"]
    try:
        timeline=[]
        for t in range(1,9):
            step=c("run.step",run=r,expectedTick=t-1,ticks=1,requestKey=key())
            assert step["tick"]==t,step
            timeline.append(dict(tick=t,digest=step["digest"]))
        view=c("play.inspect",run=r)
        write(p.out/"inspect.json",view)
        samples=view["state"]["samples"]
        write(p.out/"states.json",dict(timeline=timeline,seed=c("run.recording",run=r)["recording"]["seed"],samples=samples))
    finally:
        c("run.stop",run=r,expectedTick=len(timeline),requestKey=key())
    a=samples[1]
    for name in ["ray","sweep","field","outside"]:
        row=a[name]
        assert row["hits"]==row["first"]==1,row
        assert abs(row["point"][1]-.5)<.0001,row
        assert abs(row["normal"][1]-1)<.0001,row
        assert row["missing"]==(name=="outside"),row
        assert abs(row["y"]-(.55 if name=="ray" else .65))<.0002,row
    assert a["filtered"]["hits"]==a["filtered"]["missing"]==0
    assert sum(r["casts"] for r in a.values())==128
    assert a["budget"]["limited"]==5 and sum(r["limited"] for r in a.values())==5
    assert a["budget"]["casts"]==125 and a["filtered"]["casts"]==1
    assert meta["casts"]["upperBound"]>=133 and meta["casts"]["perTick"]==128
    assert a["budget"]["hits"]==125 and a["budget"]["missing"]==5,a["budget"]
    assert samples[2]["budget"]["hits"]==130
    assert samples[2]["budget"]["missing"]==5
    for name in ("ray","sweep","field","outside"):
        assert samples[3][name]["hits"]==1
    print("Resolved",bid,"ray, sphere, layer mask, grid, fallback and 128-cast ceiling",flush=True)
    folder="dist/"+bid
    if not (p.path/folder).exists():
        c("export.web",path=folder,build=bid,requestKey=key())
    write(p.out/"author.json",dict(**sealed,release=p.release,export=str(p.path/folder)))

if __name__=="__main__":
    test(Project(sys.argv[1],sys.argv[2],engine=sys.argv[3] if len(sys.argv)>3 else None))
