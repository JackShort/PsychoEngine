"""Rebuild two isolated public projects, run and export the same route."""
import argparse
import json
import os
from pathlib import Path
import subprocess
from time import perf_counter
from assembly import resolve
from dynamics import N, HEIGHT, car, guestbuild, install
from modules import transmission, tug
from showcase import ROOT, SDK, engine_record, with_libraries

HERE=ROOT/"tests"
# Each input is held until the next. Commands are queued before stepping.
ROUTE=[(1,0,1,0),(55,.85,1,0),(95,-.85,1,0),(135,.85,1,0),
       (175,-.85,1,0),(191,-.85,1,1),(195,-.85,1,0),(215,.28,1,0)]
TICKS=360


def prepare(p):
    actors=[]
    for i in range(16):
        kwargs=dict(at=[(i-7)*90,HEIGHT,0],linearDamping=0,angularDamping=0)
        vehicle={}
        mode=False
        if i==0:
            kwargs.update(mass=1000)
        if i in [1,2,3,4]:
            kwargs.update(velocity=[0,0,-20])
            vehicle.update(abs=1 if i<=2 else 0,wetLoss=.45)
        if i in [5,6]:
            vehicle.update(terrain=[.19,.01],traction=1 if i==5 else 0)
        if i in [7,8,9]:
            kwargs.update(velocity=[0,0,-16])
            vehicle.update(stability=1 if i==7 else 0)
        if i==9:
            mode=dict(model=3)
        if i==10:
            kwargs.update(mass=3625)
            pairs=[-2.35,-1.2,0,1.2,2.35,0]
            vehicle.update(count=10,mounts=[[x,.12,z,.365] for z in pairs for x in [-.97,.97]],
                           roles=[[int(i<4),1,1,int(i>=6)] for i in range(N)])
        if i==12:
            kwargs.update(velocity=[0,0,-18])
        if i==13:
            mode=True
        if i==14:
            mode=dict(automatic=False)
        c=transmission(mode,setup=vehicle,**kwargs)
        if i==10:
            c["body"]["shape"]["halfExtents"]=[.96,.35,2.92]
        if i==11:
            c=tug(p)
            c["at"]=kwargs["at"]
            c["at"][1]=4
            c["components"]["Parts"]["controls"]=[[1,0]]*2+[[0,0]]*(N-2)
        if i==15:
            hover=resolve(p,dict(preset="hovercraft"),"hover")
            assert hover["ok"]
            c.update(body=hover["body"],components=hover["components"])
            c["at"][1]=1.55
            c["components"]["Parts"]["controls"]=[[.63,0]]+[[1,0]]*4+[[0,0]]*(N-5)
        c["id"]="v"+str(i)
        c["body"].update(kind="dynamic",terrain=True)
        actors.append(c)
    return actors


def launch(folder,actors=None):
    folder.mkdir(parents=True,exist_ok=True)
    p=guestbuild.Project(folder)
    plain=actors is not None
    if not plain:
        install(p)
        actors=prepare(p)
    source=with_libraries(HERE/"fleet.psy")
    args=dict(plain=plain,actors=actors,modules={},gameplay=(HERE/"fleet.game.psy").read_text())
    revision=p.call("script.run",requestKey="assemble",source=source,input=args)["result"]["revision"]
    p.call("workspace.sync",base=revision,requestKey="sync")
    dist=p.export(revision)
    report=dict(build=p.build,revision=revision,session=p.session,project=str(p.root),export=str(dist),
        runtime=engine_record(p.binary,dist,source,args,None),plain=plain)
    guestbuild.write(folder/"author.json",report)
    guestbuild.write(folder/"lanes.json",actors)
    print("Bare" if plain else "Installed",p.build,flush=True)
    return p,report,actors


def record(p,report):
    run=p.call("run.start",revision=report["revision"],seat=0,requestKey="start")["run"]
    for j,(t,x,y,view) in enumerate(ROUTE):
        p.call("run.input",run=run,command=dict(action="input",tick=t,id="inputs"+str(j),
               input={"moveX":x,"moveY":y,"view":view}),expectedTick=0,requestKey="cmd"+str(j))
    stats=[]
    for t in range(0,TICKS,30):
        start=perf_counter()
        response=p.call("run.step",run=run,ticks=30,expectedTick=t,requestKey="step"+str(t))
        stats.append(dict(tick=t+30,wallMs=1000*(perf_counter()-start),digest=response["digest"]))
        if t==150:
            save=p.call("run.snapshot",run=run,expectedTick=180,requestKey="checkpoint")["snapshot"]
            middle=p.call("run.recording",run=run)["recording"]
    recording=p.call("run.recording",run=run)["recording"]
    assert stats[-1]["digest"]==recording["digest"]
    guestbuild.write(p.temp/"recording.json",recording)
    guestbuild.write(p.temp/"native.json",dict(moving=middle,steps=stats))
    p.call("run.restore",run=run,expectedTick=TICKS,snapshot=save,requestKey="restore")
    resumed=p.call("run.step",run=run,ticks=TICKS-180,expectedTick=180,requestKey="resumed")
    assert resumed["digest"]==recording["digest"]
    print("Native",recording["digest"],flush=True)
    base=next(p.dist.rglob("world.json")).parent
    output=subprocess.run(["node",SDK/"tests/plugins/trace.mjs",base,p.temp/"recording.json"],
        env=dict(p.env,TRACE=str(SDK/"target/debug/examples/trace"),CLIENT=str(base)),
        text=True,capture_output=True,timeout=300)
    assert output.returncode==0 and recording["digest"] in output.stdout,output.stderr[-1600:]
    print(output.stdout,flush=True)
    guestbuild.write(p.temp/"native.json",dict(moving=middle,steps=stats,trace=output.stdout.strip(),
                                              restored=resumed["digest"]))


def inspect(folder):
    subprocess.run(["node",HERE/"measure.mjs",folder],check=True,timeout=240)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("folder",type=Path)
    cli.add_argument("--record-only",action="store_true")
    cli.add_argument("--browser",action="store_true")
    cli.add_argument("--network",action="store_true",help="Run the two-seat rollback across the jump")
    cli.add_argument("--reuse",action="store_true")
    args=cli.parse_args()
    root=args.folder.resolve()
    actors=None
    for name in ("fleet","bare"):
        folder=root/name
        if not args.reuse:
            p,report,actors=launch(folder,actors)
            record(p,report)
            if name=="fleet" and args.network:
                script=(HERE/"fleet-late.psy").read_text()
                setup=p.call("script.run",source=script,input=dict(build=p.build,pauseAtRamp=True),
                             requestKey="correction")
                settled=p.call("script.run",source=script,input=dict(ramp=setup["result"]),
                               requestKey="correction-settle")
                net=settled["result"]
                guestbuild.write(folder/"correction-cost.json",[setup["usage"],settled["usage"]])
                guestbuild.write(folder/"network.json",net)
                print("Corrections",net["corrections"],"landing",net["events"][-1])
        if not args.record_only:
            inspect(folder)
        if args.browser:
            subprocess.run([SDK/"scripts/with-env","node",HERE/"fleet-browser.mjs",folder],
                           cwd=folder,check=True,timeout=240)
