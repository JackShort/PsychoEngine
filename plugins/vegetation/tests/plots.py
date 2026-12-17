"""Headless verification of deterministic scheduling and data-driven plots."""
import argparse
from time import perf_counter
from statistics import median
from habitat import *
from build import PERMISSIONS
from authoring.workshop import LIB

RUNTIME=(ROOT/"runtime/fields.psy").read_text()
NAMES=["valley-oak","spruce","poppy","reed","fern","lumen"]
GUILDS=[1,2,3,4,3,1]


def profiles(ws):
    return ws.run("""
const {book,names,guilds}=ctx.input
return names.map((name,i)=>plantFields.traits(vegetation.species(book,name),i+1,101+i,guilds[i]))
""",dict(book=ws.book,names=NAMES,guilds=GUILDS),lib=LIB+"\n"+RUNTIME)


def call(tick,method,**args):
    return dict(tick=tick,method=method,args=args)


def case(definitions,count=128,spacing=3.8):
    entities=[dict(id=f"p{i:03}",at=[(i%16-8)*spacing,0,(i//16-4)*spacing],
       components=dict(Plot=dict(profile=i%6+1,stable=4500+i,patch=i%6 in (2,3,4),
                                initial=.73 if i>0 else .88))) for i in range(count)]
    calls=[call(1,"species",**spec) for spec in definitions]
    calls.extend([
        call(1,"calendar",day=145,days=0,interval=4),call(2,"progress"),
        call(2,"phenotype",plot="p002"),call(2,"plant",plot="p000"),
        call(3,"calendar",day=5,days=0,interval=4),call(5,"plant",plot="p000"),
        call(6,"calendar",day=121,days=7,interval=2),
        call(7,"airflow",enabled=True,mean=[3,0,1],gust=[2,0,-2],sourceTick=6,responseTicks=0),
        call(8,"flow"),call(9,"progress"),call(10,"remove",plot="p000",event=31),
        call(11,"remove",plot="p000",event=31),call(11,"phenotype",plot="p000"),
        call(11,"disturb",center=[0,0],radius=8,amount=1),call(12,"status"),
        call(13,"sow",center=[0,0],radius=8,amount=1,guild=1),
        call(14,"airflow",enabled=False,mean=[0,0,0],gust=[0,0,0],sourceTick=13,responseTicks=0),
        call(15,"flow"),call(16,"sow",center=[0,0],radius=8,amount=1,guild=3),
        call(31,"status"),call(32,"progress"),call(32,"phenotype",plot="p000")])
    return dict(seed=73,ticks=32,terrain=dict(form="flat",water="dry",elevation=0),entities=entities,calls=calls)


def run(folder):
    folder.mkdir(parents=True)
    p=guestbuild.Project(folder,"beds")
    ws=Workshop(p,folder)
    profiles_data=profiles(ws)
    try:
        p.call("plugin.package.install",base=ws.base,path=str(ROOT),allow={"vegetation":[]},requestKey="deny")
        raise AssertionError("Missing grants accepted")
    except RuntimeError as err:
        denial=str(err)
        assert "permission" in denial or "grant" in denial
    assert ws.base==p.call("session.attach")["revision"]
    environment=ws.run("""
const a=plantFields.air(null,[7,0,0]),sample={active:true,sourceTick:4,wind:[0,0,-14]}
const flow=plantFields.air(sample)
const air=plantFields.wind(a,0,3)
const dry=plantFields.wind(a,0,3,{depth:0,height:1,current:[0,14]})
const half=plantFields.wind(a,0,3,{depth:.5,height:1,current:[0,14]})
const wet=plantFields.wind(a,0,3,{depth:1,height:1,current:[0,14]})
const moving={from:[0,-1],to:[0,1],radius:1,strength:1}
const release=plantFields.sweep([0,0],Array(9).fill(moving),null,4)
const held=plantFields.sweep([0,0],[],release.last,25)
const rest=plantFields.sweep([0,0],[],release.last,46)
return {a,flow,air,dry,half,wet,release,held,rest}
""",{},lib=RUNTIME)
    assert environment["air"]==environment["dry"]
    assert environment["flow"]==dict(velocity=[0,0,-14],sourceTick=4,source="field")
    for k,x,z in [("dry",.75,.5),("half",.625,.75),("wet",.5,1)]:
        layers=environment[k]["layers"]
        assert layers[1]["seconds"]==x and layers[2]["seconds"]==z
    assert environment["release"]["clipped"] and environment["release"]["bend"]==[0,1]
    assert environment["held"]["bend"]==[0,.5] and environment["rest"]["bend"]==[0,0]
    save(folder/"current.json",environment)
    current=p.call("plugin.package.install",base=ws.base,path=str(ROOT),
        allow={"vegetation":sorted(PERMISSIONS)},requestKey="install")
    types=p.call("plugin.inspect",id="vegetation",sdk="typescript")
    save(folder/"types.json",types)
    expected=types["host"]["simulation"]["files"]["extensions.d.ts"]
    assert expected==(ROOT/"api/extensions.d.ts").read_text()
    assert current["revision"]!=ws.base
    reports=[]
    for d in (18,3.8,.1):
        c=case(profiles_data,spacing=d)
        start=perf_counter()
        a=p.call("plugin.run",id="vegetation",case=c)["report"]
        b=p.call("plugin.run",id="vegetation",case=c)["report"]
        elapsed=1000*(perf_counter()-start)/2
        assert a["stateDigest"]==b["stateDigest"] and a["methods"]==b["methods"]
        results={(req["tick"],req["method"]):row["result"] for req,row in zip(c["calls"],a["methods"])}
        assert all(m["result"]["accepted"] for m in a["methods"][:6])
        assert results[2,"progress"]["profiles"]==6
        assert results[2,"progress"]["paused"]
        assert results[2,"phenotype"]["species"]==103 and results[2,"phenotype"]["flowering"]>0
        summer,winter=results[2,"plant"],results[5,"plant"]
        assert summer["age"]==winter["age"] and summer["size"]==winter["size"]
        assert winter["leaves"]==0 and summer["leaves"]>.7
        assert results[8,"flow"]["wind"]==[5,0,-1]
        assert results[15,"flow"]["wind"]==[0,0,0]
        assert results[9,"progress"]["elapsedDays"]==7
        assert results[10,"remove"]==results[11,"remove"]
        assert results[10,"remove"]["effectiveTick"]==10
        assert results[11,"phenotype"]["removed"] and results[32,"phenotype"]["removed"]
        assert results[32,"progress"]["removed"]==1
        assert results[32,"phenotype"]["stable"]==4500
        fuel=[x["postPhysics"]["fuel"] for x in a["hooks"]]
        assert max(fuel)<=1500000
        assert all(x["cost"]["fuel"]<=x["cost"]["fuelLimit"] for x in a["methods"])
        if d<1:assert results[32,"progress"]["deferred"]>0
        if d==3.8:
            assert results[11,"disturb"]["affected"] and results[31,"status"]["recruits"]>0
            save(folder/"plots-case.json",c)
            save(folder/"plots-report.json",a)
        print("128 plots",d,"m",max(fuel),"peak",results[31,"status"]["recruits"],"recruits",flush=True)
        reports.append(dict(spacing=d,digest=a["stateDigest"],peakFuel=max(fuel),medianFuel=median(fuel),
                   visits=results[32,"progress"]["visits"],deferred=results[32,"progress"]["deferred"],
                   nativeCommandMs=elapsed,methodFuel=[dict(method=req["method"],**row["cost"]) for req,row in zip(c["calls"],a["methods"])]))
    for err,c in [(21,case(profiles_data,129)),(23,case([])),(24,case(profiles_data))]:
        if err==24:c["entities"][1]["components"]["Plot"]["stable"]=4500
        p.call("plugin.run",id="vegetation",case=c,reject=f"status {err}")
    sample=p.call("script.run",source=(ROOT/"examples/use.psy").read_text(),requestKey="compatibility")
    save(folder/"results.json",dict(rows=reports,denied=denial[:240],compatible=sample["result"],profiles=profiles_data))
    print("Plot limits and guest compatibility passed")


if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("out",type=Path)
    run(ap.parse_args().out.resolve())
