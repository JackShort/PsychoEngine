"""Session-local experiments, event cursors and passive observation under concurrency."""
import argparse, json, sys, tempfile, time, uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root

def test(engine,tmp):
    c=Client(engine,tmp/"state")
    path=tmp/"door"
    c("project.create",template="blank",id="door",path=str(path),requestKey="create")
    c.session=c("session.open",project=str(path),requestKey="open")["session"]
    def put(op,**args):
        return c(op,requestKey=str(uuid.uuid4()),**args)
    def rejected(op,text,**args):
        try: (c if op=="run.recording" else put)(op,**args)
        except RuntimeError as e:
            assert text in str(e),str(e)
        else: raise AssertionError(op+" must fail")
    def actor(run,id):
        return c("play.actors",run=run,id=id)["rows"][0]
    example=(root/"crates/engine/src/recipes/door.psy").read_text()
    rev=put("script.run",source=example)["result"]["revision"]
    ball=lambda i,x:dict(op="create",id=i,at=[x,10,0],components={"Body":dict(terrain=False,shape=dict(type="sphere",radius=.2))})
    rev=put("scene.patch",base=rev,ops=[ball("one",-2),ball("two",-4)])["revision"]
    main=put("run.start",seat=0)["run"]
    put("run.input",run=main,expectedTick=0,command=dict(id="press",action="input",input=dict(moveX=1)))
    point=put("run.step",run=main,expectedTick=0,ticks=4)
    assert point["tick"]==4 and point["revision"]==rev,point
    assert not point["experiment"]
    rejected("run.intervene","fork_required",run=main,expectedTick=4,changes=dict(gravity=[0,1,0]))
    snap=put("run.snapshot",run=main,name="in motion",expectedTick=4)
    assert c("run.snapshots")["rows"][0]["digest"]==snap["digest"]==point["digest"]
    lab=put("run.fork",run=main,expectedTick=4,tick=4,experiment=True)["run"]
    change=dict(gravity=[0,18,0],freeze=dict(actors=["one","traveler"],systems=["camera"]),
                actors=dict(door=dict(translation=[4,0,0])),weather=dict(rain=.75))
    for bad,why in [(dict(gravity=[0,2000,0]),"gravity"),(dict(freeze=dict(actors=["ghost"])),"no live actor"),
                    (dict(weather=dict(rain=2)),"rain"),(dict(actors=dict(one=dict(scale=[0,0,0]))),"invalid dynamic")]:
        rejected("run.intervene",why,run=lab,expectedTick=4,changes=bad)
        assert c("run.inspect",run=lab)["digest"]==point["digest"]
    key=dict(run=lab,expectedTick=4,changes=change,requestKey="experiment")
    edited=c("run.intervene",**key)
    assert c("run.intervene",**key)==edited
    assert edited["intervention"]["before"]==snap["digest"]
    assert c("run.interventions",run=lab)["total"]==1
    rejected("run.recording","experimental_run",run=lab)
    assert actor(lab,"door")["translation"][0]==4
    failed=put("run.until",run=lab,expectedTick=4,maxTicks=135,filter=dict(kind="game.opened"))
    assert failed["status"]=="tick_limit" and failed["tick"]==139,failed
    assert actor(lab,"one")["translation"]==actor(main,"one")["translation"]
    assert actor(lab,"two")["translation"][1]>15
    settings=c("play.inspect",run=lab)
    assert settings["weather"]["rain"]==.75 and settings["gravity"]==[0,18,0]
    assert c("run.inspect",run=main)["digest"]==snap["digest"]
    assert c("session.attach")["revision"]==rev
    # Seek across both a cached checkpoint and the edited boundary.
    for old,t in [(139,121),(121,2),(2,4),(4,139)]:
        row=put("run.seek",run=lab,expectedTick=old,tick=t)
        if t==4: assert row["digest"]==edited["digest"]
        if t==139: assert row["digest"]==failed["digest"]
    def sub(**f):
        return put("run.subscribe",run=main,filter=f)["subscription"]
    event=dict(kind="game.opened",entity="door",fields={"/data/room":1})
    watch=sub(**event)
    moved=sub(condition=dict(entity="traveler",field="/translation/0",test="ge",value=.78))
    passive=c("run.wait",subscription=watch,timeoutMs=45)
    assert passive["status"]=="timed_out" and passive["tick"]==4 and passive["observedMs"]>=45
    with ThreadPoolExecutor() as workers:
        future=workers.submit(c,"run.wait",subscription=watch,timeoutMs=6000)
        time.sleep(.12)
        expected=put("run.until",run=main,expectedTick=4,filter=event,maxTicks=60)
        answer=future.result(timeout=10)
        assert expected["status"]==answer["status"]=="matched" and answer["match"]==expected["match"],(answer,expected)
        cancel=workers.submit(c,"run.wait",subscription=watch,after=answer["after"],timeoutMs=6000)
        time.sleep(.08)
        put("run.cancel",subscription=watch)
        assert cancel.result(timeout=5)["status"]=="cancelled"
    t=expected["tick"]
    assert c("run.wait",subscription=moved)["match"]["tick"]==8
    stock=put("run.restore",snapshot=snap["snapshot"],run=lab,expectedTick=139)
    assert stock["digest"]==snap["digest"] and stock["tick"]==4
    same=put("run.step",run=lab,expectedTick=4,ticks=t-4)
    assert same["digest"]==expected["digest"]
    assert c("run.events",run=main)["rows"]==c("run.events",run=lab)["rows"]
    assert c("state.diff",left=main,right=lab)["equal"]
    report=c("run.measure",run=main,raw=True,limit=4,probes=[
        dict(name="x",entity="traveler",field="/translation/0",test="ge",value=.78),
        dict(name="zero",entity="traveler",field="/translation/1"),
        dict(name="absent",entity="other",field="/velocity"),
        dict(name="bad",field="/state/missing"),dict(name="open",field="/state/open",test="eq",value=True)])
    m=report["summary"]
    assert report["next"]==4 and m["x"]["firstMatchTick"]==8 and m["x"]["min"]["tick"]==0 and m["x"]["max"]["tick"]==t
    assert m["zero"]["mean"]==0 and m["bad"]["missingField"]==t+1 and m["absent"]["absentEntity"]==t+1
    assert m["open"]["firstMatchTick"]==t
    assert c("run.inspect",run=main)["digest"]==expected["digest"]
    assert c("run.recording",run=main)["recording"]["digest"]==expected["digest"]
    put("run.seek",run=main,expectedTick=t,tick=3)
    assert c("run.wait",subscription=moved)["status"]=="stream_gap"
    gone=sub(kind="never")
    put("run.stop",run=main,expectedTick=3)
    assert c("run.wait",subscription=gone)["status"]=="run_ended"
    put("run.forget",snapshot=snap["snapshot"])
    rejected("run.restore","unknown or forgotten",run=lab,expectedTick=t,snapshot=snap["snapshot"])
    return dict(revision=rev,experiments=True,gravity=True,freeze=True,checkpoint=snap["digest"],matched=t,
                digest=expected["digest"],sameEvents=True,passive=["matched","timed_out","cancelled","stream_gap","run_ended"],probe=m["x"])
if __name__=="__main__":
    options=argparse.ArgumentParser()
    options.add_argument("--engine",type=Path,default=root/"target/release/engine")
    args=options.parse_args()
    with tempfile.TemporaryDirectory(dir=root/"target",prefix="experiments-") as folder:
        print(json.dumps(test(args.engine.resolve(),Path(folder)),indent=2))
