"""Measure reservations for mixed guest deployments using the installed package."""
from common import *
import math


def envelope(rows):
    xs=sorted(rows)
    return dict(p50=xs[(len(xs)-1)//2],p95=xs[math.ceil(.95*len(xs))-1],peak=xs[-1])


def exercise(p,n,volume=False,controller=False):
    start=8. if volume else .9
    pitch=.88
    bodies=[actor(i+1,[(i%4-1.5)*pitch,start+(.28 if volume and i%2 else 0.),-4.-i//4*pitch],
        radius=.22 if volume else .27,kind="kinematic" if controller else "dynamic",half=.63 if controller else 0.)
        for i in range(n)]
    if controller:
        for b in bodies:b["body"].update(terrain=True)
    if volume:
        bodies.append(dict(id="glider",at=[-2,8.1,0],body=dict(kind="dynamic",terrain=False,
            gravityScale=0,velocity=[1.24,0,0],mass=120,friction=0,shape=dict(type="sphere",radius=.54)),
            components=dict(Obstacle=dict(margin=.32))))
    calls=[request(1,"configure",group=1,volume=volume,limits=[3.8 if volume else 2.4,8,6,.15],
        bounds=[7,9.4] if volume else [-1,1],weights=[.95,.54,.36,1.3] if volume else [.4,0,0,.84],
        radii=[.28,2.9,1.2,1],style=3 if volume else 2),
        request(1,"formation",group=1,shape=1,columns=4,spacing=[pitch,pitch]),
        request(1,"move",group=1,destination=[0,start+(.43 if volume else 0.),7])]
    for t in range(18,181,18):
        calls.extend([request(t,"inspect",group=1),request(t,"trace",id=1),request(t,"page",first=1)])
    r=run(p,180,calls,bodies,terrain={"form":"flat","water":"dry"})
    assert all(v['accepted'] for v in results(r)[:3])
    first=r["entities"]["m001"]["body"]["translation"]
    assert first[2]>-2,first
    meters={}
    for c,m in zip(calls,r["methods"]):
        meters.setdefault(c["method"],[]).append(m["cost"]["fuel"])
    return dict(members=n,volume=volume,controller=controller,digest=r["stateDigest"],final=first,
        pre=envelope(h["prePhysics"]["fuel"] for h in r["hooks"]),
        post=envelope(h["postPhysics"]["fuel"] for h in r["hooks"]),
        methods={k:max(v) for k,v in meters.items()})


def verify(p):
    return [exercise(p,n,vol,ctl) for n in (6,8,12)
            for vol,ctl in [(False,False),(True,False),(False,True)]]


def compare(n=8,volume=True,controller=False):
    """Change only project limits. Verify overrun atomicity and immutable pins."""
    from importlib.util import module_from_spec,spec_from_file_location
    from build import PERMISSIONS
    spec=spec_from_file_location("local_budgets",ROOT/"examples/reservations.py")
    tool=module_from_spec(spec)
    spec.loader.exec_module(tool)
    with gb.sandbox() as p:
        budget=tool.budget(birds=n if volume else 0,walkers=0 if volume or controller else n,
                           controllers=n if controller else 0)
        args=dict(base=p.base,path=str(ROOT),allow={"crowds":sorted(PERMISSIONS)},
                  budgets={"crowds":budget})
        p.call("plugin.package.install",dryRun=True,**args)
        head=p.call("plugin.package.install",requestKey="local",**args)["revision"]
        pinned=p.call("plugin.package.list")["lock"]["crowds"]
        reservations=p.call("plugin.inspect")["reservations"]
        assert reservations["systemFuelPerTick"]==sum(budget["systemFuel"].values())
        assert reservations["guests"]["crowds"]["project"]==budget
        actual=exercise(p,n,volume,controller)
        tests=p.call("plugin.package.test",id="crowds",examples=True)
        assert tests["tests"][0]["passed"]==7 and tests["examples"]["passed"]==1
        assert actual["pre"]["peak"]<=budget["systemFuel"]["prePhysics"]
        assert actual["post"]["peak"]<=budget["systemFuel"]["postPhysics"]
        assert all(cost<=budget["methodFuel"][k] for k,cost in actual["methods"].items())
        p.call("plugin.budget",id="crowds",base=head,requestKey="over",
               budget=dict(systemFuel=dict(prePhysics=4_000_001)),reject="must fit")
        assert p.call("session.attach")["revision"]==head
        bad=p.call("plugin.budget",id="crowds",base=head,requestKey="low",
                   budget=dict(systemFuel=dict(postPhysics=1)))["revision"]
        play=p.call("run.start",revision=bad,requestKey="bad")["run"]
        before=p.call("play.inspect",run=play)
        fail=p.call("run.step",run=play,expectedTick=0,ticks=1,requestKey="overrun")
        assert fail["tick"]==0 and "fuel" in fail["failure"]["message"].lower(),fail
        after=p.call("play.inspect",run=play)
        assert before["digest"]==after["digest"] and before["extensions"]==after["extensions"]
        source=(ROOT/"examples/budget.psy").read_text()
        def change(key,value,apply):
            request=dict(crowds=value,apply=apply)
            return p.call("script.run",source=source,input=request,requestKey=key)["result"]
        assert change("preview",{},False)["revision"]==bad
        cleared=change("defaults",{},True)["current"]
        assert cleared["effective"]==cleared["declared"]
        tailored=change("tailor",budget,True)
        assert tailored["current"]==reservations["guests"]["crowds"]
        assert p.call("plugin.package.list")["lock"]["crowds"]==pinned
        return dict(profile=budget,actual=actual,lock=pinned,failure=fail["failure"]["message"])


if __name__=="__main__":
    with project() as p:rows=verify(p)
    trials=[compare(n,volume,controller) for n,volume,controller in
            [(6,False,False),(8,True,False),(12,True,False),(8,False,True)]]
    for item in trials:
        local=item["actual"]
        full=next(i for i in rows if all(i[k]==local[k] for k in ("volume","members","controller")))
        assert local["final"]==full["final"]
    print(json.dumps(dict(standard=rows,local=trials),indent=2))
