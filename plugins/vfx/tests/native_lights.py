"""Install, compile, bind, export and replay the native lamp example."""
import argparse
import json
from pathlib import Path
from adaptive import observe
from project import Project, key, write


def check_grants(p):
    c=p.client
    revision=c("session.attach")["revision"]
    release=c("plugin.package.inspect",path=str(p.package))["release"]
    grants=set(release["permissions"])
    for missing in ("lights.write","channel.write"):
        assert missing in grants
        try:
            c("plugin.package.install",id="vfx",path=str(p.package),base=revision,
              sha256=release["sha256"],allow={"vfx":sorted(grants-{missing})},requestKey=key())
        except RuntimeError as exc:
            assert "grant" in str(exc) and missing in str(exc),str(exc)
        else:
            raise AssertionError("installed without "+missing)
        assert c("session.attach")["revision"]==revision


def check_restore(p):
    c=p.client
    build=json.loads((p.out/"author.json").read_bytes())["build"]
    run=c("run.start",build=build,seat=0,requestKey=key())["run"]
    tick=0
    def advance():
        nonlocal tick
        result=c("run.step",run=run,expectedTick=tick,ticks=2,requestKey=key())
        tick=result["tick"]
        return result["digest"]
    def channels():
        return c("play.inspect",run=run)["extensions"]["vfx"]["channels"]
    try:
        advance()
        lit=channels()
        assert {k:v["used"] for k,v in lit.items()}==dict(lamps=1024,particles=1152,extras=288,veils=0,display=0,sight=0)
        saved=c("run.snapshot",run=run,expectedTick=2,requestKey=key())["snapshot"]
        end=advance()
        clear=channels()
        assert all(row["used"]==0 for row in clear.values())
        c("run.restore",run=run,snapshot=saved,expectedTick=4,requestKey=key())
        tick=2
        assert channels()==lit
        assert advance()==end and channels()==clear
        write(p.out/"lamp-restore.json",dict(lit=lit,clear=clear,digest=end))
    finally:
        c("run.stop",run=run,expectedTick=tick,requestKey=key())


def verify(p):
    lit, cleared = observe(p,"native-lights",(2,4,5))
    assert lit["stats"] == dict(status=1,tick=2,submitted=16,suppressed=2,overCapacity=2,
                                dark=0,outside=0,policy=0), lit
    assert lit["id"] > 0 and lit["flags"] == 1 << 29, lit
    assert cleared["stats"]["tick"]==4
    assert cleared["stats"]["submitted"]==cleared["stats"]["suppressed"]==0,cleared
    calls=[dict(tick=1,method="play",args=dict(request=1,seed=3)),dict(tick=2,method="lightStats",args={})]
    report=p.client("plugin.run",id="vfx",case=dict(ticks=2,calls=calls))["report"]
    assert report["channels"]["lamps"]["used"]==1024
    assert report["methods"][-1]["result"]["overCapacity"]==2
    assert all(h["postPhysics"]["fuel"]<4000000 for h in report["hooks"])
    write(p.out/"run.json",report)
    check_restore(p)
    print("Guest lamp admission and clearing",lit,cleared)


def full_burst(p):
    """Use an independent project so the recorded web build stays unchanged."""
    emitter=dict(id="pulse",capacity=2048,spawn=dict(bursts=[dict(time=0,count=2048)]),
                 init=dict(life=1,tint=[1,.2,.4,.5]),
                 render=[dict(type="light",transport="native",radius=3,lumens=150)])
    p.bind(p.cook("create",dict(effect=dict(id="pulses",emitters=[emitter]))))
    calls=[dict(tick=1,method="play",args=dict(request=1,seed=3)),dict(tick=2,method="lightStats",args={})]
    report=p.client("plugin.run",id="vfx",case=dict(ticks=3,calls=calls))["report"]
    stats=report["methods"][-1]["result"]
    assert (stats["submitted"],stats["overCapacity"],stats["suppressed"])==(16,2032,2032)
    assert report["channels"]["lamps"]["used"]==1024
    assert report["channels"]["particles"]["used"]==2048*64
    fuel=[h["postPhysics"]["fuel"] for h in report["hooks"]]
    assert len(fuel)==3 and max(fuel)<4000000
    write(p.out/"run.json",report)
    print("Full point burst",fuel)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    parser.add_argument("engine",type=Path,nargs="?")
    parser.add_argument("--full-burst",action="store_true")
    args=parser.parse_args()
    verify(Project(args.package,args.out,args.engine,before_install=check_grants))
    if args.full_burst:
        full_burst(Project(args.package,args.out/"full-burst",args.engine))
