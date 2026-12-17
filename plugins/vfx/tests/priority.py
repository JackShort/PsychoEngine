"""Exercise initial admission, replay, retry and reprioritization on shared pools."""
from project import Project, key, write
import argparse


AUTHOR="""const ops=[
 {op:"game.set",field:"play.sdk",value:{version:1,actorView:"none"}},
 {op:"game.set",field:"play.state",value:{ambient:0,cue:0}},
 {op:"game.set",field:"play.extensionRequirements",value:{vfx:{abi:2,input:true,methods:{
   play:"command",startPriority:"command",priority:"command",inspect:"query"}}}},
 {op:"script.set",id:"game",source:ctx.input.gameplay}
]
return await call("scene.patch",{base:ctx.revision,ops,requestKey:ctx.task+"/game"})
"""


def qualify(p,overflow,explain):
    c=p.client
    effect=dict(schema=1,id="shared",seed=11,loop=True,emitters=[
        dict(id="sparks",capacity=4,overflow=overflow,
            spawn=dict(bursts=[dict(time=0,count=3),dict(time=5,count=1)]),
            init=dict(life=1,width=.2,tint=[1,.7,.3,1]),render=[dict(type="sprite")])])
    made=p.cook("create",dict(effect=effect))
    p.bind(made)
    rules=p.cook("describe",dict(topic="quality"))["report"]["details"]["priority"]
    assert rules["version"]==1 and rules["range"]==[0,255]
    game=(p.package/"examples/priority.game.psy").read_text()
    p.rev=c("script.run",source=AUTHOR,input=dict(gameplay=game),requestKey=key())["result"]["revision"]
    run=c("run.start",revision=p.rev,seat=0,requestKey=key())["run"]
    tick=0
    try:
        def advance():
            nonlocal tick
            r=c("run.step",run=run,ticks=2,expectedTick=tick,requestKey=key())
            tick=r["tick"]
            return r["digest"]
        advance()
        state=c("play.inspect",run=run)["state"]
        cue,ambient=state["cue"],state["ambient"]
        assert cue!=ambient and cue and ambient
        batch=p.cook("inspect",dict(effect=effect,handle=cue,particles=4))["report"]["query"]["extensionQueries"]
        def sample():
            return c("play.inspect",run=run,extensionQueries=batch)["extensionQueries"]
        before=sample()
        owner,stats,*rows=[row["value"] for row in before["rows"]]
        assert owner["priority"]==200 and owner["live"]==3
        assert [row["handle"] for row in rows]==[cue,cue,cue,ambient]
        assert stats["requested"]==6 and stats["admitted"]==4 and stats["dropped"]==2
        assert stats["recycled"]==0
        if explain:
            tile=dict(tick=tick,frame=1,extensionQueries=before)
            answer=p.cook("explain",dict(effect=effect,observation=tile))["report"]["explanation"]
            loss=next(x for x in answer["findings"] if x["rule"]=="capacity.exhausted")
            assert loss["scope"]=="cumulative" and loss["evidence"]["value"]==2
            write(p.out/"explanation.json",answer)
        saved=c("run.snapshot",run=run,expectedTick=tick,requestKey=key())["snapshot"]
        end=advance()
        assert sample()["rows"][0]["value"]["priority"]==0
        tick=c("run.restore",run=run,expectedTick=tick,snapshot=saved,requestKey=key())["tick"]
        assert sample()==before and advance()==end
        write(p.out/"inspection.json",dict(revision=p.rev,observed=before,restoredDigest=end))
    finally:
        c("run.stop",run=run,expectedTick=tick,requestKey=key())
    def call(method,tick=1,**args):
        return dict(tick=tick,method=method,args=args)
    calls=[call("play",request=1),call("startPriority",request=2,priority=256),
           call("startPriority",request=2,priority=200),call("startPriority",request=2,priority=1),
           call("inspect",2,handle=cue),call("priority",2,handle=cue,priority=256),
           call("inspect",3,handle=cue)]
    report=c("plugin.run",id="vfx",case=dict(ticks=3,calls=calls))["report"]
    write(p.out/"guest.json",report)
    values=[x["result"] for x in report["methods"]]
    assert [x["status"] for x in values]==[1,4,1,2,1,4,1]
    assert values[4]["priority"]==values[6]["priority"]==200
    print(overflow,"high priority received 3 of 4 slots, replay matched")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package")
    parser.add_argument("out")
    parser.add_argument("engine",nargs="?")
    parser.add_argument("--explain",action="store_true")
    args=parser.parse_args()
    for mode in ("drop","replaceOldest"):
        qualify(Project(args.package,args.out+"/"+mode,args.engine),mode,args.explain)
