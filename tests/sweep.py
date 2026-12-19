"""Batch sweeps through the CLI: worker counts agree, variants match the single-run
commands, and a queued sweep finishes in a detached worker process."""
import argparse, json, sys, tempfile, time, uuid
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"scripts"))
from author import Client,root

PROBES=[dict(name="x",entity="traveler",field="/translation/0",test="ge",value=.78),
        dict(name="fall",entity="two",field="/translation/1"),
        dict(name="open",field="/state/open",test="eq",value=True)]

def simulation(report):
    """Everything a sweep reports about the simulation, without run IDs and timing."""
    rows=[{k:v for k,v in row.items() if k!="run"} for row in report["variants"]]
    return {**{k:v for k,v in report.items() if k not in ("execution","receipt","mode","persisted","variants")},"variants":rows}

def test(engine,tmp):
    c=Client(engine,tmp/"state")
    path=tmp/"door"
    c("project.create",template="blank",id="door",path=str(path),requestKey="create")
    c.session=c("session.open",project=str(path),requestKey="open")["session"]
    def put(op,**args):
        return c(op,requestKey=str(uuid.uuid4()),**args)
    rev=put("script.run",source=(root/"crates/engine/src/recipes/door.psy").read_text())["result"]["revision"]
    ball=lambda i,x:dict(op="create",id=i,at=[x,10,0],components={"Body":dict(terrain=False,shape=dict(type="sphere",radius=.2))})
    put("scene.patch",base=rev,ops=[ball("one",-2),ball("two",-4)])
    base=put("run.start",seat=0)["run"]
    put("run.input",run=base,expectedTick=0,command=dict(id="press",action="input",input=dict(moveX=1)))
    put("run.step",run=base,expectedTick=0,ticks=10)
    lift=dict(gravity=[0,18,0])
    variants=[dict(name="plain"),dict(name="lift",interventions=[dict(tick=14,changes=lift)]),
              dict(name="stop",inputs=[dict(id="release",action="input",input={})]),
              dict(name="seed",seed=5,tick=0,ticks=50),dict(name="bad",interventions=[dict(changes=dict(gravity=[0,2000,0]))])]
    sweep=lambda **more:put("run.sweep",run=base,ticks=30,probes=PROBES,variants=variants,**more)
    one=sweep(workers=1)
    four=sweep(workers=4)
    assert one["mode"]=="inline" and one["execution"]["workers"]==1 and four["execution"]["workers"]==4,(one["execution"],four["execution"])
    assert simulation(one)==simulation(four)
    rows={row["name"]:row for row in one["variants"]}
    assert [rows[k]["status"] for k in ("plain","lift","stop","seed","bad")]==["completed"]*4+["failed"],rows
    assert "gravity" in rows["bad"]["error"] and one["failed"]==1
    assert c("run.inspect",run=base)["tick"]==10
    # The same variant, one command at a time.
    lab=put("run.fork",run=base,expectedTick=10,tick=10,experiment=True)["run"]
    put("run.step",run=lab,expectedTick=10,ticks=4)
    put("run.intervene",run=lab,expectedTick=14,changes=lift)
    end=put("run.step",run=lab,expectedTick=14,ticks=26)
    assert end["tick"]==40 and end["digest"]==rows["lift"]["digest"]!=rows["plain"]["digest"]
    assert c("run.measure",run=lab,**{"from":10},probes=PROBES)["summary"]==rows["lift"]["summary"]
    # A queued sweep runs in its own process and stores its variants with the result.
    queued=dict(run=base,ticks=30,probes=PROBES,variants=variants,workers=3,background=True,persist=True,requestKey="queued")
    receipt=c("run.sweep",**queued)
    assert receipt["mode"]=="job" and receipt["state"]=="queued" and receipt["count"]==5,receipt
    assert c("run.sweep",**queued)==receipt
    done=c("job.wait",job=receipt["id"],timeoutMs=120000)
    assert done["state"]=="succeeded" and done["operation"]=="run.sweep",done
    report=done["result"]
    assert report["mode"]=="job" and simulation(report)==simulation(one)
    assert len(report["persisted"])==4
    for row in report["variants"]:
        if "run" in row:
            kept=c("run.inspect",run=row["run"])
            assert kept["digest"]==row["digest"] and kept["experiment"] and kept["origin"]==base
            assert c("run.measure",run=row["run"],**{"from":row["from"]},probes=PROBES)["summary"]==row["summary"]
    # More than 144000 simulated ticks is queued without being asked, and can be withdrawn.
    long=put("run.sweep",run=base,tick=0,ticks=36000,probes=PROBES,variants=[dict(seed=i) for i in range(6)])
    assert long["mode"]=="job" and long["work"]==216000,long
    time.sleep(.5)
    assert put("job.cancel",job=long["id"])["state"]=="cancelled"
    time.sleep(1)
    assert c("job.status",job=long["id"])["state"]=="cancelled"
    return dict(inline=one["execution"],job=report["execution"],variants=len(rows),persisted=len(report["persisted"]),
                digests={k:v.get("digest") for k,v in rows.items()},cancelled=long["id"])
if __name__=="__main__":
    options=argparse.ArgumentParser()
    options.add_argument("--engine",type=Path,default=root/"target/release/engine")
    args=options.parse_args()
    with tempfile.TemporaryDirectory(dir=root/"target",prefix="sweep-") as folder:
        print(json.dumps(test(args.engine.resolve(),Path(folder)),indent=2))
