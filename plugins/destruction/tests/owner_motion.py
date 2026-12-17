"""Owner identity, disabled slots and scoped motion reads."""
from game import *
from bind import probe
import argparse, math


def sources():
    with gb.sandbox() as p:
        grants=json.loads((ROOT.parents[1]/"permissions.json").read_text())["destruction"]
        p.call("plugin.package.install",base=p.base,id="destruction",path=str(ROOT),
               requestKey="owner-motion",allow={"destruction":grants})
        first=panel(target="west",motion="query")
        second=panel(target="east")
        assert first["controller"]["motion"]=="query"
        off=next(k for k,b in first["actors"].items() if not b["visible"])
        a,b=first["initialOwners"][0],second["initialOwners"][0]
        calls=[dict(tick=1,method="ownerMotion",args=dict(target=k,source=s)) for k,s in
               [("west",a),("west",off),("west",b),("east",a),("west","east"),(a,a)]]
        case=dict(entities=probe(first)+probe(second),ticks=1,calls=calls)
        data=p.call("plugin.run",id="destruction",case=case)["report"]
        methods=data["methods"]
        rows=[x["result"] for x in methods]
        assert [(x["available"],x["enabled"]) for x in rows]==[(True,True),(True,False)]+4*[(False,False)],rows
        assert math.dist(rows[0]["translation"],first["actors"][a]["at"])<1.e-5
        assert all(x["rotation"]==[0,0,0,1] and not any(x["translation"]+x["velocity"]+
                  x["angularVelocity"]+x["worldCenterOfMass"]) for x in rows[2:])
        print("Motion readers",len(rows),"peak fuel",max(x["cost"]["fuel"] for x in methods))
        return methods


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out",type=Path)
    args=p.parse_args()
    rows=sources()
    if args.out:gb.write(args.out,rows)
