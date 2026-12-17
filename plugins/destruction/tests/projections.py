"""Compare the same three projects with full and selective motion reads."""
from game import *
import argparse
import asteroid
import delivery
import vehicle


def route_test(name,scoped):
    cost={}
    opts=dict(scoped=scoped,profile=cost)
    if name=="asteroid":
        rows=asteroid.exercise(oblique=True,convex=True,**opts)
    elif name=="vehicle":
        rows=vehicle.exercise(**opts)
    else:
        with gb.sandbox() as p:
            rows=delivery.trip(p,**opts)
    assert rows[-1]["digest"]==cost["digest"]
    assert cost["poseQueries"]==({"asteroid":2,"vehicle":61,"delivery":1}[name] if scoped else 0),cost
    return dict(profile=cost,rows=rows)


def check(name):
    old=route_test(name,False)
    new=route_test(name,True)
    assert old["profile"]["release"]==new["profile"]["release"]
    assert len(old["rows"])==len(new["rows"])
    for left,right in zip(old["rows"],new["rows"]):
        assert left==right,(name,left["tick"],[k for k in set(left)|set(right) if left.get(k)!=right.get(k)])
    def transfer(r):
        return r["profile"]["transfer"]
    a,b=transfer(old),transfer(new)
    assert a["commands"]==b["commands"] and b["inputBytes"]<a["inputBytes"]
    assert a["scene"]["routes"]==b["scene"]["routes"]
    if name=="delivery":
        # One extra map read on each of the four scheduled transfers.
        # Commands and navigation are held constant across the two replays.
        assert b["scene"]["outputBytes"]<a["scene"]["outputBytes"]
        assert b["scene"]["calls"]<=a["scene"]["calls"]+8
    saved=a["inputBytes"]-b["inputBytes"]
    print(name,len(new["rows"]),"identical checkpoints,",saved,"fewer input bytes",flush=True)
    return dict(checkpoints=new["rows"],old=old["profile"],scoped=new["profile"],
                reduction=saved/a["inputBytes"])
if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out",type=Path)
    p.add_argument("--only",nargs="+",choices=["vehicle","asteroid","delivery"])
    args=p.parse_args()
    result={}
    for trial in args.only or ["vehicle","asteroid","delivery"]:
        result[trial]=check(trial)
        if args.out:gb.write(args.out,result)
