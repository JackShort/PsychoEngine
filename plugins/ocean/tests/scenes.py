"""Build playable package examples using the SDK's public agent interfaces."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parent))
from build import guestbuild as gb, ROOT, PERMISSIONS
from tidewatch import SOURCE, CONTROL


def passage():
    text = (ROOT/"examples/passage.psy").read_text()
    model = (SOURCE/"tidewatch.psy").read_text()
    assert gb.sha(model.encode()) == CONTROL["tidewatch.psy"]
    geometry = model[model.index("const oak="):model.index("for(let i=0;i<8;i++)")]
    return text.replace("// INCLUDE_PACKET",geometry)


def compose(p, scene):
    library = (p.binary.parent/"examples/programs/lib/scene.psy").read_text()
    source = passage() if scene=="passage" else (ROOT/"examples"/(scene+".psy")).read_text()
    code = (ROOT/"examples"/(scene+".game.psy")).read_text()
    receipt = p.call("plugin.package.inspect",path=str(ROOT))["release"]
    assert set(receipt["permissions"]) == PERMISSIONS
    inputs = dict(gameplay=code, data=dict(id="ocean",version=receipt["version"],
        path=str(ROOT),sha256=receipt["sha256"],allow={"ocean":sorted(PERMISSIONS)}))
    result = p.call("script.run",source=library+"\n"+source,input=inputs,
                    requestKey="example/"+scene)["result"]
    return result["revision"]
def native(p, scene, commands, milestones, name):
    run=p.call("run.start",build=p.build,requestKey=name+"/run")["run"]
    for command in commands:
        p.call("run.input",run=run,command=command,expectedTick=0,requestKey=name+"/"+command["id"])
    rows=[]
    tick=0
    for t in milestones:
        status=p.call("run.step",run=run,expectedTick=tick,ticks=t-tick,requestKey=name+"/t"+str(t))
        assert status["tick"]==t, status.get("failure")
        play=p.call("play.inspect",run=run)
        sample=dict(tick=t,state=play["state"],digest=status["digest"])
        if scene=="passage":
            actor=next(row for row in p.call("play.actors",run=run)["rows"] if row["id"]=="packet")
            sample.update({k:actor[k] for k in ["translation","rotation","velocity","angularVelocity"]})
        rows.append(sample)
        tick=t
    p.call("run.stop",run=run,expectedTick=tick,requestKey=name+"/stop")
    return rows


def input_path(scene):
    if scene=="passage":
        frames=[(86,{"view":1}), (88,{}), (120,{"sail":1,"port":1}),
                (188,{"view":1,"sail":1,"port":1}), (190,{"sail":1,"port":1}),
                (248,{"sail":1,"squall":1}), (250,{"sail":1}), (308,{}),
                (332,{"view":1}), (334,{})]
        marks=[30,78,108,155,188,218,246,288,325,360]
    else:
        frames=[(36,{"impact":1}), (38,{}), (150,{"view":1}),(152,{}),
                (196,{"tide":1}), (198,{}), (240,{"view":1}), (242,{}),
                (272,{"weather":1}), (274,{}), (314,{"view":1}),(316,{}),
                (322,{"impact":1}), (324,{})]
        marks=[30,40,85,136,181,225,260,301,330,355]
    path=[dict(id="input"+str(t),tick=t,action="input",input=k) for t,k in frames]
    return path,marks
def author(folder, scene, browser):
    import shutil
    out=folder/scene
    out.mkdir()
    with gb.sandbox() as p:
        revision=compose(p,scene)
        dist=p.export(revision)
        route="helm" if scene=="passage" else "rising"
        checks={}
        for runner in (["native","browser"] if browser else ["native"]):
            row=p.call("route.play",route=route,build=p.build,runner=runner,
                       requestKey="play/"+runner)
            assert row["verdict"]=="pass", str(row)[:1200]
            checks[runner]=row.get("checks")
            print(scene,"route",runner,row["verdict"],flush=True)
        path,marks=input_path(scene)
        script=native(p,scene,path,marks,"route")
        assert script[-1]["state"]["view"]==3
        result=dict(commands=path,checkpoints=script,revision=revision,build=p.build,routes=checks,
                    lock=p.call("plugin.package.list")["lock"]["ocean"])
        if scene=="passage":
            free=native(p,scene,[],marks,"drift")
            for full,idle in zip(script,free):
                if idle["tick"]<=108:
                    assert full["translation"]==idle["translation"] and full["rotation"]==idle["rotation"]
            import math
            assert math.dist(script[-1]["translation"],free[-1]["translation"])>3
            assert abs(script[-1]["state"]["heading"]-free[-1]["state"]["heading"])>.1
            assert min(x["translation"][1] for x in free)<-.5
            assert max(x["translation"][1] for x in free)>.5
            assert free[-1]["state"]["wind"]!=script[-1]["state"]["wind"]
            result["noInput"]=free
            print("helmed",script[-1]["translation"],"drift",free[-1]["translation"],flush=True)
        else:
            assert script[-1]["state"]["impactCount"]==2
            assert script[-1]["state"]["gale"] and script[-1]["state"]["tide"]
        gb.write(out/"route.json",result)
        shutil.copytree(dist,out/"web")
        if browser:
            subprocess.run(["node",HERE/"scenes.mjs",out],
                           env={**os.environ,"ENGINE_HOME":str(p.binary.parent)},check=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--scene",choices=["passage","shore","both"],default="both")
    parser.add_argument("--browser",action="store_true")
    args=parser.parse_args()
    out=args.output.resolve()
    out.mkdir(exist_ok=True,parents=True)
    for name in (["passage","shore"] if args.scene=="both" else [args.scene]):
        author(out,name,args.browser)
