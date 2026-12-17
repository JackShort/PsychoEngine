"""An exact paired capture with the clasp still attached as an internal control."""
from pathlib import Path
import json,math,os
from verify import guestbuild,verify_sdk,ROOT
from film import open_project
from controller_groups import isolate,intent

def capture(p,rev):
    handle=p.call("run.start",revision=rev,seat=0,requestKey=intent("ride"))["run"]
    steps={}
    at=0
    for t in (150,151,152,179,180,181,185,195,205,214,215,216,232):
        s=p.call("run.step",run=handle,expectedTick=at,ticks=t-at,requestKey=intent("sample"))
        assert s["tick"]==t and not s.get("failure")
        shot=p.call("play.inspect",run=handle,extensionQueries=[
                dict(plugin="cloth",method="nodes",args=dict(target="rider")),
                dict(plugin="cloth",method="budget",args=dict(target="rider"))])
        points,measure=[r["value"] for r in shot["extensionQueries"]["rows"]]
        assert points["ready"] and points["tick"]==t and points["count"]==49
        rows=slice(0,points["count"])
        steps[t]=dict(digest=s["digest"],tip=points["positions"][0],fixed=points["pinned"][0],
                 pins=points["positions"][1:7],pinned=sum(points["pinned"][rows]),
                 maximum=max(math.hypot(*v) for v in points["velocities"][rows]),
                 releasedAt=shot["state"]["releasedAt"],translation=[shot["state"][k] for k in ("x","z")],
                 pinError=measure["anchorError"],teleported=measure["teleported"])
        at=t
    return steps

def test(out):
    ref=json.loads((out/"rider.json").read_text())
    p=open_project(out)
    old=p.call("session.attach")["revision"]
    lock=p.call("plugin.package.list")["lock"]["cloth"]["sha256"]
    base=ref["revision"]
    isolate(p,base)
    script=(ROOT/"examples/rider/game.psy").read_text()
    assert script.count("if(t===180)")==1
    hold=script.replace("if(t===180)","if(t===18000)")
    changed=p.call("scene.patch",base=base,ops=[dict(op="script.set",id="game",source=hold)],
                     requestKey=intent("hold"))["revision"]
    a,b=capture(p,base),capture(p,changed)
    tip={t:math.dist(a[t]["tip"],b[t]["tip"]) for t in a}
    print("Released tip distances",tip,flush=True)
    print("Reset and rebase",[(t,a[t]["maximum"],a[t]["teleported"]) for t in (150,151,152,214,215,216)])
    guestbuild.write(out/"fastener.json",dict(release=base,hold=changed,lock=lock,normal=a,control=b,differenceM=tip))
    assert all(a[t]["pins"]==b[t]["pins"] and a[t]["translation"]==b[t]["translation"] for t in a)
    assert all(a[t]["pinned"]==(7 if t<180 else 6) and b[t]["pinned"]==7 for t in a)
    assert a[181]["releasedAt"]==181 and b[232]["releasedAt"]==0
    assert all(tip[t]==0 for t in a if t<180) and max(tip.values())>.015
    assert a[151]["teleported"] and not a[215]["teleported"]
    assert max(a[151]["maximum"],a[215]["maximum"])<8
    assert all(a[t]["pinError"]<=.001 for t in a)
    for row in ref["rows"]:
        if row["tick"] in a:assert a[row["tick"]]["digest"]==row["digest"]
    assert open_project(out).call("session.attach")["revision"]==old
if __name__=="__main__":
    import sys
    test(Path(sys.argv[1]).resolve())
