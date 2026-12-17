"""Playable expansion, deliberate refusal, retry, return journey and static fallback."""
from game import *
import argparse
sys.path.insert(0,str(ROOT/"examples"))
from crossing import make
from observe import observe

ACTIONS=[(1,"dispatch"),(12,"release"),(44,"release"),(70,"dispatch"),(105,"view"),
         (136,"restore"),(152,"view"),(234,"restore"),(255,"view"),
         (271,"release"),(340,"dispatch"),(500,"restore")]
TIME=[1,11,13,14,28,44,69,72,97,116,134,137,146,167,221,234,236,260,
      273,286,338,344,388,407,420,481,502,510]
SHOTS=[1,13,28,69,97,134,167,221,236,260,286,407,502]


def trip(p,folder=None,active=True,*,scoped=True,profile=None):
    b,rev=make(p,active=active,scoped=scoped)
    run=start(p,rev,folder)
    commands=[]
    for t,op in ACTIONS:
        for tick,inputs in [(t,{op:1}),(t+1,{})]:
            command=dict(id="signal-"+str(tick),action="input",input=inputs,tick=tick,seat=0)
            p.call("run.input",run=run,expectedTick=0,command=command,requestKey=command["id"])
            commands.append(command)
    t=0
    rows={}
    ids=sorted(b["actors"] if active else b["initialOwners"])
    for tick in (TIME if active else [13,72,116,137,236,260,510]):
        row=step(p,run,t,tick)
        t=tick
        observed=bodies(p,run)
        if not active:assert set(ids)==set(b["actors"])&set(observed)
        owners=verify_owners(b,observed) if active else ids
        row.update(owners=owners,motion={id:observed[id] for id in owners},cart=observed["courier"]["translation"])
        rows[t]=row
        s=row["state"]
        print(t,s["closed"],s["free"],s["delivered"],s["arrived"],s["exits"],s["restores"],s["sounds"],
              round(row["cart"][2],2),s["note"],flush=True)
        if t==13:snap=p.call("run.snapshot",run=run,expectedTick=t,requestKey="split")["snapshot"]
    if active:
        assert [rows[k]["state"]["camera"] for k in [13,116,167,260]]==[0,1,2,0]
        assert rows[14]["state"]["retries"]==1 and not rows[14]["state"]["note"]
        assert rows[69]["state"]["free"] and not rows[69]["state"]["closed"]
        assert rows[137]["state"]["blocked"]==1 and rows[137]["state"]["receipt"]["code"]==8
        assert abs(rows[137]["cart"][2])<.5 and not rows[137]["state"]["closed"]
        assert rows[134]["owners"]==rows[137]["owners"]==rows[146]["owners"]
        assert rows[221]["cart"][2]<-3.63 and rows[236]["state"]["delivered"]
        assert s["closed"] and s["delivered"] and s["exits"]==s["retries"]==s["arrived"]==2
        assert s["restores"]==4 and s["sounds"]==6 and rows[510]["cart"][2]>3.64
        events=observe(p.call,run,"arch","events",limit=96)
        assert events["ok"] and not events["missed"] and len(events["rows"])==s["checked"]
        assert len({r["id"] for r in events["rows"]})==s["checked"]
    else:
        assert all(r["cart"]==rows[13]["cart"] and r["state"]["offline"] and not r["state"]["exits"]
                   for r in rows.values())
    projection_profile(p,run,t,profile)
    p.call("run.restore",run=run,expectedTick=t,snapshot=snap,requestKey="return-journey")
    t=13
    # Replay the same input ledger from the cut.
    for tick in [72,137,236,510]:
        resumed=step(p,run,t,tick,key="retry")
        assert resumed["digest"]==rows[tick]["digest"],(tick,resumed["state"])
        t=tick
    stop(p,run,t)
    if folder:
        route(p,folder,rev,list(rows.values()),dict(ids=ids,captures=SHOTS if active else [13,116,236]),commands)
        if active:gb.write(folder/"events.json",events)
    return list(rows.values())


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    parser.add_argument("--without",action="store_true")
    args=parser.parse_args()
    with gb.sandbox() as p:trip(p,args.out,not args.without)
