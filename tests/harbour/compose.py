"""Nine independent releases, one public project. Requires project fuel budgets."""
from pathlib import Path
import sys
import json
import argparse
import runpy
import shutil

HERE=Path(__file__).resolve().parent
ROOT=HERE.parents[1]
PLUGINS=ROOT/"plugins"
sys.path[:0]=[str(ROOT/"tools"),str(PLUGINS/"destruction/author")]
import assemble
import guestbuild as gb
from recipe import prepare
from bind import binding

PROJECT=json.loads((HERE/"project.json").read_text())
ALL=tuple(PROJECT["packages"])
BUDGETS=PROJECT["budgets"]


def courier(p,rev):
    """Construct the skeletal fixture in this session, bind it to a local actor."""
    module=PLUGINS/"character-animation"
    job=runpy.run_path(str(module/"tests/fixture.py"))["character"]()
    p.rev=p.call("models.prepare",base=rev,requestKey="guide",**job)["revision"]
    data=json.loads((module/"profiles/guide.json").read_text())
    feed,_=runpy.run_path(str(module/"author/bind.py"))["bind"](
         p,job["id"],data,"guide",feed=True,stage="afterIK")
    info={"character-animation":dict(Rig=data["rig"],
               Posture=dict(rig="guide",plantMask=3),PoseInput=feed)}
    actor=dict(Driver={},Visual=dict(kind="model",asset=job["id"],clip="pause"),Extensions=info)
    op=dict(op="create",id="guide",at=[0.,4.17,2.25],components=actor)
    return p.call("scene.patch",base=p.rev,ops=[op],requestKey="guide-placement")["revision"]


def cloth():
    root=PLUGINS/"cloth"
    kit=runpy.run_path(str(root/"examples/yard/assets.py"))
    compact=runpy.run_path(str(root/"records.py"))["compact"]
    cooked=kit["prepare"](kit["sheet"](2,2,1.8,1.97),material=dict(preset="linen"),
             attachments=[dict(id="rail",group="rail")],
             fabric=dict(width=1.8,height=1.97,motif=2,kind=2,trim=[.91,.64,.21],
                         climate=[0,0,0],advection=0,terrain=False,wind=[1.35,0,3.8]),
             solver=dict(iterations=1,substeps=1))
    return compact(cooked["records"])


def propulsion():
    def fill(value,empty):
        return [value]+[empty]*11
    return dict(Vehicle=dict(count=0,aero=[0,0]),Parts=dict(
        count=1,kind=fill(4,0),mounts=fill([0,-.4,2.15],[0]*3),
        up=[[0,1,0]]*12,tuning=fill([7300,0,.45,0],[0]*4),
        extra=fill([14,2200,.23,2.5],[0]*4)))


def sluice():
    asset,_=prepare(dict(id="divider",material="metal",anchors=[dict(group="divider")],
                         source=dict(kind="box",size=[.22,2.,2.])))
    cfg=binding(asset,target="gate",rest=[0,1.,0],body=dict(terrain=False,gravityScale=4.))
    for slot in cfg["actors"].values():
        # World-space motion and queries start after the authored terrain offset.
        x,y,z=slot["at"]
        slot["at"]=[x,y+3.,z]
        slot["visual"]=dict(kind="box",size=[.22,2.,2.],color="#867368",bevel=.012)
    return dict(target="gate",actors=cfg["actors"],records=cfg["records"]),cfg["controller"]


def stage(p,names=ALL,limits=None):
    """Only install through the release manager, after reviewing exact hashes."""
    selected=set(names)
    if ("destruction" in selected)!=("fluids" in selected):
        raise ValueError("This fixture tests the linked gate and receiver together")
    gate,ctl=sluice()
    game="const gateConfig="+json.dumps(ctl,separators=(",",":"))+"\n"
    game+=(PLUGINS/"destruction/author/runtime.psy").read_text()
    game+=(PLUGINS/"fluids/examples/gate.psy").read_text()
    game+=(HERE/"harbour.game.psy").read_text()
    data=dict(rig=cloth(),propulsion=propulsion(),gate=gate)
    source=(PLUGINS/"destruction/author/create.psy").read_text()+(HERE/"harbour.psy").read_text()
    caps={id:budget for id,budget in (BUDGETS if limits is None else limits).items() if id in selected}
    rev=assemble.script(p,names,source,game,data,budgets=caps)
    if "character-animation" in selected:
        rev=courier(p,rev)
    return rev
PROBES=[1,2,3,12,18,19,20,24,36,42,48,54,55,56,62,72,82,86,95,101,120]
CAPTURES=[3,19,42,48,62,86,120]


def release_totals(names,limits):
    result={}
    for name in names:
        d=PLUGINS/name
        manifest=json.loads((d/"plugin.json").read_text())
        wasm=manifest["wasm"]
        m=wasm["manifest"]
        s=m["simulation"]
        declared={k:s.get("systemFuel",{}).get(k,m["limits"]["fuel"]) for k in s.get("systems",[])}
        use=limits.get(name,{})
        effective={**declared,**use.get("systemFuel",{})}
        assert sorted(declared)==sorted(effective)
        assert all(0<n<=declared[k] for k,n in effective.items())
        for key,value in use.get("methodFuel",{}).items():
            assert 0<value<=s["methods"][key].get("fuel",m["limits"]["fuel"]),(name,key,value)
        data=(d/wasm["entry"]).read_bytes() if "entry" in wasm else b""
        result[name]=dict(version=manifest["version"],binary=gb.sha(data),
            base64Bytes=4*((len(data)+2)//3),wasmBytes=len(data),
            gpu=m.get("gpu",{}).get("budget",{}),published=declared,selected=effective)
    def total(field):
        return sum(sum(row[field].values()) for row in result.values())
    return dict(packages=result,limits={k:v for k,v in limits.items() if k in names},
        fuel=total("selected"),published=total("published"),
        encoded=sum(row["base64Bytes"] for row in result.values()),
        gpuBytes=sum(row["gpu"].get("bytes",0) for row in result.values()))


def check(rows,names):
    """Test committed causality and state, independently of image selection."""
    import math
    s={row["tick"]:row["state"] for row in rows}
    end=s[120]
    for tick,now in s.items():
        assert now["tick"]==tick and not now["issues"] and "fluidFailure" not in now,now
        if "atmosphere" in names and tick>2:
            assert now["weatherTick"]==tick-1
            for n in {"cloth","ocean","vegetation"}.intersection(names):
                assert now[n+"Stamp"]==tick-2,(tick,n,now[n+"Stamp"])
        if "cloth" in names and tick>1:
            assert now["sailTick"]==tick-1
        if "destruction" in names and tick>=20:
            assert now["gateActive"]
            assert not now["open"] or now["clearance"]< -2
    if "atmosphere" in names:
        assert math.dist(s[54]["wind"],s[62]["wind"])>.25
    if "vegetation" in names:
        assert end["plots"]==1 and end["days"]>=28 and end["herb"]["health"]>0
        assert end["herb"]["age"]>s[12]["herb"]["age"]
    if "cloth" in names:
        assert math.dist(s[54]["sailLoad"],s[62]["sailLoad"])>.01
    if "vehicles" in names and "ocean" in names:
        assert end["thrust"]>0 and end["lift"][1]>0 and end["medium"]=="ocean"
        assert s[3]["ship"][2]-end["ship"][2]>.5
    if "character-animation" in names:
        assert s[42]["written"]>0 and s[42]["holds"]&4 and not (end["holds"]&4)
    if "crowds" in names:
        assert end["birds"]==8 and math.dist(s[12]["center"],end["center"])>1
    if "fluids" in names:
        assert end["open"] and end["gateEvent"]["cause"]==218 and end["gateEvent"]["tick"]==19
        assert end["receipt"]["event"]==end["transferId"] and end["receipt"]["duplicates"]==0
        assert end["receipt"]["debited"]==end["receipt"]["credited"]
        assert abs(end["receiver"]["contained"]-2)<1.e-6 and end["source"]["contained"]==0
        assert all(len(row["owners"])==1 for row in rows)
        assert s[18]["gateActive"] is False and s[20]["gateActive"] is True
    return {k:end.get(k) for k in ("tick","issues","wind","sailLoad","days","birds","medium",
                                    "thrust","lift","written","holds","open") if k in end}
def exercise(out,*,names=ALL,export=True,budgets=BUDGETS,restore=True,profile=True,configure=None,inspect_run=None):
    out=out.resolve()
    out.mkdir(exist_ok=True,parents=True)
    if (out/"route.json").exists():
        raise FileExistsError("Use a fresh proof directory")
    budgets={n:b for n,b in budgets.items() if n in names}
    totals=release_totals(names,budgets)
    gb.write(out/"reservations.json",totals)
    assert totals["fuel"]<=16_000_000,totals["fuel"]
    with gb.sandbox() as p:
        rev=stage(p,names,limits=budgets)
        if configure:
            rev=configure(p,rev)
        lock=p.call("plugin.package.list")["lock"]
        assert set(lock)==set(names)
        for name,item in lock.items():
            assert item["sha256"]==assemble.package_inputs(p,name)["sha256"]
        gb.write(out/"lock.json",lock)
        observed=p.call("plugin.inspect").get("reservations")
        if observed:
            gb.write(out/"host-limits.json",observed)
            assert observed["systemFuelPerTick"]==totals["fuel"]
            assert observed["declaredSystemFuelPerTick"]==totals["published"]
            assert observed["encodedBytes"]==totals["encoded"]
            for name,entry in observed["guests"].items():
                assert entry["effective"].get("systemFuel",{})==totals["packages"][name]["selected"]
                for k,v in budgets.get(name,{}).get("methodFuel",{}).items():
                    assert entry["effective"]["methodFuel"][k]==v
        print("Installed",rev,list(lock),flush=True)
        if export:
            files=p.export(rev)
            shutil.copytree(files,out/"web")
            settings=dict(build=p.build)
        else:
            settings=dict(revision=rev)
        run=p.call("run.start",**settings,seat=0,requestKey="play")["run"]
        rows=[]
        ids=list(sluice()[0]["actors"]) if "destruction" in names else []
        def advance(start,at,key):
            z=p.call("run.step",run=run,expectedTick=start,ticks=at-start,requestKey=key+str(at))
            if z["tick"]!=at:
                gb.write(out/"step-error.json",z)
                raise AssertionError([z["tick"],at,z.get("failure"),z.get("error")])
            return z["digest"]
        current=0
        for at in PROBES:
            digest=advance(current,at,"at-")
            current=at
            data=p.call("play.inspect",run=run)
            row=dict(tick=at,digest=digest,state=data["state"])
            if ids:
                bodies=p.call("play.actors",run=run,fields=["enabled","visible"],limit=256)
                assert not bodies["truncated"],str(bodies)[:350]
                row["owners"]=[r["id"] for r in bodies["rows"] if r["id"] in ids and r["enabled"]]
            rows.append(row)
            if at==18 and restore:
                checkpoint=p.call("run.snapshot",run=run,expectedTick=at,requestKey="gate")["snapshot"]
            gb.write(out/"observed.json",rows)
            if at in CAPTURES:
                print("tick",at,digest[:16],"issues",row["state"]["issues"],flush=True)
        summary=check(rows,names)
        gb.write(out/"summary.json",summary)
        if profile:
            timeline=p.call("run.profile",run=run,center=60,radius=60)
            gb.write(out/"profile.json",timeline)
        if restore:
            p.call("run.restore",run=run,expectedTick=current,snapshot=checkpoint,requestKey="restore")
            current=18
            receipts=[]
            for row in rows:
                at=row["tick"]
                if at<=current or at not in (19,42,62,101,120):
                    continue
                digest=advance(current,at,"again-")
                assert digest==row["digest"],("restore divergence",at)
                current=at
                receipts.append(dict(tick=at,digest=digest))
            gb.write(out/"restore.json",dict(snapshotTick=18,matched=receipts))
        if inspect_run:
            inspect_run(p,run,out)
        p.call("run.stop",run=run,expectedTick=current,requestKey="done")
        options=dict(ids=ids,names=list(names),captures=CAPTURES)
        gb.write(out/"route.json",dict(build=getattr(p,"build",None),revision=rev,commands=[],
                        checkpoints=rows,lock=lock,options=options))
        print(summary,flush=True)
    return summary


if __name__=="__main__":
    args=argparse.ArgumentParser(description=__doc__)
    args.add_argument("out",type=Path)
    args.add_argument("--no-export",action="store_true")
    args.add_argument("--no-restore",action="store_true")
    args.add_argument("--no-profile",action="store_true")
    args.add_argument("--only",nargs="+",choices=ALL)
    args.add_argument("--published-limits",action="store_true",help="Small isolated control groups")
    req=args.parse_args()
    exercise(req.out,names=req.only or ALL,export=not req.no_export,
             budgets={} if req.published_limits else BUDGETS,restore=not req.no_restore,
             profile=not req.no_profile)
