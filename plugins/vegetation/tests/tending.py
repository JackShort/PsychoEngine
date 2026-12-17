"""An optional field task in the same grove. The original fixture stays pinned."""
import argparse
from pathlib import Path
import subprocess
import json
from grove import assemble, enable, guestbuild, RUNTIME
from examples.care import upgrade

BUTTONS=[(18,"season"),(38,"season"),(58,"season"),(78,"gap"),(98,"grow"),
         (155,"wind"),(172,"foot"),(435,"wheel"),(614,"coating"),(635,"coating"),(670,"harvest")]
TICKS=[12,72,92,140,163,274,414,494,597,621,644,693]


def interface(p):
    actions=["gap","grow","season","wind","camera","coating","harvest","foot","wheel"]
    results=[]
    for size in ([390,742],[1120,630]):
        args=dict(viewport=dict(size=size),model=dict(phase="playing"),
                  inputs=[dict(type="activate",node=k) for k in actions])
        r=p.call("ui.test",**args)
        assert r==p.call("ui.test",**args)
        rows=[x for x in r["ui"]["rows"] if x.get("id") in actions]
        assert len(rows)==len(actions) and all(x.get("hitPoint") for x in rows)
        assert [x["name"] for x in r["commands"]]==actions
        assert not r["draw"]["dropCount"]
        results.append(dict(size=size,buttons=rows,events=r["commands"],digest=r["ui"]["digest"]))
    return results


def route(p,revision,folder):
    run=p.call("run.start",revision=revision,seat=0,requestKey="ranger/start")["run"]
    for tick,key in BUTTONS:
        for delta,values in [(0,{key:1}),(1,{})]:
            name="field"+str(tick+delta)
            p.call("run.input",run=run,expectedTick=0,command=dict(action="input",id=name,
                   tick=tick+delta,input=values),requestKey="tend/"+name)
    rows=[]
    previous=0
    states={}
    for t in TICKS:
        step=p.call("run.step",run=run,ticks=t-previous,expectedTick=previous,requestKey="run/"+str(t))
        assert step["tick"]==t,step.get("failure")
        s=p.call("play.inspect",run=run)["state"]
        rows.append(dict(tick=t,state=s,digest=step["digest"]))
        states[t]=s
        previous=t
        print(t,s["living"],s.get("care"),s.get("maxBend",0),flush=True)
    assert states[92]["living"]<states[72]["living"]
    assert states[140]["care"]["complete"] and not states[140]["growing"]
    for motion,rest in ((274,414),(494,597)):
        assert states[motion]["maxBend"]>.1 and states[rest]["maxBend"]==0
        assert states[motion]["distant"]==[0,0]
    assert states[621]["coating"]==1 and states[644]["coating"]==2
    assert states[693]["retired"] and states[693]["replacement"] and not states[693]["oldCollider"]
    take=p.call("run.recording",run=run)["recording"]
    for old,new in [(693,274),(274,693)]:
        repeat=p.call("run.seek",run=run,expectedTick=old,tick=new,requestKey="again/"+str(new))
        assert repeat["digest"]==next(x["digest"] for x in rows if x["tick"]==new)
    guestbuild.write(folder/"route.json",dict(buttons=BUTTONS,rows=rows,recording=take))


def author(folder):
    folder.mkdir(parents=True)
    p=guestbuild.Project(folder,"tending")
    scene=assemble(p)
    control=enable(p,scene)
    revision=upgrade(p,control,json.loads((folder/"models.json").read_text())["profiles"],RUNTIME)
    ui=interface(p)
    dist=p.export(revision,"active")
    verify=json.loads(subprocess.check_output([p.binary,"verify",dist],env=p.env))
    assert verify["build"]==p.build
    guestbuild.write(folder/"station.json",dict(build=p.build,session=p.session,place="grove",root=str(dist),
                     revision=revision,control=control,verified=verify,ui=ui))
    print("tending",p.build,flush=True)
    route(p,revision,folder)


if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("folder",type=Path)
    author(ap.parse_args().folder.resolve())
