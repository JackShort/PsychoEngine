"""Attach to a private copy of an authorized project. Never stage its assets in the package."""
from common import *
import argparse,os,subprocess
from collections import Counter

SDK=Path(os.environ["ENGINE_HOME"])
sys.path.insert(0,str(SDK/"tests/plugins"))
from motion_roster import copy_project


def install_copy(out,stride=1):
    p=gb.Project(out)
    p.session=None
    p.root=out/"roster"
    copy_project(Path(os.environ["ENSEMBLE_SOURCE"]).resolve(),p.root)
    opened=p.call("session.open",project=str(p.root),requestKey="origin",
        capabilities=["read","execute","stage","commit","acquire"])
    p.session=opened["session"];p.base=opened["revision"]
    initial=p.call("run.start",revision=p.base,seat=255,requestKey="baseline")["run"]
    roster=p.call("battle.roster",run=initial,links=True)
    assert roster["people"]==200 and roster["riderMountLinks"]==40
    assigned={g["entity"]:g["owner"]+1 for g in roster["links"]}
    mounts={b["mount"]:b["rider"] for g in roster["links"] for b in g["riders"]}
    assert p.call("plugin.inspect")["mode"]=="available"
    rev=install(p)
    assert p.call("plugin.inspect")["mode"]=="passive"
    params=dict(groups=assigned,stride=stride,categories=dict(horse=dict(offset=4,role=2,footprint=[.49,1.1]),
                                              human=dict(role=1,footprint=[.27,.9])))
    source=(ROOT/"examples/observe.psy").read_text()
    preview=p.call("script.run",source=source,input=dict(preview=True,**params),requestKey="preview")["result"]
    assert p.call("session.attach")["revision"]==rev
    proof=p.call("script.run",source=source,input=params,requestKey="commit")["result"]
    assert proof["summary"]==preview["summary"]
    rows=proof["summary"];rev=proof["revision"]
    assert len(rows)==240 and len({r["id"] for r in rows})==240
    by_id={r["id"]:r for r in rows}
    linked={r["entity"]:by_id[r["partner"]]["entity"] for r in rows if r["kind"]=="horse"}
    assert linked==mounts
    assert Counter(r["group"] for r in rows)==Counter({1:50,2:50,3:50,4:50,5:10,6:10,7:10,8:10})
    proof.update(identity=roster["identityDigest"],session=p.session,baseline=p.base,stride=stride,
                 lock=p.call("plugin.package.list")["lock"]["crowds"])
    gb.write(out/"bindings.json",proof)
    print("Mapped",proof["slots"],flush=True)
    return p,proof

def actors(p,run,tick,summary,stride):
    records={}
    cursor=None
    while True:
        args=dict(run=run,fields=["translation","subject","extensions"],limit=96)
        if cursor:args["cursor"]=cursor
        page=p.call("play.actors",**args)
        for row in page["rows"]:
            if not row.get("extensions",{}).get("crowds"):continue
            assert row["id"] not in records
            records[row["id"]]=row
        cursor=page.get("cursor")
        if not cursor:break
    assert len(records)==240,(len(records),list(page))
    total=0
    for who in summary:
        row=records[who["entity"]]
        m=row["extensions"]["crowds"]["Member"]
        assert all(m[k]==who[k] for k in ("id","slot","group","partner"))
        assert 0<=tick-m["tick"]<stride and m["owner"]==2 and m["tick"]>0
        assert int(m["social"][0]) not in {m["id"],m["partner"] or -1}
        total+=m["social"][1]
    assert total>0
    return records

def exercise(p,proof,ticks=260):
    rev=proof["revision"]
    run=p.call("run.start",revision=rev,seat=255,requestKey="live")["run"]
    proof.update(run=run,frames={});at=0
    for tick in sorted({1,2,8,45,70,ticks}):
        row=p.call("run.step",run=run,expectedTick=at,ticks=tick-at,requestKey="step"+str(tick))
        assert row["tick"]==tick,str(row)[:850]
        proof["frames"][tick]=row["digest"];at=tick
        print(tick,row["digest"][:16],flush=True)
        if tick==8:snapshot=p.call("run.snapshot",run=run,expectedTick=tick,requestKey="save")["snapshot"]
        if tick in (1,ticks):
            observed=actors(p,run,tick,proof["summary"],proof["stride"])
            gb.write(p.temp/f"roster-{tick}.json",observed)
    profile=p.call("run.profile",run=run,center=max(ticks-120,ticks//2),radius=min(120,ticks//2),limit=256)
    assert profile["digest"]==row["digest"]
    gb.write(p.temp/"profile.json",profile)
    roster=p.call("battle.roster",run=run)
    assert roster["identityDigest"]==proof["identity"]
    p.call("run.restore",run=run,snapshot=snapshot,expectedTick=ticks,requestKey="restore")
    replay=p.call("run.step",run=run,ticks=ticks-8,expectedTick=8,requestKey="replay")
    assert replay["digest"]==row["digest"]
    p.call("run.seek",run=run,tick=45,expectedTick=ticks,requestKey="seek")
    replay=p.call("run.step",run=run,ticks=ticks-45,expectedTick=45,requestKey="after")
    assert replay["digest"]==row["digest"]
    gb.write(p.temp/"recording.json",p.call("run.recording",run=run)["recording"])
    gb.write(p.temp/"native.json",proof)

if __name__=="__main__":
    cli=argparse.ArgumentParser()
    cli.add_argument("--ticks",type=int,default=260)
    cli.add_argument("--export",action="store_true")
    cli.add_argument("--control",action="store_true")
    cli.add_argument("--stride",type=int,default=1)
    args=cli.parse_args()
    if args.ticks<70:cli.error("Choose a route lasting at least 70 ticks")
    out=Path(os.environ["ENSEMBLE_PROOF"]).resolve()
    if ROOT in out.parents:raise ValueError("Keep project data outside the package")
    out.mkdir(parents=True,exist_ok=False)
    p,proof=install_copy(out,args.stride)
    exercise(p,proof,args.ticks)
    if args.control:
        dist=p.export(proof["baseline"],tag="control")
        proof.update(control=dict(build=p.build,export=str(dist)))
        gb.write(out/"native.json",proof)
    if args.export:
        dist=p.export(proof["revision"])
        proof.update(build=p.build,export=str(dist))
        gb.write(out/"native.json",proof)
        print("Sealed",p.build,flush=True)
        from showcase import parity
        parity(p)
