"""Play both weather stations from the core field alone, including a clean uninstall."""
from pathlib import Path
import argparse
import json
import math
import subprocess

from station import Project, PRESETS, game, read, write, observe, stage, upgrade
from station import BUTTONS, TICKS, interface, install
from watch import game as with_controls


def select(p, revision, data, active, baseline, key):
    src=with_controls(game(data,active),baseline=baseline)
    return p.call("scene.patch",base=revision,requestKey=key,
                  ops=[dict(op="script.set",id="game",source=src)])["revision"]


def run(p,revision,tag,place,rate):
    take,rows=observe(p,revision,tag,TICKS,BUTTONS)
    opening,departure,gauge,measured,again,home,flight=[r["state"] for r in rows]
    channel="snow" if place=="mountain" else "rain"
    assert not any(s["state"]["active"] for s in rows)
    assert departure["walk"]["local"]["sheltered"] and gauge["walk"]["site"]=="open"
    assert not gauge["walk"]["reading"]
    assert measured["walk"]["reading"]==again["walk"]["reading"]==home["walk"]["reading"]
    point=home["walk"]["reading"]
    cover=home["walk"]["indoors"]
    assert point["source"]=="core" and not point["sheltered"] and cover["sheltered"]
    assert point["tick"]==537 and abs(point[channel]-rate)<.0001 and not cover[channel]
    assert abs(measured["reading"][channel]-rate)<.0001 and measured["reading"]["windAvailable"] is False
    assert point["scalarWind"]==measured["reading"]["wind"] and math.isfinite(point["scalarWind"])
    assert not point["windAvailable"] and not point["hailAvailable"] and not point["surfacesAvailable"]
    assert all(point[k] is None for k in ("wind","hail","wetness","snowCover"))
    assert home["walk"]["submitted"]==1 and home["walk"]["delivered"]
    assert not flight["walk"] and flight["dimmed"] and flight["flight"]
    recording=p.call("run.recording",run=take)["recording"]
    for old,new in [(940,538),(538,940)]:
        replay=p.call("run.seek",run=take,expectedTick=old,tick=new,requestKey=tag+"/seek/"+str(new))
        assert replay["digest"]==next(r["digest"] for r in rows if r["tick"]==new)
    return dict(revision=revision,buttons=BUTTONS,rows=rows,recording=recording)


def author(folder, place, rate, cycle=False, export=True):
    if not 0<=rate<=1:
        raise ValueError("Core precipitation must be a fraction from 0 to 1")
    folder.mkdir(parents=True)
    p=Project(folder)
    data=read(PRESETS/(place+".json"))
    channel="snow" if place=="mountain" else "rain"
    baseline={channel:rate,"durationTicks":60} if rate else None
    base=upgrade(p,stage(p,data),data,game(data,False),baseline=baseline)
    assert not p.call("plugin.inspect")["providers"]
    before=run(p,base,"baseline",place,rate)
    current=base
    result=before
    if cycle:
        active=select(p,install(p,base),data,True,baseline,"arm")
        assert p.call("plugin.inspect")["providers"]["atmosphere.field"]["owner"]=="atmosphere"
        lock=p.call("project.inspect")["game"]["packageLock"]["atmosphere"]
        # The package must actually publish before it can be withdrawn.
        _,rows=observe(p,active,"field",[2,602])
        assert rows[-1]["state"]["active"] and rows[-1]["state"]["provider"]["regions"]
        release=select(p,active,data,False,baseline,"unhook")
        current=p.call("plugin.package.remove",id="atmosphere",base=release,requestKey="detach")["revision"]
        assert not p.call("plugin.inspect")["providers"]
        assert not p.call("project.inspect")["game"].get("packageLock")
        result=run(p,current,"restored",place,rate)
        assert result["rows"]==before["rows"]
        write(folder/"cycle.json",dict(baseline=before,provider=rows,active=active,removed=current,lock=lock))
    ui=interface(p)
    if export:
        target=p.export(current,"station")
        check=json.loads(subprocess.check_output([p.binary,"verify",target],env=p.env))
        assert check["build"]==p.build
        write(folder/"station.json",dict(mode="core",build=p.build,place=place,root=str(target),revision=current,
                                         verified=check,ui=ui,rate=rate,cycle=cycle))
    write(folder/"route.json",result)
    print(place,"core",rate,"cycle",cycle,current,flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--place",choices=["harbour","mountain"],default="harbour")
    parser.add_argument("--rate",type=float,default=0,help="Ramp the core rain or snow to this fraction in 60 ticks")
    parser.add_argument("--cycle",action="store_true",help="Install, play, remove and compare with the clean take")
    parser.add_argument("--native-only",action="store_true")
    options=parser.parse_args()
    author(options.folder.resolve(),options.place,options.rate,options.cycle,not options.native_only)
