"""Verify streamed identity and removal with a real two-cell transition."""
import argparse
from habitat import *
from build import PERMISSIONS

def run(folder):
    folder.mkdir(parents=True)
    p=guestbuild.Project(folder,"crossing")
    p.call("plugin.package.install",base=p.base,path=str(ROOT),
           allow={"vegetation":sorted(PERMISSIONS)},requestKey="install")
    revision=p.call("script.run",source=(ROOT/"tests/cells.psy").read_text(),requestKey="cells")["result"]
    run=p.call("run.start",revision=revision,seat=0,requestKey="start")["run"]
    step=p.call("run.step",run=run,expectedTick=0,ticks=16,requestKey="travel")
    if step["tick"]!=16:raise RuntimeError(step.get("failure"))
    data=p.call("play.inspect",run=run)
    state=data["state"]
    print(state)
    history=state["observed"]
    assert state["active"]=="oak"
    assert history["grove-1"]["removed"] and history["grove-3"]["removed"]
    assert history["grove-1"]["stable"]==history["grove-3"]["stable"]==8013
    assert history["grove-3"]["event"]==3001 and history["grove-3"]["species"]==0
    assert history["marsh-2"]["stable"]==8014 and not history["marsh-2"]["removed"]
    assert state["records"]["removed"]==1
    save(folder/"stream.json",dict(revision=revision,state=state,digest=step["digest"]))

def handoff(folder):
    folder.mkdir(parents=True)
    p=guestbuild.Project(folder,"felling")
    p.call("plugin.package.install",base=p.base,path=str(ROOT),
           allow={"vegetation":sorted(PERMISSIONS)},requestKey="install")
    revision=p.call("script.run",source=(ROOT/"tests/handoff.psy").read_text(),
          input=dict(fields=(ROOT/"runtime/fields.psy").read_text()),requestKey="handoff")["result"]
    run=p.call("run.start",revision=revision,seat=0,requestKey="start")["run"]
    step=p.call("run.step",run=run,expectedTick=0,ticks=3,requestKey="inspect")
    if step["tick"]!=3:raise RuntimeError(step.get("failure"))
    state=p.call("play.inspect",run=run)["state"]
    print(state)
    a,b=state["before"],state["after"]
    assert a["old"]==["oak"] and not a["next"] and not a["removed"] and a["status"]=="blocked"
    assert b["next"]==["trunk"] and not b["old"] and b["removed"] and b["status"]=="ready"
    assert b["event"]==state["packet"]["event"]==501
    assert a["stable"]==b["stable"]==state["packet"]["stable"]==701
    assert b["commit"]==b["tick"]==state["packet"]["tick"]==2
    save(folder/"change.json",dict(revision=revision,state=state,digest=step["digest"]))

if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("out",type=Path)
    folder=ap.parse_args().out.resolve()
    run(folder)
    handoff(folder/'handoff')
