"""Project-specific ceilings, release identity, rollback and native/player parity."""
import json
from engine_fixture import fixture


def scaffold(p, name):
    path=p.temp/name
    p.call("plugin.package.create",id=name,path=str(path),template="simulation-v2",
           requestKey="new-"+name)
    manifest=path/"plugin.json"
    pkg=json.loads(manifest.read_text())
    module=pkg["wasm"]["manifest"]
    module["limits"].update(fuel=4_000_000,memoryPages=2)
    pkg["resources"]=module["limits"]
    sim=module["simulation"]
    sim.update(systemFuel=dict(postPhysics=3_200_000),methods={"sample":{"fuel":20_000}})
    manifest.write_text(json.dumps(pkg,indent=2)+"\n")
    src=path/"src/main.wat"
    text=src.read_text().replace('(memory (export "memory") 1)',
        '(memory (export "memory") 2)\n  (data (i32.const 1000) "'+name+'x'*84_000+'")')
    text=text.replace('i32.const 64 i32.const 64 i32.load',
        '(if (i32.ne (local.get 0) (i32.const 2)) (then (return (i32.const 0))))\n'
        '    i32.const 64 i32.const 64 i32.load')
    src.write_text(text)
    return dict(path=str(path),allow={name:pkg["permissions"]})


def limits(phase=9000,method=2000):
    return dict(systemFuel=dict(postPhysics=phase),methodFuel=dict(sample=method))


def trial(p):
    ids=["guest"+str(k) for k in range(9)]
    head=lambda:p.call("session.attach")["revision"]
    previous=head()
    original=p.call("project.inspect")["tree"]
    rejected=[]
    for i,name in enumerate(ids):
        opts=scaffold(p,name)
        install=dict(opts,base=previous)
        if i==0:
            p.call("plugin.package.install",**opts,budgets={name:limits()},requestKey="global",
                   reject="require a project",**{"global":True})
            p.call("plugin.package.install",**install,budgets={"other":limits()},requestKey="unknown",
                   reject="no resolved package")
            rejected.extend(["global","unknown"])
        if i==5:
            p.call("plugin.package.install",**install,requestKey="exceeds",reject="16000000")
            assert previous==head()
            rejected.append("over-reserved")
            # Cap existing and new hooks in the same install transaction.
            install.update(budgets={n:limits() for n in ids[:6]})
        if i>5:
            install.update(budgets={name:limits()})
        result=p.call("plugin.package.install",**install,requestKey="install-"+name)
        previous=result["revision"]
        cost=result["details"]["reservations"]
        assert cost["systemFuelPerTick"]==(i+1)*(3200000 if i<5 else 9000),cost
    info=p.mcp("plugin.inspect")
    totals=info["reservations"]
    assert cost==totals and 700000<totals["encodedBytes"]<totals["encodedLimit"]==4*1024*1024
    assert totals["systemLimit"]==16_000_000 and totals["declaredSystemFuelPerTick"]==28_800_000
    assert totals["systemFuelPerTick"]==81000 and len(info["plugins"])==9
    assert all(g["effective"]==g["project"]==limits() for g in totals["guests"].values())
    assert len(set(rec["digest"] for rec in info["plugins"]))==9
    assert p.call("plugin.package.test",examples=True)["examples"]["passed"]==9
    pinned=p.call("plugin.package.list")["lock"]
    sample=p.call("plugin.run",id=ids[0],case={"calls":[{"tick":1,"method":"sample"}]})["report"]
    assert sample["hooks"][0]["postPhysics"]["fuelLimit"]==9000
    assert sample["methods"][0]["cost"]["fuelLimit"]==2000
    for bad,match in [(limits(0),"must fit"),(limits(3200001),"must fit"),
                      (limits(2000,20001),"must fit"),({"systemFuel":{"prePhysics":1}},"no declared"),
                      ({"methodFuel":{"bogus":100}},"no declared"),({"systems":{}},"invalid project budget")]:
        p.call("plugin.budget",id=ids[0],base=previous,budget=bad,reject=match,
               requestKey="reject"+str(len(rejected)))
        rejected.append(bad)
    assert head()==previous
    # An under-budgeted late callback must abandon every earlier guest's effects.
    bad=p.mcp("plugin.budget",id=ids[-1],base=previous,budget=limits(1),requestKey="late")["revision"]
    run=p.call("run.start",revision=bad,requestKey="broken")["run"]
    start=p.call("play.inspect",run=run)
    aborted=p.call("run.step",run=run,expectedTick=0,ticks=1,requestKey="overrun")
    assert aborted["tick"]==0 and "fuel" in aborted["failure"]["message"].lower(),aborted
    after=p.call("play.inspect",run=run)
    assert start["digest"]==after["digest"] and start["extensions"]==after["extensions"]
    assert p.call("plugin.package.list")["lock"]==pinned
    p.call("plugin.package.test",id=ids[-1],reject="fuel")
    bad_query=p.call("plugin.budget",id=ids[-1],base=bad,budget=limits(9000,1),requestKey="q")["revision"]
    p.call("plugin.run",id=ids[-1],case={"calls":[{"tick":1,"method":"sample"}]},reject="fuel")
    source='return (await call("plugin.budget",{base:ctx.revision,id:"guest8",budget:{},requestKey:ctx.task+"/reset"})).revision'
    cleared=p.call("script.run",source=source,requestKey="cleared")["result"]
    assert cleared!=bad_query
    assert p.call("plugin.inspect")["reservations"]["systemFuelPerTick"]==3200000+8*9000
    stable=p.call("plugin.package.rollback",base=cleared,to=previous,requestKey="roll")["revision"]
    assert p.call("plugin.package.list")["lock"]==pinned
    assert p.call("plugin.inspect")["reservations"]==totals
    run=p.call("run.start",revision=stable,requestKey="working")["run"]
    done=p.call("run.step",run=run,expectedTick=0,ticks=12,requestKey="success")
    assert done["tick"]==12,done
    state=p.call("play.inspect",run=run)
    assert all(state["extensions"][i]["channels"]["count"]["tick"]==12 for i in ids)
    digest=done["digest"]
    proof=dict(guests=9,rawBytes=sum(rec["bytes"] for rec in info["plugins"]),
               totalEncoded=totals["encodedBytes"],systemReserved=totals["systemFuelPerTick"],
               declared=totals["declaredSystemFuelPerTick"],system=sample["hooks"][0]["postPhysics"],
               method=sample["methods"][0]["cost"],rollback=True,pinStable=True,
               denials=len(rejected)+3,overrun=aborted["failure"]["message"],digest=digest)
    if p.client:
        p.export(stable)
        proof.update(build=p.build,ledger=p.compare(run))
    for name in reversed(ids):
        stable=p.call("plugin.package.remove",base=stable,id=name,requestKey="remove-"+name)["revision"]
    assert p.call("project.inspect")["tree"]==original
    proof.update(restored=True)
    return proof


if __name__=="__main__":
    with fixture("budgets",capabilities=["read","stage","commit","execute","acquire"]) as (p,_):
        print(json.dumps(trial(p),indent=2))
