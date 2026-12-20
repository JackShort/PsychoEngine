"""Test the optional 200 + 40 actor route on a local copy of an approved project.

Supply ENSEMBLE_SOURCE and a fresh ENSEMBLE_PROOF outside the project. No game,
licensed asset, capture or derived bundle belongs in this package.
"""
import json
import math
import os
from pathlib import Path
import sys

from verify import GRANT, ROOT, guestbuild, verify_sdk
from routes import formation
from film import open_project

HOME=Path(os.environ["ENGINE_HOME"])
sys.path.insert(0,str(HOME/"tests/plugins"))
from motion_roster import copy_project

DYES=[[.025,.19,.094],[.67,.238,.027],[.028,.14,.405],[.534,.024,.04]]


def emblem(owner):
    # Original, editable masks for a leaf, solar disk, three waves and thorn.
    def on(x,y):
        if owner==0:
            edge=.235+.257*math.sin(3.2*(y+.65))**2+.078*math.cos(13*y)
            return (abs(y)<.72 and abs(x)<edge*math.sqrt(max(0,1-(y/.72)**2))
                    and (abs(x)>.032 or y<-.17)) or (abs(x)<.043 and .55<y<.89)
        if owner==1:
            r=math.hypot(x,y)
            return r<.38 or .49<r<.82 and math.cos(math.atan2(y,x)*12)>.12
        if owner==2:
            return abs(x)<.86 and any(abs(y-h-.112*math.sin(6*x))<.083 for h in (-.44,0,.44))
        return abs(x)<.08 and abs(y)<.82 or abs(y)<.73 and abs(x)<.54 and any(
            abs(y-h+.83*abs(x))<.098 for h in (-.33,.045,.43))
    return [sum(1<<i for i in range(32) if on((i-15.5)/16,(15.5-j)/16))
            for j in range(32)]


def pages(p,rev,operation,**options):
    rows=[]
    while True:
        page=p.call(operation,revision=rev,limit=100,**options)
        rows.extend(page["rows"])
        if not page.get("cursor"):
            assert len(rows)==page["total"]
            return rows
        options["cursor"]=page["cursor"]


def wardrobe(rows,groups):
    by_source={g["entity"]:g for g in groups}
    outfits={}
    for row in rows:
        horse=row["kind"]=="horse"
        owner=by_source[row["source"]]["owner"]
        outfits[row["entity"]]=dict(
            # Keep the original cloaks and saddle blankets. Add complementary
            # cloth favours to a shoulder joint and the base of the tail.
            jointName="tail02bone" if horse else "pauldron_r",
            offset=[-.035,.0,-.049] if horse else [-.086,.03,-.095],
            orientation=[0,1,0,0] if horse else [0,-.9238795,0,.3826834],
            dimensions=[.068,.235,.099,.086] if horse else [.108,.315,.139,.144],
            tint=[.68*x for x in DYES[owner]],trim=[.69,.407,.096],wind=[2.4,.15,-.91],
            distance=[8.,19.],motif=owner)
    return outfits


def standard(owner,at,rotation):
    # Four static, two-sided standards outside the opening ranks. Leave
    # the controller's own markers, roster and movement logic in place.
    cloth=formation(HOME)[1]["standard"]
    cloth["Fabric"].update(motif=owner+3,tint=DYES[owner],wind=[.8,0,2.7],offset=[0,3.9,0])
    cloth["Emblem"]=dict(rows=emblem(owner))
    pins=cloth["MiniAnchors"]
    pins["local"]=[[x,3.9+y,z] for x,y,z in pins["local"]]
    parts=[
        dict(kind="cylinder",size=[.087,5.2,.087],translation=[-1.,1.4,-.066],segments=9,color="#714632"),
        dict(kind="box",size=[2.12,.067,.072],translation=[0,3.923,-.03],color="#a8794d"),
        dict(kind="sphere",size=[.16,.19,.16],translation=[-1.,4.09,-.066],segments=8,color="#d7a749")]
    return dict(op="create",id="fabric_standard_"+str(owner),at=at,components=dict(
        Transform=dict(rotation=rotation),Visual=dict(kind="group",parts=parts),Extensions=dict(cloth=cloth)))


def calls(p,prefix):
    # Request keys are shared across private branches of one project.
    def invoke(operation,**args):
        if "requestKey" in args:
            args["requestKey"]=prefix+args["requestKey"]
        return p.call(operation,**args)
    return invoke


def stage(p,prefix=""):
    c=calls(p,prefix)
    rev=c("session.attach")["revision"]
    assert c("plugin.inspect")["mode"]=="available"
    initial=c("run.start",revision=rev,seat=255,requestKey="untouched")["run"]
    roster=c("battle.roster",run=initial,links=True)
    assert roster["people"]==200 and roster["riderMountLinks"]==40
    rows=pages(p,rev,"plugin.animation.inspect",part="Cast")
    assert len(rows)==240 and len(set(row["entity"] for row in rows))==240
    mounts={pair["mount"]:pair["rider"] for g in roster["links"] for pair in g["riders"]}
    assert {r["entity"]:r["partner"] for r in rows if r["kind"]=="horse"}==mounts
    for asset,digest in {r["asset"]:r["sourceDigest"] for r in rows}.items():
        rev=c("plugin.animation.bind",asset=asset,meshId=digest,base=rev,
              requestKey="bind-"+asset)["revision"]
    rows=pages(p,rev,"plugin.animation.inspect",part="Cast")
    assert all(r["bound"] and not r.get("stale") for r in rows)
    plan=c("plugin.package.install",base=rev,path=str(ROOT),dryRun=True)["details"]
    assert plan["status"]=="review_permissions"
    rev=c("plugin.package.install",base=rev,path=str(ROOT),allow=GRANT,requestKey="install")["revision"]
    assert c("plugin.inspect")["mode"]=="passive"
    lock=c("plugin.package.list")["lock"]["cloth"]["sha256"]
    guide=c("run.start",revision=rev,seat=255,requestKey="placements")["run"]
    assert c("run.step",run=guide,expectedTick=0,ticks=1,requestKey="locate")["tick"]==1
    posts=[]
    for owner in range(4):
        group=next(g for g in roster["links"] if g["owner"]==owner and g["role"]=="foot")
        first=c("play.actors",run=guide,id=group["members"][0],fields=["translation","rotation"])["rows"][0]
        x,y,z=first["translation"]
        q=first["rotation"]
        outside=[x+4*(1-2*q[1]**2),y,z-8*q[3]*q[1]]
        posts.append(standard(owner,outside,q))
    rev=c("scene.patch",base=rev,ops=posts,requestKey="standards")["revision"]
    recipes=wardrobe(rows,roster["links"])
    source=(ROOT/"examples/ensemble.psy").read_text()
    preview=c("script.run",source=source,input=dict(garments=recipes),requestKey="preview")["result"]
    assert preview["ready"] and preview["count"]==240 and c("session.attach")["revision"]==rev
    changed=c("script.run",source=source,input=dict(garments=recipes,apply=True),requestKey="attach")["result"]
    rev=changed["revision"]
    assert len(pages(p,rev,"plugin.subjects",type="controller",plugin="cloth"))==240
    assert len(pages(p,rev,"plugin.subjects",type="authored",plugin="cloth"))==4
    names={k:{n["name"]:n["poseKey"] for n in c("plugin.animation.inspect",asset=k,
              revision=rev,limit=1)["binding"]["poseKeys"]} for k in preview["profiles"]}
    for row in rows:
        garment=recipes[row["entity"]]
        row["node"]=names[row["asset"]][garment["jointName"]]
        row["offset"]=garment["offset"]
    return rev,dict(placements=rows,roster=roster["identityDigest"],package=lock,
                    posts=[row["at"] for row in posts])


def trial(p,rev,proof,prefix=""):
    c=calls(p,prefix)
    def cap(base,name,value):
        return c("plugin.budget",id="cloth",base=base,budget=dict(systemFuel=dict(postPhysics=value)),
                 requestKey=name)["revision"]
    low=cap(rev,"overrun",100)
    zero=c("run.start",revision=low,seat=255,requestKey="before")
    failed=c("run.step",run=zero["run"],expectedTick=0,ticks=1,requestKey="abort")
    assert failed["tick"]==0 and failed["digest"]==zero["digest"] and "fuel" in failed["error"]
    proof["rollback"]=failed["error"]
    proof["cap"]=900000
    rev=cap(low,"budget",proof["cap"])
    run=c("run.start",revision=rev,seat=255,requestKey="costumed")["run"]
    proof["frames"]={}
    prior=0
    for t in (1,8,35,70,120):
        step=c("run.step",run=run,expectedTick=prior,ticks=t-prior,requestKey="at-"+str(t))
        assert step["tick"]==t and not step.get("error"),step.get("error")
        proof["frames"][t]=step["digest"]
        prior=t
        if t==8:
            save=c("run.snapshot",run=run,expectedTick=t,requestKey="checkpoint")["snapshot"]
    status=c("battle.roster",run=run)
    assert status["identityDigest"]==proof["roster"] and status["people"]==200
    proof["channels"]=c("play.inspect",run=run)["extensions"]["cloth"]["channels"]
    assert proof["channels"]["garments"]["used"]==34560
    assert proof["channels"]["deformation"]["used"]==88064
    assert proof["channels"]["emblems"]["used"]==576
    c("run.restore",run=run,snapshot=save,expectedTick=120,requestKey="restore")
    assert c("run.step",run=run,ticks=112,expectedTick=8,requestKey="resume")["digest"]==proof["frames"][120]
    c("run.seek",run=run,tick=35,expectedTick=120,requestKey="seek")
    assert c("run.step",run=run,ticks=85,expectedTick=35,requestKey="replay")["digest"]==proof["frames"][120]
    proof["restored"]=proof["replayed"]=True
    return rev


def main():
    source=Path(os.environ["ENSEMBLE_SOURCE"]).resolve()
    out=Path(os.environ["ENSEMBLE_PROOF"]).resolve()
    if source==out or source in out.parents or ROOT in out.parents:
        raise ValueError("Use a fresh local proof path outside the project and package")
    sdk=verify_sdk(HOME,os.environ["PIN"])
    out.mkdir(parents=True)
    copy_project(source,out/"blank")
    p=open_project(out)
    rev,proof=stage(p)
    print("Attached",len(proof["placements"]),proof["package"],flush=True)
    rev=trial(p,rev,proof)
    guestbuild.write(out/"native.json",proof)
    print("Replay and rollback checked",rev,flush=True)
    p.export(rev)
    guestbuild.write(out/"ensemble.json",dict(revision=rev,build=p.build,dist=str(p.dist),sdk=sdk,
                                             package=proof["package"]))
    assert verify_sdk(HOME,os.environ["PIN"])==sdk
    print("Private ensemble",p.build,flush=True)


if __name__=="__main__":
    main()
