"""Eight independent debris emitters through admission, expiry and restart."""
from game import *
from bind import debris_only
from solid import tag
import argparse


def exercise(p):
    asset,_=prepare(dict(id="ceramic",material="ceramic",source=dict(kind="box",size=[1,1,1])))
    calls=[]
    bodies=[]
    for i in range(8):
        target=f"rack{i}"
        setting=debris_only(asset,target=target,capacity=(0,2,12,24)[i%4],
            palette=dict(ceramic=dict(count=12)),cleanup=[1.,.1,.05,1])
        records=setting["records"][target]
        bodies.append(dict(id=target,components=records))
        cfg=dict(target=target,revision=setting["controller"]["revision"])
        point=[i*.5,.8,0]
        def emit(t,n):
            return dict(tick=t,method="cue",args=dict(cfg,request=n,material=tag("ceramic"),point=point))
        calls.append(emit(3,1))
        if i<4:
            calls.append(dict(tick=4,method="retire",args=dict(cfg,through=1,request=2,
                shape=2,point=point,extent=[1,1,1])))
        for t in (4,6,9,11,13):
            calls.append(dict(tick=t,method="bursts",args=dict(target=target)))
        calls.append(emit(12,3))
    calls.sort(key=lambda c:(c["tick"],c["method"],c["args"]["target"]))
    case=dict(ticks=19,terrain=dict(form="void",water="dry"),entities=bodies,calls=calls)
    report=p.call("plugin.run",id="destruction",case=case)["report"]
    reads=[]
    assert len(calls)==len(report["methods"])
    for request,row in zip(calls,report["methods"]):
        t=request["tick"]
        r=row["result"]
        if request["method"]!="bursts":
            assert r["accepted"] and r["affected"]==1,r
            continue
        i=int(request["args"]["target"][-1])
        total=1+int(t>=13)
        retired=int(i<4 and t>=6)
        expired=int(i>=4 and t>=9)
        pending=total-retired-expired
        admitted=(0,2,12,12)[i%4] * pending
        expected=dict(through=total,sequence=total,cleaned=retired,expired=expired,
                      allocated=admitted,sources=int(admitted>0),dropped=12*pending-admitted)
        assert all(r[k]==v for k,v in expected.items()),(t,i,expected,r)
        reads.append(dict(tick=t,rack=i,**expected))
    # The public runner can bound hook history. Repeat identical prefixes
    # up to the requested tick when a row was outside that history.
    rows={h["tick"]:h["postPhysics"] for h in report["hooks"]}
    for tick in (1,3,4,7,10,11,12,13,19):
        if tick not in rows:
            prefix=dict(case,ticks=tick,calls=[x for x in calls if x["tick"]<=tick])
            snapshot=p.call("plugin.run",id="destruction",case=prefix)["report"]
            rows.update({h["tick"]:h["postPhysics"] for h in snapshot["hooks"]})
        assert tick in rows
    sizes={k:row["transferBytes"] for k,row in sorted(rows.items())}
    assert sizes[1]<sizes[3] and sizes[10]<sizes[7] and sizes[11]<sizes[12],sizes
    assert report["channels"]["impacts"]["used"]==0
    return dict(reads=reads,hooks=rows,bytes=sizes)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out",type=Path)
    args=parser.parse_args()
    with gb.sandbox() as p:
        assemble.install(p,["destruction"])
        data=exercise(p)
    print("Validated",len(data["reads"]),"snapshots",data["bytes"])
    if args.out:gb.write(args.out,data)
