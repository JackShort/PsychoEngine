"""Release one powered actuator while turning. Compare P and L in world axes."""
import argparse
import json
import math
import subprocess
from pathlib import Path
from assembly import resolve
from dynamics import guestbuild,install,near
from showcase import ROOT,SDK,engine_record,with_libraries

HERE=ROOT/"tests"
RECIPE=dict(body="tug",mass=900,halfExtents=[.72,.45,1.4],gravityScale=0,aero=[0,0],
   required=["vehicle.thrusters","vehicle.separation"],parts={
      "pod":dict(type="thruster",at=[1.7,0,0],mass=100,solid=[.29,.29,.775],release="drivePod",
                 maxForceN=500,rise=0,input="right",visual={"id":"attachedPod"})})


def add(a,b):
    return [x+y for x,y in zip(a,b)]


def sub(a,b):
    return [x-y for x,y in zip(a,b)]


def scale(a,k):
    return [x*k for x in a]


def cross(a,b):
    x,y,z=a
    u,v,w=b
    return [y*w-z*v,z*u-x*w,x*v-y*u]


def rotate(q,v):
    return add(v,scale(cross(q[:3],add(cross(q[:3],v),scale(v,q[3]))),2))


def momentum(*actors):
    p=[0,0,0]
    l=[0,0,0]
    for b in actors:
        q=b["rotation"]
        axes=b.get("inertiaOrientation")
        if axes:
            q=add(add(scale(q[:3],axes[3]),scale(axes[:3],q[3])),cross(q[:3],axes[:3]))+[
                q[3]*axes[3]-sum(a*b for a,b in zip(q[:3],axes[:3]))]
        w=rotate([-q[0],-q[1],-q[2],q[3]],b["angularVelocity"])
        spin=rotate(q,[n*i for n,i in zip(w,b["inertia"])])
        moving=scale(b["velocity"],b["mass"])
        p=add(p,moving)
        l=add(l,add(spin,cross(b["worldCenterOfMass"],moving)))
    return p,l


def build(p,omit=False):
    install(p)
    rig=resolve(p,RECIPE,"prepare")
    assert rig["ok"],rig
    assert rig["body"]["mass"]==1000
    near(rig["body"]["centerOfMass"][0],.17,1e-6)
    assert max(map(abs,rig["preview"]["offDiagonal"]))<1e-8
    game="const rig="+json.dumps(rig["actor"])+"\nconst omitChild="+json.dumps(omit)+"\n"
    game+=(ROOT/"recipes/controller.psy").read_text()+(HERE/"separation.game.psy").read_text()
    params=dict(modules={},rig=rig,gameplay=game)
    source=with_libraries(HERE/"separation.psy")
    rev=p.call("script.run",source=source,input=params,requestKey="prepare-scene")["result"]["revision"]
    return rev,source,params


def inspect(p,run):
    fields=["id","translation","rotation","velocity","angularVelocity","enabled","mass",
            "inertia","inertiaOrientation","worldCenterOfMass","centerOfMass","visible"]
    return {r["id"]:r for r in p.call("play.actors",run=run,fields=fields)["rows"] if r["id"] in {"tug","drivePod"}}


def qualify(folder):
    folder.mkdir(exist_ok=True,parents=True)
    p=guestbuild.Project(folder)
    rev,source,args=build(p)
    run=p.call("run.start",revision=rev,seat=0,requestKey="start")["run"]
    def step(start,end,name):
        return p.call("run.step",run=run,expectedTick=start,ticks=end-start,requestKey=name)
    step(0,60,"turn")
    before=inspect(p,run)
    print("Before",before)
    save=p.call("run.snapshot",run=run,expectedTick=60,requestKey="save")["snapshot"]
    step(60,61,"release")
    after=inspect(p,run)
    print("After",after)
    assert before["tug"]["mass"]==1000 and not before["drivePod"]["enabled"]
    assert after["tug"]["mass"]==900 and after["drivePod"]["enabled"] and after["drivePod"]["mass"]==100
    assert after["tug"]["centerOfMass"]==[0,0,0]
    assert before["tug"]["angularVelocity"][1]>.3
    pre=before["tug"]
    offset=rotate(pre["rotation"],[1.7-.17,0,0])
    expected=add(pre["velocity"],cross(pre["angularVelocity"],offset))
    near(math.dist(after["drivePod"]["velocity"],expected),0,.00001)
    near(math.dist(after["drivePod"]["angularVelocity"],pre["angularVelocity"]),0,.00001)
    p0,l0=momentum(pre)
    p1,l1=momentum(after["tug"],after["drivePod"])
    dp,dl=math.dist(p0,p1),math.dist(l0,l1)
    print("Residuals",dp,dl,flush=True)
    near(dp,0,.01)
    near(dl,0,.03)
    final=step(61,240,"coast")
    end=inspect(p,run)
    assert math.dist(end["drivePod"]["translation"],end["tug"]["translation"])>2.7
    state=p.call("play.inspect",run=run)["state"]
    assert state["released"]==state["duplicate"]==state["event"]==1 and not state["force"]
    assert not state["mask"]&1
    rec=p.call("run.recording",run=run)["recording"]
    guestbuild.write(folder/"recording.json",rec)
    p.call("run.restore",run=run,expectedTick=240,snapshot=save,requestKey="restore")
    assert step(60,240,"again")["digest"]==final["digest"]
    p.call("workspace.sync",base=rev,requestKey="sync")
    dist=p.export(rev)
    base=next(dist.rglob("world.json")).parent
    trace=subprocess.run(["node",SDK/"tests/plugins/trace.mjs",base,folder/"recording.json"],capture_output=True,
        text=True,timeout=150,env=dict(p.env,TRACE=str(SDK/"target/debug/examples/trace"),CLIENT=str(base)))
    assert trace.returncode==0 and rec["digest"] in trace.stdout,trace.stderr[-1100:]
    print(trace.stdout,flush=True)
    guestbuild.write(folder/"author.json",dict(build=p.build,revision=rev,session=p.session,project=str(p.root),
        export=str(dist),runtime=engine_record(p.binary,dist,source,args,None)))
    guestbuild.write(folder/"measures.json",dict(before=before,after=after,end=end,state=state,linearError=dp,
        angularError=dl,pBefore=p0,pAfter=p1,lBefore=l0,lAfter=l1,trace=trace.stdout.strip(),digest=rec["digest"]))


def reject():
    with guestbuild.sandbox() as p:
        rev,_,_=build(p,True)
        run=p.call("run.start",revision=rev,seat=0,requestKey="start")["run"]
        p.call("run.step",run=run,ticks=60,expectedTick=0,requestKey="before")
        old=inspect(p,run)
        err=p.call("run.step",run=run,ticks=1,expectedTick=60,requestKey="bad")
        assert inspect(p,run)==old
        assert err["failure"]["lastValidTick"]==err["tick"]==60 and "status 43" in err["error"]
        return dict(message=err["error"],unchanged=True,tick=err["tick"])


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--browser",action="store_true")
    args=parser.parse_args()
    folder=args.folder.resolve()
    qualify(folder)
    guestbuild.write(folder/"failure.json",reject())
    if args.browser:
        subprocess.run([SDK/"scripts/with-env","node",HERE/"separation-browser.mjs",folder],
                       cwd=folder,check=True,timeout=120)
