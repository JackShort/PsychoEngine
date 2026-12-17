"""Exercise public installed solid tools and derived surface publication."""
import argparse,sys,json,math
from pathlib import Path
HERE=Path(__file__).resolve().parent
ROOT=HERE.parent
AUTHOR=ROOT/"author"
TOOLS=ROOT.parents[1]/"tools"
sys.path[:0]=[str(TOOLS),str(TOOLS/"cookguest"),str(AUTHOR)]
import assemble
import guestbuild as gb
from verify import artifact,cook,release,hashes
from quarry import maps_for
from session import start,stop,verify_owners,route,bodies,step
NAME="destruction"
def publish(p,lock,stamp,*,args=None,files=None,commit=None,continuation=None,limit=None,**kwargs):
    src=(HERE/"fitted.psy").read_text()+"\n"+(HERE/"publish.psy").read_text()+"\nreturn await publishSolid(ctx.input)"
    choose=dict(release=lock,args=args or {},files=files or [],commit=commit,continuation=continuation,limit=limit)
    row=p.call("script.run",source=src,input=choose,requestKey=stamp,**kwargs)
    return row["result"] if "result" in row else row

def trial(folder):
    folder.mkdir(exist_ok=False)
    p=gb.Project(folder,"testSolid")
    base=assemble.install(p,[NAME])
    lock=release(p,NAME)
    maps=maps_for(p)
    base=p.call("session.attach")["revision"]
    query={"ops":[{"op":"replace","path":"/surfaces/outside","value":maps["azure"]},
                  {"op":"replace","path":"/surfaces/inside","value":maps["agate"]},
                  {"op":"replace","path":"/texelsPerMetre","value":584},
                  {"op":"add","path":"/effects","value":{"palette":{
                    "stone":{"color":"#925632","finish":[.76,.018,.035,.37]}}}}]}
    build=cook(p,NAME,lock,"compileSolid",query,"cut")
    probe=artifact(p,build,"probe")
    b=artifact(p,build,"binding")
    verification=p.call("plugin.run",id=NAME,case=probe)["report"]
    assert b["modelHash"]==build["report"]["modelHash"]
    gb.write(folder/"first.json",dict(release=lock,build=build,case=verification,binding=b))
    dry=publish(p,lock,"preflight",args=query)
    assert dry["revision"]==base==p.call("session.attach")["revision"]
    gb.write(folder/"preflight.json",dry)
    print("Reviewed",len(dry["models"]),"surfaces",build["report"]["parts"],"pieces",flush=True)
    actual=publish(p,lock,"accept",args=query,commit=dry["proposal"])
    gb.write(folder/"accepted.json",actual)
    assert actual["proposal"]==dry["proposal"]
    current=actual["revision"]
    assert current!=base and p.call("session.attach")["revision"]==current
    assert all(m["distribute"] and not m["reuse"] for m in actual["models"].values())
    cache=publish(p,lock,"again",args=query)
    assert cache["revision"]==current and all(m["reuse"] for m in cache["models"].values())
    reused=publish(p,lock,"repeat",args=query,commit=cache["proposal"])
    assert reused["revision"]==current
    gb.write(folder/"reused.json",reused)
    print("Verified idempotent publication",flush=True)
    return p,b,actual

def play(p,b,actual,folder):
    cfg=b["controller"]
    schedule={
       9:[["request1","detach",dict(group=6,request=1,cause=476)]],
       11:[["request2","impulse",dict(group=2,request=2,vector=[950,110,270],point=[0.4,1.55,0])]],
       24:[["request3","detach",dict(group=4,request=3,cause=477)]],
       26:[["request4","impulse",dict(group=4,request=4,vector=[1270,440,-680],point=[.72,1.11,-.12])]],
    }
    script="\n".join(["const collection="+json.dumps(cfg,separators=(",",":")),
                       "const schedule="+json.dumps(schedule,separators=(",",":")),
                       (AUTHOR/"runtime.psy").read_text(),(AUTHOR/"trial.psy").read_text()])
    source="\n".join(f.read_text() for f in (p.binary.parent/"examples/programs/lib/scene.psy",
                    AUTHOR/"create.psy",HERE/"solid-scene.psy"))
    result=p.call("script.run",source=source,input=dict(base=actual["revision"],binding=actual["binding"],
                  hash=b["source"],modelHash=b["modelHash"],gameplay=script),requestKey="mount-tablet")["result"]
    rev=result["revision"]
    print("Mounted",rev,flush=True)
    run=start(p,rev,folder)
    current=0
    checks=[]
    snapshot=None
    for at in [1,9,10,11,24,25,26,34,47,63,90]:
        row=step(p,run,current,at)
        current=at
        observed=bodies(p,run)
        owners=verify_owners(b,observed)
        if at in (10,24,25):
            measured=p.call("play.actors",run=run,fields=["inertiaOrientation"],limit=256)
            for item in measured["rows"]:
                k=item["id"]
                if k in owners and b["actors"][k]["body"]["kind"]=="dynamic":
                    q=item["inertiaOrientation"]
                    assert math.dist(q,b["actors"][k]["body"]["inertiaOrientation"])<2e-5
                    observed[k]["inertiaOrientation"]=q
        row.update(owners=owners,motion={k:observed[k] for k in owners})
        checks.append(row)
        if at==9:snapshot=p.call("run.snapshot",run=run,expectedTick=at,requestKey="pending")["snapshot"]
        print(at,owners,flush=True)
    gb.write(folder/"checkpoints.json",checks)
    from mechanics import verify_continuity,verify_release
    balance=verify_continuity(checks)
    gb.write(folder/"conservation.json",balance)
    print("Split errors",balance["residuals"],flush=True)
    released=checks[2]["motion"]["tablet.piece6"]
    home=b["actors"]["tablet.piece6"]["at"]
    jump=math.dist(released["translation"],home)
    print("First displacement",jump,"velocity",released["velocity"],flush=True)
    assert jump<0.005
    gb.write(folder/"contact.json",verify_release(b,released))
    assert [len(row["owners"]) for row in checks]==[3,3,2,2,2,3,3,3,3,3,3]
    assert all(x["accepted"] for x in checks[-1]["state"]["receipts"].values())
    assert checks[-1]["owners"]==["tablet.piece2","tablet.piece4","tablet.pin0"]
    p.call("run.restore",run=run,snapshot=snapshot,expectedTick=90,requestKey="recover")
    current=9
    for expected in checks[2:]:
        at=expected["tick"]
        replay=step(p,run,current,at,key="restored")
        assert replay["digest"]==expected["digest"]
        current=at
    stop(p,run,90)
    route(p,folder,rev,checks,dict(ids=list(b["actors"]),captures=[1,10,24,26,34,47,63,90]))
    print("Verified",len(checks),"checkpoints and",len(checks)-2,"restores",flush=True)

if __name__=="__main__":
    dest=Path(sys.argv[1]).resolve()
    project,binding,plan=trial(dest)
    play(project,binding,plan,dest)
