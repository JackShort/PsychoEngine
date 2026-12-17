"""Preparation integrity, concurrent commit, conflicting edits and revert."""
from preparation import HERE,expect
from library import Library,paths,read,write,validate
from tempfile import TemporaryDirectory
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
from solid import Problem
import argparse


def prove(folder):
    store=Library(folder/"library")
    recipe=folder/"arch.json"
    model=folder/"source.json"
    params=read(HERE/"examples/arch.json")
    before=params["source"]
    write(model,before)
    params["source"]={"file":model.name}
    write(recipe,params)
    plan=store.draft(recipe)
    key=plan["id"]
    assert store.draft(recipe)==plan
    assert not store.index()["bindings"]
    assert store.plan(key)["asset"]==plan["asset"]
    a=store.asset(plan["asset"])
    assert validate(a)["valid"]
    graph=paths(a)
    assert len(graph["paths"]["lintel.slab2"]["via"])==2
    first=graph["paths"]["lintel.slab1"]["via"][0]
    assert paths(a,failed=[first])["unsupported"]==["lintel.slab1","lintel.slab2"]
    write(model,dict(before,material="slate"))
    stale=expect("plan.stale",store.commit,key,recipe,"stale")
    assert stale["files"]==["source.json"]
    assert not store.index()["bindings"]
    write(model,before)

    def apply(request):
        return store.commit(key,recipe,request)

    with ThreadPoolExecutor(max_workers=4) as workers:
        attempts=list(workers.map(apply,["introduce"]*8))
    assert all(result==attempts[0] for result in attempts)
    assert store.index()["serial"]==1
    assert store.index()["bindings"]["lintel"]==a["hash"]
    write(model,dict(before,material="slate"))
    assert apply("introduce")==attempts[0]
    expect("plan.conflict",store.commit,key,recipe,"second")
    next_plan=store.draft(recipe)
    assert next_plan["report"]["changes"]["rebuilt"]==["lintel"]
    expect("transaction.reused",store.commit,next_plan["id"],recipe,"introduce")
    result=store.commit(next_plan["id"],recipe,"update")
    assert result["after"]!=result["before"]==a["hash"]
    assert result["revision"]==2
    expect("transaction.conflict",store.revert,"introduce","overstep",2)
    expect("transaction.conflict",store.revert,"update","old-base",1)
    reverted=store.revert("update","rollback",2)
    assert store.revert("update","rollback",2)==reverted
    assert store.index()["bindings"]["lintel"]==a["hash"]
    assert store.asset(result["after"])["id"]=="lintel"
    assert store.index()["serial"]==3
    suspect=store.path("plans",key)
    write(suspect,dict(read(suspect),before="changed"))
    expect("plan.changed",store.plan,key)
    modified=store.path("assets",result["after"])
    write(modified,dict(read(modified),solver="bad"))
    expect("asset.version",store.asset,result["after"])
    return dict(accepted=attempts[0],trials=len(attempts),stale=stale,update=result,revert=reverted,
                immutable=store.index()["bindings"]["lintel"],initialPaths=graph)


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("--out",type=Path)
    opt=args.parse_args()
    with TemporaryDirectory() as temp:
        results=prove(Path(temp))
        print("Concurrent retries, stale inputs, restoration and immutable asset checks passed")
        if opt.out:
            write(opt.out,results)
