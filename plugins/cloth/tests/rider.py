"""Author, stage and export a courier with two independently moving colliders."""
from pathlib import Path
import os
import sys
import json
import subprocess
from numerics import ROOT, PERMISSIONS, guestbuild, mantle

from mesh import placement,read
from topology import stable
from fabric import bind
from build import DEFORM
from examples.yard.loom import bound, model

COURT=ROOT/"examples/rider"

def run(folder,home):
    folder.mkdir()
    p=guestbuild.Project(folder)
    p.call("plugin.package.install",path=str(ROOT),base=p.base,allow={"cloth":sorted(PERMISSIONS)},
           requestKey="install")
    pin=p.call("script.run",source=(COURT/"rig.psy").read_text(),input={},requestKey="cook")["result"]
    gameplay=(COURT/"game.psy").read_text()
    source=(home/"examples/programs/lib/scene.psy").read_text()+"\n"+(COURT/"author.psy").read_text()
    # The proxy includes the horse's barrel, tail and upper hind legs.
    extents=[.37,.355,.852]
    params=dict(clasp=stable("clasp"),gameplay=gameplay,saddleHalfExtents=extents)
    rev=p.call("script.run",source=source,input=params,requestKey="author")["result"]["revision"]
    inspection=p.call("plugin.animation.inspect",revision=rev,asset="courier",entity="rider")
    snapshot=read(p.call,"courier",rev,lod="coarse",rig=True)
    rig=placement(snapshot,inspection)
    assert pin["meshId"]==rig["meshId"] and inspection["active"]
    asset=mantle(rig)
    decoration=[]
    if DEFORM:
        asset=model(p,asset,"scarlet",0)
        rev=asset["projection"]["revision"]
        decoration=[dict(op="component.set",entity="cape",component="Visual",value=asset["visual"])]
    records=asset["records"]
    op=bind(asset,"rider")
    rev=p.call("scene.patch",base=rev,ops=[op]+decoration,requestKey="attach")["revision"]
    stream=bound(p,rev,dict(cape=asset)) if DEFORM else None
    run=p.call("run.start",revision=rev,seat=0,requestKey="start")["run"]
    at=0
    rows=[]
    for tick in (90,152,181,232):
        r=p.call("run.step",run=run,expectedTick=at,ticks=tick-at,requestKey="tick"+str(tick))
        assert r["tick"]==tick and not r.get("error"),r.get("error")
        state=p.call("play.inspect",run=run)["state"]
        rows.append(dict(tick=tick,digest=r["digest"],state=state))
        print(tick,state,flush=True)
        at=tick
    guestbuild.write(folder/"rider.json",dict(rows=rows))
    assert state["ticks"]==231 and state["resetAt"]==151
    assert state["releasedAt"]==181 and not state["releaseFailed"]
    assert state["maxPin"]<=.001 and state["contacts"]>0
    assert state["exhausted"]==0 and state["maxResidual"]<.003
    rec=p.call("run.recording",run=run)["recording"]
    p.export(rev)
    data=dict(rows=rows,revision=rev,build=p.build,dist=str(p.dist),asset=asset,take=rec,pin=pin,
              rig=rig,stream=stream,saddleHalfExtents=extents)
    guestbuild.write(folder/"rider.json",data)
    subprocess.run(["node","--no-warnings",str(ROOT/"tests/contact.mjs"),str(folder)],check=True)
    subprocess.run(["node","--no-warnings",str(ROOT/"tests/silhouette.mjs"),str(folder)],check=True)
    subprocess.run(["node","--no-warnings",str(ROOT/"tests/intervals.mjs"),str(folder)],check=True)
    subprocess.run(["node","--no-warnings",str(ROOT/"tests/pivots.mjs"),str(folder)],check=True)
    nodes=list(records["Anchors"]["nodes"])
    nodes[0]=0xffffffff
    bad=p.call("scene.patch",base=rev,ops=[dict(op="set",entity="rider",field="cloth.Anchors.nodes",
            component="Extensions",value=nodes)],requestKey="absent")
    zero=p.call("run.start",revision=bad["revision"],seat=0,requestKey="paused")
    failed=p.call("run.step",run=zero["run"],expectedTick=0,ticks=1,requestKey="absent-node")
    assert failed["tick"]==0 and failed["digest"]==zero["digest"] and "status 77" in failed["error"]
    p.call("scene.patch",base=bad["revision"],ops=[op],requestKey="recover")
    return dict(build=p.build,revision=rev,rows=rows,unavailable=failed["error"],
                summary=json.loads((folder/"contact.json").read_text())["summary"],
                intervals=json.loads((folder/"intervals.json").read_text())["summary"],
                pivots=json.loads((folder/"pivots.json").read_text())["summary"],
                parts=json.loads((folder/"silhouette.json").read_text())["summary"])

if __name__=="__main__":
    run(Path(sys.argv[1]).resolve(),Path(os.environ["ENGINE_HOME"]))
