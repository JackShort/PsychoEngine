"""Verify every combination of Atmosphere and its three optional consumers.

Runs on public project revisions with installed packages, never a shared state
pointer. A committed sample queried at T is from T-1, enters the consumers on
T, and their acknowledgement becomes visible at T+1.
"""
import argparse
import itertools
import math
from pathlib import Path
import sys

HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parents[1]/"tools"))
import assemble
import guestbuild as gb

DELAYS={"ocean":3,"cloth":0,"vegetation":1}
ALL=["atmosphere",*DELAYS]
SCENE=(HERE/"relay.psy").read_text()
GAME=(HERE/"relay.game.psy").read_text()


def same(a,b):
    return len(a)==len(b) and math.dist(a,b)<1e-4


def verify(names,rows):
    coupled="atmosphere" in names
    readers=[name for name in DELAYS if name in names]
    for i,row in enumerate(rows):
        assert row["tick"]==i+1 and row["rejected"]==0
        assert ("air" in row)==coupled
        assert {k for k in DELAYS if k in row}==set(readers)
        if i<2:
            continue
        src=rows[i-1].get("air")
        for name in readers:
            link=row[name]
            assert link["tick"]==i,(name,link)
            active=bool(src and src["active"] and src["available"])
            assert link["active"]==active
            if not active:
                continue
            assert not link["clipped"] and link["delay"]==DELAYS[name]
            assert link["received"]==i and link["source"]==i-1==src["tick"]
            assert same(link["mean"],src["mean"]) and same(link["gust"],src["gust"])
            request=[src["mean"][0],0,src["mean"][2]] if name=="ocean" else src["wind"]
            assert same(link["requested"],request),(i,name,link,src)
            prior=rows[i-1][name]["wind"]
            expected=[x+(y-x)/(1+DELAYS[name]) for x,y in zip(prior,request)]
            assert same(link["wind"],expected),(i,name,link,prior,expected)
    if coupled:
        sky=[s["air"] for s in rows]
        assert same(sky[2]["mean"],[12,0,3]) and same(sky[2]["gust"],[0,0,0])
        assert any(math.hypot(*q["gust"])>.0001 for q in sky[6:11])
        assert all(same(q["mean"],[12,0,3]) for q in sky[6:11])
        assert same(sky[12]["mean"],[4,0,-6])
        assert not sky[18]["active"] and sky[22]["active"]
    return dict(consumers=readers,coupled=coupled,ticks=len(rows),
                disabled=[r["tick"] for r in rows if "air" in r and not r["air"]["active"]])
def deliver(out,names):
    tag="-".join(names) or "empty"
    with gb.sandbox() as p:
        revision=assemble.script(p,names,SCENE,GAME)
        lock=p.call("plugin.package.list").get("lock",{})
        start=p.call("run.start",revision=revision,requestKey="begin")
        run=start["run"]
        rows=[]
        for i in range(27):
            result=p.call("run.step",run=run,expectedTick=i,ticks=1,requestKey="t"+str(i))
            assert result["tick"]==i+1, result.get("failure")
            state=p.call("play.inspect",run=run)
            assert set(state.get("extensions",{}))==set(names)
            rows.append(state["state"])
            if i==11:
                snapshot=p.call("run.snapshot",run=run,expectedTick=12,requestKey="checkpoint")["snapshot"]
        p.call("run.restore",run=run,expectedTick=27,snapshot=snapshot,requestKey="restore")
        replay=p.call("run.step",run=run,expectedTick=12,ticks=15,requestKey="repeat")
        assert replay["digest"]==result["digest"]
        assert p.call("play.inspect",run=run)["state"]==rows[-1]
        p.call("run.stop",run=run,expectedTick=27,requestKey="end")
        report=dict(packages=list(names),revision=revision,lock=lock,ticks=rows,
                    restored=replay["digest"],digest=result["digest"])
        gb.write(out/(tag+".json"),report)
        summary=verify(names,rows)
        print(tag,"pass",result["digest"][:12],flush=True)
        return dict(summary,digest=result["digest"],report=tag+".json")
if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output",type=Path)
    parser.add_argument("--mode",choices=["all","off","on","full"],default="all")
    args=parser.parse_args()
    args.output.mkdir(parents=True,exist_ok=False)
    combos=[p for r in range(5) for p in itertools.combinations(ALL,r)]
    summary=[]
    for names in combos:
        if args.mode=="full" and len(names)<4: continue
        if args.mode=="on" and "atmosphere" not in names: continue
        if args.mode=="off" and "atmosphere" in names: continue
        summary.append(deliver(args.output,names))
        gb.write(args.output/"summary.json",summary)
