"""Replay two structural changes from source and from a stripped web build."""
import copy
import sys
from authoring import refusal
from project import Project, write, key, build
import falls


def exercise(c, base, target, start):
    run = c("run.start", **start, seat=0, requestKey=key())["run"]

    def inspect():
        return c("run.inspect",run=run)

    def change(op, t, **args):
        return c("run."+op, run=run, expectedTick=t, requestKey=key(), **args)

    def bind(t, rev, expect):
        args = dict(expectedTick=t, run=run, requestKey=key(), revision=rev,
                    pluginInput={"id":"vfx","expected":expect})
        reply = c("run.reload", **args)
        assert reply == c("run.reload", **args)
        assert reply["tick"]==t
        result = reply["pluginInput"]["result"]
        assert result["status"]==1 and result["tick"]==t and result["keptInstances"]==1, result
        assert result["keptParameters"]>=1 and result["clearedParticles"]>0, result
        return reply

    def input_of(state):
        return state["pluginInputs"]["vfx"]

    change("step",0,ticks=66)
    before = inspect()
    initial = input_of(before)
    held = c("play.inspect",run=run)["state"]["handle"]
    checkpoint=change("snapshot",66)["snapshot"]
    reject=[
        refusal(lambda:change("reload",65,revision=target),"tick_conflict"),
        refusal(lambda:change("reload",66,revision=target),"restart_required"),
        refusal(lambda:change("reload",66,revision=target,
                             pluginInput={"id":"vfx","expected":"0"*64}),"stale input")]
    assert inspect()==before
    first = bind(66,target,initial)
    changed = input_of(inspect())
    assert changed!=initial and changed==first["pluginInput"]["review"]["target"]
    assert c("play.inspect",run=run)["state"]["handle"]==held
    middle = change("step",66,ticks=45)
    second = bind(111,base,changed)
    assert input_of(inspect())==initial
    end = change("step",111,ticks=24)
    assert c("play.inspect",run=run)["state"]["handle"]==held
    record=c("run.recording",run=run)
    ledger=record["recording"]
    assert len(ledger["epochs"])==2 and ledger["digest"]==end["digest"]
    points=[]
    t=135
    for n,wanted in ((0,initial),(65,initial),(66,changed),(74,changed),
                     (110,changed),(111,initial),(112,initial),(135,initial)):
        q=change("seek",t,tick=n)
        active=inspect()
        assert q["tick"]==n and input_of(active)==wanted
        if n==66:assert q["digest"]==first["digest"]
        if n==111:assert q["digest"]==second["digest"]
        if n==135:assert q["digest"]==end["digest"]
        points.append(dict(tick=n,digest=q["digest"],input=wanted))
        t=n
    replay = dict(revision=record["revision"],recording=ledger)
    if record["baseBuild"]:replay["baseBuild"]=record["baseBuild"]
    new=c("run.start",**replay,requestKey=key())
    assert new["tick"]==t and new["digest"]==end["digest"]
    edited=copy.deepcopy(replay)
    edited["recording"]["epochs"][0]["input"]["result"]["keptInstances"]+=1
    try:c("run.start",**edited,requestKey=key())
    except RuntimeError as exc:
        assert any(s in str(exc) for s in ["receipt mismatch","recording_mismatch","incompatible_recording"]),exc
        reject.append("edited migration receipt")
    else: raise AssertionError("Edited receipt was trusted")
    fork=change("fork",135,tick=88)
    inspection=c("run.inspect",run=fork["run"])
    assert input_of(inspection)==changed and len(inspection["epochs"])==1
    restored=change("restore",135,snapshot=checkpoint)
    assert restored["digest"]==before["digest"] and input_of(inspect())==initial
    return dict(start=start,first=first["pluginInput"],second=second["pluginInput"],
                prior=before["digest"],between=middle["digest"],final=end["digest"],
                history=points,refused=reject,restored=restored["digest"],fork=inspection["digest"])


def run_test(p):
    c=p.client
    authored=falls.scene(p)
    rev=p.rev
    props=c("plugin.inspect",revision=p.rev)
    old=build(c,p.path,rev,props)
    source=authored["effect"]
    cfg=p.cook("patch",dict(expected=source,changes=[dict(path="emitters/spray/capacity",value=64)]),
               [dict(id="source",document="falls")],save="edit")
    p.bind(cfg,source)
    new=build(c,p.path,p.rev,props)
    preflight=c("plugin.preflight",id="vfx",fromBuild=old["build"],build=new["build"])
    assert preflight["compatible"] and preflight["review"]["strategy"]=="migrate",preflight
    assert not c("plugin.preflight",id="vfx",fromBuild=new["build"],build=new["build"])["compatible"]
    write(p.out/"pair.json",dict(preflight=preflight,before=old,after=new))
    results=[]
    for start in [dict(revision=rev),dict(build=old["build"])]:
        phase=exercise(c,rev,p.rev,start)
        print("Checked",start,phase["final"],flush=True)
        results.append(phase)
        write(p.out/"epochs.json",results)
    for name in results[0].keys()-{"start"}:
        assert results[0][name]==results[1][name],name
    assert results[0]["first"]["review"]==preflight["review"]


if __name__=="__main__":
    run_test(Project(sys.argv[1],sys.argv[2],sys.argv[3] if len(sys.argv)>3 else None))
