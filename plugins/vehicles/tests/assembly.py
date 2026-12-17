"""Compile, reload and bind editable recipes through public Psychoscript."""
from pathlib import Path
from copy import deepcopy
import json
import sys
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from build import ROOT,guestbuild,install

R=ROOT/"recipes"


def catalog():
    data={p.stem:json.loads(p.read_text()) for p in sorted(R.glob("*.json"))}
    return data.pop("schema"),data


def resolve(p,recipe,key="resolve",action="resolve",**args):
    schema,presets=catalog()
    src=(R/"author.psy").read_text()+"\n"+(R/"resolve.psy").read_text()
    return p.call("script.run",source=src,input=dict(schema=schema,presets=presets,recipe=recipe,
                  action=action,**args),requestKey=key)["result"]


def run():
    report={}
    with guestbuild.sandbox() as p:
        install(p)
        for name in catalog()[1]:
            v=resolve(p,dict(preset=name),name)
            assert v["ok"],v
            again=resolve(p,v["recipe"],name+"again")
            for k in ("revision","components","actor","body","mounts"):
                assert v[k]==again[k],(name,k)
            entity=dict(id=v["recipe"]["body"],at=[0,2,0],body=v["body"],components=v["components"])
            result=p.call("plugin.run",id="vehicles",
                    case=dict(ticks=2,entities=[entity],terrain={"form":"flat","water":"dry"}))
            assert result["report"]["tick"]==2
            report[name]=dict(revision=v["revision"],fuel=result["report"]["fuel"],
                              wheels=v["preview"]["wheels"],parts=v["preview"]["parts"])
        plan=resolve(p,{},"plan",action="plan",entries=[dict(Vehicle={"count":9})]*16)
        assert not plan["ok"] and plan["errors"][0]["path"]=="capacity.casts"
        assert plan["errors"][0]["requested"]==144 and plan["errors"][0]["available"]==128
        report["capacity"]=plan["errors"]
        for i,(patch,path) in enumerate([
           (dict(gear=7),"parts.gearbox.gear"),(dict(reverse=-2),"parts.gearbox.reverse"),
           (dict(shiftTicks=.5),"parts.gearbox.shiftTicks")]):
            invalid=resolve(p,dict(preset="sports-car",parts={"gearbox":patch}),"gears"+str(i))
            assert invalid["errors"][0]["path"]==path,invalid
        missing=resolve(p,dict(preset="coupe",required=["vehicle.tires","other.unknown"]),"missing")
        assert missing["errors"][0]["path"]=="required.1"
        src=dict(preset="sports-car")
        a=resolve(p,src,"original")
        b=resolve(p,dict(**src,parts={"gearbox":{"finalDrive":3.73}}),"ratio")
        assert b["provenance"]["parts.gearbox.finalDrive"]=="project"
        expected=deepcopy(a["components"])
        expected["Drive"]["finalDrive"]=3.73
        assert expected==b["components"] and a["revision"]!=b["revision"]
        gears=resolve(p,dict(**src,parts={"gearbox":{"ratios":[3,1.5]}}),"short")
        assert gears["components"]["Drive"]["gearCount"]==2
        assert gears["components"]["Drive"]["ratios"]==[3,1.5]+[1]*6
        tug=resolve(p,dict(body="tug",mass=1000,gravityScale=0,parts={
             "left":dict(type="thruster",at=[-1,0,2]),"right":dict(type="thruster",at=[1,0,2])}),"direct")
        assert tug["ok"] and tug["preview"]["wheels"]==0 and tug["preview"]["parts"]==2
        commit=resolve(p,src,"create",action="bind",expected=a["revision"],at=[0,.63,0])
        assert commit["ok"],commit
        run=p.call("run.start",revision=commit["project"],seat=0,requestKey="begin")["run"]
        p.call("run.step",run=run,expectedTick=0,ticks=7,requestKey="before")
        refused=[]
        for i,(part,path) in enumerate([
            ({"gearbox":{"parent":"noSuchMount"}},"parts.gearbox.parent"),
            ({"gearbox":{"outputs":["engine"]}},"parts.gearbox.outputs.0"),
            ({"gearbox":{"owner":2}},"parts.gearbox.owner"),
            ({"gearbox":{"ratios":[1,0,3]}},"parts.gearbox.ratios.1"),
            ({"engine":{"parent":"clutch"},"clutch":{"parent":"engine"}},"parts.engine.parent"),
            ({"frontLeft":{"id":5},"frontRight":{"id":5}},"parts.frontRight.id"),
            ({"frontLeft":{"visual":{"node":"absent"}}},"parts.frontLeft.visual.node"),
            ({"frontLeft":{"visual":{"id":"wheel","axis":[0,1,0]}}},"parts.frontLeft.visual.axis")
        ]):
            out=resolve(p,dict(**src,parts=part),"reject"+str(i),action="bind")
            assert not out["ok"] and out["errors"][0]["path"]==path,(path,out)
            assert p.call("session.attach")["revision"]==commit["project"]
            refused.append(out["errors"][0])
        # Sixteen existing roots, some using the engine defaults without
        # explicit counts. The binding helper checks the proposed seventeenth.
        rows=[dict(op="create",id="rig"+str(i),at=[i*6,3,30],components={
            "Body":{"mass":1400},"Extensions":{"vehicles":{"Vehicle":{}}}}) for i in range(15)]
        scene=p.call("scene.patch",base=commit["project"],ops=rows,requestKey="grid")
        denied=resolve(p,dict(preset="coupe",body="last"),"excess",action="bind")
        error=denied["errors"][0]
        assert error["path"]=="capacity.vehicles" and error["requested"]==17 and error["available"]==16,denied
        assert p.call("session.attach")["revision"]==scene["revision"]
        report["capacity"].append(error)
        later=p.call("run.step",run=run,expectedTick=7,ticks=7,requestKey="after")
        assert later["tick"]==14
        report.update(bound=commit["assembly"],unchangedRevision=True,rejections=refused)
    print(json.dumps(report,indent=2))


if __name__=="__main__":
    run()
