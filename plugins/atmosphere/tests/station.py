"""Author and verify a playable station alongside the original camera study."""
from pathlib import Path
import argparse
import json
import subprocess
from browser import Project, PRESETS, stage, source, install, read, game, write, observe
from watch import upgrade, ACTIONS

BUTTONS=[(320,"outbound"),(538,"read"),(540,"read"),(552,"inbound"),
         (852,"camera"),(885,"fly"),(921,"shade")]
TICKS=[2,329,537,538,541,816,940]


def interface(p):
    controls=[a["id"] for a in ACTIONS]+["camera","fly","shade"]
    out=[]
    for w,h in [(390,742),(1120,630)]:
        args=dict(viewport=dict(size=[w,h]),model=dict(phase="playing"),
                  inputs=[dict(type="activate",node=k) for k in controls])
        result=p.call("ui.test",**args)
        assert result == p.call("ui.test",**args)
        assert [row["name"] for row in result["commands"]]==controls
        assert not result["draw"]["dropCount"]
        rows=[x for x in result["ui"]["rows"] if x.get("id") in controls]
        assert len(rows)==len(controls) and all(x.get("hitPoint") for x in rows)
        out.append(dict(size=[w,h],buttons=rows,events=result["commands"],digest=result["ui"]["digest"]))
    return out


def demo(folder, place):
    folder.mkdir(parents=True)
    p=Project(folder)
    data=read(PRESETS/(place+".json"))
    clean=stage(p,data)
    active=source(p,install(p,clean),data,True)
    revision=upgrade(p,active,data,game(data,True))
    ui=interface(p)
    dist=p.export(revision,"station")
    check=json.loads(subprocess.check_output([p.binary,"verify",dist],env=p.env))
    assert check["build"]==p.build
    row=dict(build=p.build,session=p.session,root=str(dist),place=place,revision=revision,control=active,ui=ui)
    write(folder/"station.json",row)
    print(place,p.build,flush=True)
    run,rows=observe(p,revision,"passage",TICKS,BUTTONS)
    records=[r["state"].get("walk") for r in rows]
    _,depart,gauge,measure,again,home,observer=records
    assert depart["site"]=="walk" and depart["local"]["sheltered"]
    assert gauge["site"]=="open" and not gauge["local"]["sheltered"]
    assert not gauge["reading"] and measure["reading"]["tick"]==537
    assert again["submitted"]==home["submitted"]==1 and home["delivered"]
    assert abs(home["peak"]-(.9 if place=="harbour" else .88))<.0001
    cover=home["indoors"]
    assert cover["sheltered"] and max(cover["rain"],cover["snow"],cover["hail"])==0
    assert not observer and rows[-1]["state"]["dimmed"] and rows[-1]["state"]["flight"]
    recording=p.call("run.recording",run=run)["recording"]
    for old,new in [(940,538),(538,940)]:
        result=p.call("run.seek",run=run,tick=new,expectedTick=old,requestKey="seek/"+str(new))
        assert result["digest"]==next(r["digest"] for r in rows if r["tick"]==new)
    write(folder/"route.json",dict(buttons=BUTTONS,rows=rows,recording=recording,verified=check))
    if place=="harbour":
        early_buttons=[(3,"outbound"),(206,"read"),(402,"inbound")]
        early,samples=observe(p,revision,"early",[207,401,641],early_buttons)
        arm,caught,returned=[r["state"]["walk"] for r in samples]
        assert arm["armed"] and not arm["reading"] and arm["local"]["rain"]==0
        assert not caught["armed"] and caught["reading"]["rain"]>=.5
        assert returned["delivered"] and returned["submitted"]==1
        write(folder/"early.json",dict(buttons=early_buttons,rows=samples,
              recording=p.call("run.recording",run=early)["recording"]))
    print(place,"delivered",home["peak"],"tick",home["end"],flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("output",type=Path)
    parser.add_argument("--place",choices=("harbour","mountain"),default="harbour")
    args=parser.parse_args()
    demo(args.output.resolve(),args.place)
