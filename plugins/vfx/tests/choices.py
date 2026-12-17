"""Named choices, structural migration and WebGPU replay inputs.

Prepare a fresh folder with python3 -B tests/choices.py PACKAGE OUT [ENGINE],
then compare exported pixels with node tests/choices.mjs OUT.
"""
import argparse
from pathlib import Path
import copy
import json
from project import Project,build,key,with_libraries,write


def read(file):
    return json.loads(file.read_bytes())


def prepare(p):
    c=p.client
    program=p.package/"examples/choices.psy"
    rule=(p.package/"examples/choices.game.psy").read_text()
    fx=read(p.package/"presets/prism-fan.json")
    base=p.out/"base.json"
    if not base.exists():
        made=c("script.run",source=with_libraries(program),input=dict(gameplay=rule),requestKey=key())["result"]
        assert made["planVersion"]==5
        write(base,made)
    made=read(base)
    p.rev=made["revision"]
    assert c("session.attach")["revision"]==p.rev
    if not (p.out/"author.json").exists():
        sealed=build(c,p.path,p.rev,c("plugin.inspect",revision=p.rev))
        path="dist/"+sealed["build"]
        c("export.web",build=sealed["build"],path=path,requestKey=key())
        write(p.out/"author.json",dict(**sealed,export=str(p.path/path),release=p.release))
    auth=read(p.out/"author.json")
    keys=made["targets"]
    parameters=list(keys)
    defaults={k:d["default"] for k,d in fx["params"].items()}
    query=p.cook("inspect",dict(effect=fx,handle=257,particles=1,parameters=parameters))["report"]["query"]["extensionQueries"]
    command=dict(id="ice",action="input",tick=20,input={"cool":1})
    def inspect(run,tick,effect,expected,ordinal):
        batch=c("play.inspect",run=run,extensionQueries=query)["extensionQueries"]
        test=dict(tick=tick,frame=1,extensionQueries=batch)
        cpu=p.cook("profile",dict(effect=effect,observation=test))["report"]["diagnostics"]["observed"]
        for label in parameters:
            row=cpu["parameters"][label]
            assert row["choice"]==expected[label],row
            assert row["value"]["value"][0]==ordinal and row["value"]["target"][0]==ordinal
        return batch
    native=dict(query=query,paths={})
    for name in ["idle","ice"]:
        run=c("run.start",build=auth["build"],seat=0,requestKey=key())["run"]
        t=0
        samples=[]
        try:
            if name=="ice":c("run.input",run=run,expectedTick=t,command=command,requestKey=key())
            for tick in [19,21,50]:
                result=c("run.step",run=run,ticks=tick-t,expectedTick=t,requestKey=key())
                t=result["tick"]
                assert t==tick,result
                switched=name=="ice" and tick>=20
                batch=inspect(run,t,fx,keys if switched else defaults,int(switched))
                samples.append(dict(tick=t,digest=result["digest"],rows=batch["rows"]))
            rec=c("run.recording",run=run)["recording"]
            native["paths"][name]=dict(seed=rec["seed"],inputs=rec["inputs"],samples=samples)
        finally:
            c("run.stop",run=run,expectedTick=t,requestKey=key())
    assert native["paths"]["idle"]["seed"]==native["paths"]["ice"]["seed"]
    write(p.out/"native.json",native)
    print("Native matched control and named choices at ticks 19, 21 and 50",flush=True)
    malformed=copy.deepcopy(fx)
    del malformed["resources"]["ice"]
    try:p.cook("create",dict(effect=malformed))
    except RuntimeError as e:
        assert "missing gradient resource ice" in str(e),e
    else:raise AssertionError("Missing gradient accepted")
    assert c("session.attach")["revision"]==made["revision"]
    reordered=copy.deepcopy(fx)
    for spec in reordered["params"].values():spec["values"].reverse()
    assert reordered["params"]["palette"]["values"][0]=="ice"
    missing=copy.deepcopy(reordered)
    missing["params"]["palette"]["values"]=["ember"]
    del missing["resources"]["ice"]
    versions=[made["revision"]]
    digest=made["source"]
    for effect in (reordered,missing):
        plan=p.cook("create",dict(effect=effect))
        p.bind(plan,digest)
        versions.append(p.rev)
        digest=plan["report"]["digest"]
    run=c("run.start",revision=versions[0],seat=0,requestKey=key())["run"]
    t=0
    events=[]
    def swap(index):
        digest=c("run.inspect",run=run)["pluginInputs"]["vfx"]
        return c("run.reload",run=run,revision=versions[index],expectedTick=t,
                 pluginInput=dict(id="vfx",expected=digest),requestKey=key())
    try:
        c("run.input",run=run,expectedTick=0,command=command,requestKey=key())
        for n,(effect,ordinal) in enumerate(((fx,1),(reordered,0),(fx,1))):
            t=c("run.step",run=run,ticks=24 if n==0 else 5,expectedTick=t,requestKey=key())["tick"]
            batch=inspect(run,t,effect,keys,ordinal)
            events.append(dict(tick=t,ordinal=ordinal,batch=batch))
            if n==2:break
            if n==1:
                checkpoint=c("run.inspect",run=run)
                try:swap(2)
                except RuntimeError as e:
                    reason=str(e)
                    failed=next(row["key"] for row in made["parameters"] if row["id"]=="palette")
                    assert "migration_rejected" in reason and '"reason":10' in reason,reason
                    assert '"failedHandle":257' in reason and f'"failedKey":{failed}' in reason
                    print("Rejected removed active palette",failed,flush=True)
                else:raise AssertionError("Missing active selection accepted")
                assert c("run.inspect",run=run)==checkpoint
                assert inspect(run,t,effect,keys,ordinal)==batch
                events[-1]["refusal"]=reason
            result=swap(1-n)
            receipt=result["pluginInput"]["result"]
            assert receipt["status"]==1 and receipt["keptParameters"]==5 and receipt["keptInstances"]==1
            events[-1]["migration"]=result["pluginInput"]
        write(p.out/"epochs.json",dict(events=events,revisions=versions))
    finally:
        c("run.stop",run=run,expectedTick=t,requestKey=key())
    print("Reordered, rejected removal and rolled back all five choices")


def maximum(p):
    """Exercise the migration fuel ceiling through the normal guest."""
    values=[f"k{i}" for i in range(256)]
    effect=dict(id="full",params={f"mode{i}":dict(type="enum",values=values,default="k0") for i in range(16)},
                emitters=[dict(id="particle",capacity=16,spawn=dict(rate=1),init=dict(life=1),
                               render=[dict(type="sprite")])])
    first=p.cook("create",dict(effect=effect))
    p.bind(first)
    game="""return {step(f){
      const m=f.extension("vfx").methods
      if(f.tick<=16)m.play("start",{request:f.tick,seed:3,position:[0,0,0],owner:null})
      if(f.results.start&&f.results.start.status!==1)throw Error("start failed")
    }}"""
    c=p.client
    p.rev=c("scene.patch",base=p.rev,ops=[dict(op="script.set",id="game",source=game)],requestKey=key())["revision"]
    revision=p.rev
    values.reverse()
    replacement=p.cook("create",dict(effect=effect))
    p.bind(replacement,first["report"]["digest"])
    run=c("run.start",revision=revision,seat=0,requestKey=key())["run"]
    t=0
    try:
        t=c("run.step",run=run,ticks=20,expectedTick=0,requestKey=key())["tick"]
        last=c("run.inspect",run=run)["pluginInputs"]["vfx"]
        swap=c("run.reload",run=run,revision=p.rev,expectedTick=t,pluginInput=dict(id="vfx",expected=last),requestKey=key())
        receipt=swap["pluginInput"]["result"]
        assert (receipt["status"],receipt["keptInstances"],receipt["keptParameters"])==(1,16,256)
        query=[dict(plugin="vfx",method="value",args=dict(handle=257,param=item["key"]))
               for item in first["report"]["parameters"]]
        rows=c("play.inspect",run=run,extensionQueries=query)["extensionQueries"]["rows"]
        assert len(rows)==len(first["report"]["parameters"])==16
        for record,setting in zip(rows,first["report"]["parameters"]):
            assert record["value"]["choice"]==setting["choices"][0]["key"]
            assert record["value"]["value"][0]==255
        write(p.out/"maximum.json",dict(migration=swap["pluginInput"],rows=rows))
    finally:
        c("run.stop",run=run,expectedTick=t,requestKey=key())
    print("Retained 256 active selections across 4096 reordered options")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    parser.add_argument("engine",type=Path,nargs="?")
    args=parser.parse_args()
    project=Project(args.package,args.out,args.engine)
    prepare(project)
    maximum(project)
