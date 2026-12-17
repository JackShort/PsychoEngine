"""Pair old/new native physics spans for legacy sphere, box and capsule scenes."""
import hashlib
import json
import math
import random
import statistics
import tempfile
from argparse import ArgumentParser, Namespace
from contextlib import ExitStack
from pathlib import Path
from engine_fixture import Project, ROOT

shapes = {"sphere":dict(radius=.24),"box":dict(halfExtents=[.24,.24,.24]),
          "capsule":dict(radius=.24,halfHeight=.18)}


def project(stack,engine,kind):
    temp=stack.enter_context(tempfile.TemporaryDirectory(prefix="geometry-profile-"))
    p=Project(Namespace(engine=engine,client=None,trace=engine),Path(temp))
    rev=p.call("session.attach")["revision"]
    ops=[dict(op="terrain.configure",value=dict(form="void",water="dry")),
         dict(op="create",id="ground",at=[0,-.25,0],components=dict(
             Body=dict(kind="static",terrain=False,shape=dict(type="box",halfExtents=[40,.25,40]))))]
    rng=random.Random(41317)
    mixed=kind=="mixed"
    for index in range(48):
        x,z=index%8,index//8
        selected=tuple(shapes)[index%3] if mixed else kind
        body=dict(shape=dict(type=selected,**shapes[selected]),kind="dynamic",terrain=False,
                  canSleep=False,velocity=[.04 if x%2 else -.04,0,.025],
                  ccd=index%8==0,restitution=.12)
        position=[x-4,.7+.02*(index%4),z-3]
        components=dict(Body=body)
        if mixed:
            # This second route checks exact native trajectory equality.
            # Three layers of spinning bodies fall onto one another.
            position=[(x-3.5)*.72,1.+(z//2)*1.3,(z%2-.5)*.9]
            angle=rng.uniform(-1.5,1.5)
            components["Transform"]=dict(rotation=[0,0,math.sin(angle),math.cos(angle)])
            body.update(velocity=[rng.uniform(-.45,.45) for _ in range(3)],
                        angularVelocity=[rng.uniform(-2.,2.) for _ in range(3)],
                        centerOfMass=[rng.uniform(-.03,.03) for _ in range(3)])
        ops.append(dict(op="create",id=f"body{index:02}",at=position,components=components))
    rev=p.call("scene.patch",base=rev,ops=ops,requestKey="scene")["revision"]
    run=p.call("run.start",revision=rev,requestKey="start")["run"]
    ticks=[1,12,24,32,64,96,128] if mixed else [128]
    marks={}
    start=0
    for tick in ticks:
        step=p.call("run.step",run=run,expectedTick=start,ticks=tick-start,requestKey="step"+str(tick))
        assert step["tick"]==tick and not step.get("error"),step
        marks[tick]=step["digest"]
        start=tick
    inspected=p.call("play.inspect",run=run)
    count=len(inspected["contacts"])
    assert count>=(8 if mixed else 40),count
    return p,run,marks if mixed else marks[128]


def compare(kind,engines,pairs):
    with ExitStack() as stack:
        cases=[project(stack,e,kind) for e in engines]
        assert cases[0][2]==cases[1][2],(kind,cases[0][2],cases[1][2])
        if kind=="mixed":
            return cases[0][2]
        samples=[[],[]]
        for i in range(pairs):
            for ix in ([0,1] if i%2==0 else [1,0]):
                p,run,digest=cases[ix]
                row=p.call("run.profile",run=run,center=80,radius=47)
                assert row["digest"]==digest
                m=row["metrics"]["cpu.physics"]
                assert m["count"]==95 and m["unit"]=="ms"
                samples[ix].append(dict(p50=m["p50"],p95=m["p95"]))
    def relative(name):
        return statistics.median((b[name]/a[name]-1.)*100 for a,b in zip(*samples))
    return dict(digest=cases[0][2],pairedDeltaPercent=dict(p50=relative("p50"),p95=relative("p95")),
                medianP50=[statistics.median(r["p50"] for r in rows) for rows in samples],
                medianP95=[statistics.median(r["p95"] for r in rows) for rows in samples],
                milliseconds=samples)


if __name__=="__main__":
    opts=ArgumentParser()
    opts.add_argument("--baseline",type=Path,required=True)
    opts.add_argument("--engine",type=Path,default=ROOT/"target/release/engine")
    opts.add_argument("--pairs",type=int,default=6)
    opts.add_argument("--mixed",action="store_true",help="Also compare a seeded dynamic pile at seven ticks")
    args=opts.parse_args()
    assert 1<=args.pairs<=50
    engines=[args.baseline,args.engine]
    print(json.dumps(dict(host=[hashlib.sha256(p.read_bytes()).hexdigest() for p in engines],
                          ticks=[33,127],bodies=48,pairs=args.pairs,
                          mixedCheckpoints=compare("mixed",engines,args.pairs) if args.mixed else None,
                          shapes={kind:compare(kind,engines,args.pairs) for kind in shapes}),indent=2))

