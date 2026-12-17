"""Compare an ordinary level to one that actually unloads the first panel."""
import json
from pathlib import Path
import sys
from hashlib import sha256
from numerics import (guestbuild, PERMISSIONS, ROOT, banner, mantle,
                       curtain, mesh_net, capsule)


def stage(p,revision):
    panels=[banner(),mantle(),curtain(),mesh_net()]
    data=dict(failed=False,nodes=[],members=[],clasp=panels[1]["ids"]["attachments"]["clasp"],
              rail=panels[2]["ids"]["attachments"]["rail"])
    play=dict(state=data,sdk=dict(version=1),
              controls=dict(move=False,look=False,actions=[dict(id="cross",key="KeyC",label="Cross")]))
    ops=[dict(op="game.set",field="rules",value="game"),*[dict(op="game.set",field="play."+k,value=v) for k,v in play.items()],
         dict(op="script.set",id="game",source=(ROOT/"examples/yard/crossing.psy").read_text()),
         dict(op="create",id="foot",at=[2,1.9,0],components=dict(Body=capsule(.105,.473)))]
    for i,(key,panel) in enumerate(zip("abcd",panels)):
        fields=dict(Extensions={"cloth":panel["records"]})
        if key=="b":
            fields["Body"]=capsule(.282,.365)
        ops.append(dict(op="create",id=key,at=[i*2,3,0],components=fields))
    catalog=dict(version=1,initial="yard",shared=["camera","b","c","d","foot"],
                 references=["a","b","c","d"],scenes=dict(yard=dict(roots=["a"]),dock={}))
    ops.append(dict(op="level.configure",value=catalog))
    return p.call("scene.patch",base=revision,ops=ops,requestKey="transfer")["revision"]


def route(p,revision,cross):
    label="cross" if cross else "hold"
    start=p.call("run.start",revision=revision,seat=0,requestKey=label)
    run=start["run"]
    if cross:
        for tick,setting in ((9,dict(cross=1)),(10,{})):
            key=label+str(tick)
            cmd=dict(action="input",id=key,tick=tick,input=setting)
            p.call("run.input",run=run,expectedTick=0,requestKey=key,command=cmd)
    now=0
    sequence=[]
    for tick in (9,11,24):
        status=p.call("run.step",run=run,expectedTick=now,ticks=tick-now,requestKey=f"{label}-tick-{tick}")
        assert status["tick"]==tick,status.get("error")
        before=p.call("play.inspect",run=run)
        state=before["state"]
        assert not state["failed"]
        assert all(n["tick"]==tick-1 and n["count"] for n in state["nodes"])
        gone=cross and tick>=10
        expected=list("bcd" if gone else "abcd")
        assert sorted(state["members"])==expected,state["members"]
        level=before["level"]
        assert level["refs"]["a"]["status"]==("unloaded" if gone else "loaded")
        digest=sha256(json.dumps(state["nodes"],sort_keys=True).encode()).hexdigest()
        sequence.append(dict(tick=tick,level=level["id"],members=expected,observed=digest))
        now=tick
    return sequence


def verify(folder):
    folder.mkdir()
    p=guestbuild.Project(folder)
    rev=p.call("plugin.package.install",path=str(ROOT),base=p.base,allow={"cloth":sorted(PERMISSIONS)},
               requestKey="install")["revision"]
    rev=stage(p,rev)
    control=route(p,rev,False)
    change=route(p,rev,True)
    assert [x["observed"] for x in control]==[x["observed"] for x in change]
    source=(ROOT/"examples/plan.psy").read_text()+"\n"+(ROOT/"examples/bind.psy").read_text()
    def plan(name):
        row=dict(id=name,at=[0,3,0],components=banner()["records"])
        return p.call("script.run",source=source,input=dict(entities=[row],commit=True),
                      requestKey="test-"+name)["result"]
    denied=plan("camera")
    assert not denied["ok"] and denied["errors"][0]["resource"]=="panels",denied
    assert denied["totals"]["panels"]==5 and p.call("session.attach")["revision"]==rev
    revised=plan("a")
    assert revised["ok"] and revised["totals"]["panels"]==4,revised
    assert p.call("session.attach")["revision"]==revised["revision"]
    data=dict(revision=rev,control=control,transition=change,overflow=denied,replace=revised)
    guestbuild.write(folder/"comparison.json",data)
    return data


if __name__=="__main__":
    print(verify(Path(sys.argv[1]).resolve()))
