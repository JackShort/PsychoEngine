"""Exercise package updates, refusal, running sessions and rollback with two trusted Harbour releases."""
import argparse
import json
import os
from pathlib import Path
import sys

read=lambda path:json.loads(path.read_bytes())

def check_lock(p,expected):
    lock=p.call("plugin.package.list")["lock"]
    assert lock.keys()==expected.keys()
    for k,record in expected.items():
        actual=lock[k]
        assert actual==record,(k,actual,record)
    catalog=p.call("plugin.tools")["rows"]
    assert {m["package"] for m in catalog}==set(lock)
    assert all(m["sha256"]==lock[m["package"]]["sha256"] for m in catalog)
    return len(catalog)

def simulate(p,rev,route,tag):
    return dict(handle=p.call("run.start",revision=rev,seat=0,requestKey=tag+"/start")["run"],
                reference={v["tick"]:v for v in read(route/"observed.json")},
                tag=tag,tick=0,rows=[])

def progress(p,observation,ticks):
    run=observation["handle"]
    tag=observation["tag"]
    for target in ticks:
        ref=observation["reference"][target]
        current=observation["tick"]
        step=p.call("run.step",run=run,ticks=target-current,expectedTick=current,requestKey=tag+"/step/"+str(target))
        assert step["tick"]==target and step["digest"]==ref["digest"],(tag,target,step.get("error"))
        assert p.call("play.inspect",run=run)["state"]==ref["state"],(tag,target)
        observation["tick"]=target
        observation["rows"].append(dict(tick=target,digest=step["digest"]))

def finish(p,observation):
    p.call("run.stop",run=observation["handle"],expectedTick=observation["tick"],
           requestKey=observation["tag"]+"/stop")
    return observation["rows"]
def exercise(args):
    # Use the earlier project and public helper modules to reproduce the
    # authored scene. Package paths reference the two reviewed source trees.
    old=args.before.resolve()
    new=args.after.resolve()
    out=args.out.resolve()
    sdk=Path(os.environ["ENGINE_HOME"]).resolve()
    assert all(r!=out and r not in out.parents for r in (old,new,sdk))
    before=read(args.before_route/"lock.json")
    after=read(args.after_route/"lock.json")
    assert before.keys()==after.keys()
    selected=sorted(k for k in before if before[k]!=after[k])
    assert selected,"Expected at least one changed release"
    sys.path.insert(0,str(old/"tests/harbour"))
    import suite,compose
    from compose import assemble,gb
    assert old==compose.ROOT==assemble.ROOT
    initial=suite.verify(sdk,args.pin)
    out.mkdir(parents=True)
    results=dict(sdk=initial,updated=selected,steps=[])
    with gb.sandbox() as p:
        for name in sorted(before):
            for root,expected in [(old,before),(new,after)]:
                item=assemble.package_inputs(p,name,root=root)
                assert item["sha256"]==expected[name]["sha256"]
                assert item["allow"][name]==sorted(expected[name]["permissions"])
        base=compose.stage(p)
        results["before"]=dict(revision=base,methods=check_lock(p,before))
        first=simulate(p,base,args.before_route,"before")
        progress(p,first,[1,18])
        lock=dict(before)
        head=base
        for name in selected:
            params=assemble.package_inputs(p,name,root=new)
            grants=params.pop("allow")
            plan=p.call("plugin.package.update",base=head,dryRun=True,**params)["details"]
            assert plan["status"]=="review_permissions" and plan["required"]==grants
            p.call("plugin.package.update",base=head,requestKey="missing/"+name,
                   reject="plugin_permissions",**params)
            assert p.call("session.attach")["revision"]==head
            check_lock(p,lock)
            request=dict(base=head,requestKey="apply/"+name,allow=grants,**params)
            ticket=p.call("plugin.package.update",**request)
            head=ticket["revision"]
            assert p.call("plugin.package.update",**request)["revision"]==head
            lock[name]=after[name]
            count=check_lock(p,lock)
            results["steps"].append(dict(package=name,revision=head,denied=True,retried=True,
                                         release=lock[name]["sha256"],permissions=grants[name],methods=count))
            gb.write(out/"steps.json",results)
            print(name,head,count,"methods",flush=True)
        assert lock==after
        progress(p,first,[19,42,55,120])
        results["before"]["samples"]=finish(p,first)
        second=simulate(p,head,args.after_route,"after")
        progress(p,second,[1,18,19,42])
        results["after"]=dict(revision=head,methods=check_lock(p,after))
        restored=p.call("plugin.package.rollback",to=base,base=head,requestKey="back",
                        allow={k:v["permissions"] for k,v in before.items()})["revision"]
        results["rollback"]=dict(revision=restored,methods=check_lock(p,before))
        progress(p,second,[55,120])
        results["after"]["samples"]=finish(p,second)
        back=simulate(p,restored,args.before_route,"restored")
        progress(p,back,[1,18,19,42,55,120])
        results["rollback"]["samples"]=finish(p,back)
        assert results["rollback"]["samples"]==results["before"]["samples"]
    assert suite.verify(sdk,args.pin)==initial
    results["verified"]=True
    gb.write(out/"proof.json",results)
    print("verified",len(selected),"approved changes and rollback",flush=True)
if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("before",type=Path,help="Earlier trusted registry root")
    cli.add_argument("after",type=Path,help="Later trusted registry root")
    cli.add_argument("before_route",type=Path,help="Earlier qualified route folder")
    cli.add_argument("after_route",type=Path,help="Later qualified route folder")
    cli.add_argument("out",type=Path,help="Fresh external directory")
    cli.add_argument("--pin",required=True)
    if not __debug__:cli.error("Do not disable Python assertions")
    exercise(cli.parse_args())
