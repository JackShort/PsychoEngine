"""Fixture conveniences built on the same public session adapter as authors use."""
from pathlib import Path
import sys

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/"author"))
from session import *
from fixtures import panel


def check_event(e,witness):
    import struct
    assert witness["available"]
    for k,v in witness.items():
        if k=="point":
            assert struct.pack("<3f",*e[k])==struct.pack("<3f",*v),(k,e,witness)
        elif k in ("applied","input"):
            assert struct.pack("<f",e[k])==struct.pack("<f",v),(k,e,witness)
        elif k!="available":assert e[k]==v,(k,e,witness)


def projection_profile(p,run,tick,details):
    """Cumulative VM transfer totals and a diagnostic window around release."""
    if details is None:
        return
    view=p.call("run.profile",run=run,center=min(60,tick//2),radius=min(60,tick//2))
    row=next(x for x in view["rows"] if x["module"]=="world")
    assert row["invocations"]==view["tick"]==tick
    prefix="extension.destruction.method.ownerMotion"
    window=view["selection"]
    summary=view["metrics"].get(prefix,{})
    details.update(tick=tick,digest=view["digest"],release=p.call("plugin.package.list")["lock"],
        transfer={k:row[k] for k in ("inputBytes","outputBytes","invocations","commands","scene")},
        window={k:window[k] for k in ("first","last","ticks")},
        poseQueries=summary.get("count",0),windowPoseMs=summary,vm=row["vmTotals"])
