"""Compare transport layouts against identical, public simulation-v2 inputs.

No licensed models, staged projects or rendered fixtures are required. Run
the controller test separately for stale authenticated animation and replay.
"""
import json
from pathlib import Path
import sys

from numerics import guestbuild, probe


def style(i, group):
    return dict(offset=[-.11, .04, -.08], orientation=[0, 0, 0, 1],
                dimensions=[.26, .41, .04, .35], distance=[8, 21],
                tint=[i / 256, (i + 1) % 59 / 64, 1 - i / 256],
                trim=[.92, .54, .36], wind=[1.2 + group, 0, .3],
                motif=i % 4, damage=(17 * i) % 128)


def samples(n, mode, groups=1, reverse=False):
    # Isolated probes need a record for every named transform. Passive
    # controllers supply transforms independently of component ownership.
    actors=[dict(id=f"wearer{i:03d}", at=[i % 18, 2, i // 18], components={"ReactionBody": {}})
            for i in range(n)]
    buckets={}
    for i,a in enumerate(actors):
        recipe=style(i,i % groups)
        if mode=="single" or (mode=="mixed" and i % 2):
            a["components"]["Garment"]=recipe
        elif mode=="legacy":
            buckets.setdefault(0,[]).append((i,recipe))
        elif mode in ("batch","mixed"):
            buckets.setdefault(i % groups,[]).append((i,recipe))
    for members in buckets.values():
        first=members[0][0]
        if reverse:
            members.reverse()
        spec=members[0][1]
        legacy=mode=="legacy"
        padding=(200 if legacy else 240)-len(members)
        record=dict(count=len(members), actors=[actors[i]["id"] for i,_ in members]+[None]*padding,
                    wind=spec["wind"])
        arrays=["tint","motif","damage"]
        if legacy:
            arrays.extend(["offset","dimensions","trim"])
            record.update(near=spec["distance"][0],far=spec["distance"][1])
        else:
            record.update({k:spec[k] for k in ("offset","orientation","dimensions","trim","distance")})
            record["slots"]=[i for i,_ in members]+[0]*padding
        for key in arrays:
            empty=[0]*len(spec[key]) if isinstance(spec[key],list) else 0
            record[key]=[v[key] for _,v in members]+[empty]*padding
        actors[first]["components"]["Wardrobe" if legacy else "GarmentSet"]=record
    if reverse:
        actors.reverse()
    return actors


def grouped(p):
    base=p.call("session.attach")["revision"]
    report=dict(cases={},errors={})
    def check(label,rows):
        r=probe(p,rows,ticks=4,calls=[])
        hooks=[entry["postPhysics"] for entry in r["hooks"]]
        channel=r["channels"]["garments"]
        assert channel["used"]==len(rows)*144
        report["cases"][label]=dict(garments=channel["revision"],state=r["stateDigest"],
            fuel=r["peak"],steady=hooks[-1]["fuel"],calls=max(h["hostCalls"] for h in hooks),
            transferred=max(h["transferBytes"] for h in hooks))
        return r["stateDigest"],r["channels"]
    base_layout=check("legacy",samples(200,"legacy"))
    assert check("compatible",samples(200,"single"))==base_layout
    for clusters in (1,3):
        reference=check(f"single{clusters}",samples(240,"single",clusters))
        for mode in ("batch","mixed"):
            trial=check(f"{mode}{clusters}",samples(240,mode,clusters))
            assert trial==reference
            reverse=check(f"{mode}{clusters}reverse",samples(240,mode,clusters,reverse=True))
            assert reverse==reference
    costs=report["cases"]
    assert costs["batch1"]["fuel"]<costs["single1"]["fuel"]
    assert costs["batch3"]["calls"]*5<costs["single3"]["calls"]
    assert costs["mixed3"]["calls"]<costs["single3"]["calls"]
    # Validate each independent control, including values on a non-owner.
    for key,value in [("tint",[.9,.2,.3]),("motif",3),("damage",55)]:
        rows=samples(8,"batch")
        spec=rows[0]["components"]["GarmentSet"]
        spec[key][2]=value
        a=check("batch-"+key,rows)
        singles=samples(8,"single")
        singles[2]["components"]["Garment"][key]=value
        b=check("single-"+key,singles)
        assert a==b and a!=check("unchanged",samples(8,"batch"))
    def reject(label,rows,status):
        p.call("plugin.run",id="cloth",case=dict(ticks=1,entities=rows),reject=f"status {status}")
        report["errors"][label]=status
    for field,index,value,status in [
        ("actors",0,None,67),("actors",2,"wearer001",67),("slots",1,0,67),
        ("slots",2,3,68),("dimensions",3,0,63),("distance",1,8,62),("joint",0,101,46),
        ("damage",1,128,63),("motif",2,4,63),("tint",1,[.1,4.1,.2],63)]:
        rows=samples(3,"batch")
        set_fields=rows[0]["components"]["GarmentSet"]
        set_fields.setdefault("joint",[0,0,0])
        set_fields[field][index]=value
        reject(f"{field}{index}",rows,status)
    rows=samples(2,"mixed")
    rows[0]["components"]["GarmentSet"]["actors"][0]="wearer001"
    reject("overlap",rows,67)
    rows=samples(3,"batch")
    rows[2]["components"]["Wardrobe"]={}
    reject("legacy",rows,61)
    rows=samples(240,"batch")
    rows[1]["components"]["Garment"]=style(1,0)
    reject("capacity",rows,65)
    reject("groups",samples(17,"batch",17),69)
    assert p.call("session.attach")["revision"]==base
    return report


if __name__=="__main__":
    from verify import add
    with guestbuild.sandbox() as project:
        add(project,project.base,"install")
        result=grouped(project)
        result["package"]=project.call("plugin.package.list")["lock"]["cloth"]["sha256"]
        if len(sys.argv)>1:
            guestbuild.write(Path(sys.argv[1]),result)
        print(json.dumps({k:result["cases"][k] for k in ("single1","batch1","mixed3")}))
        print("Rejected",len(result["errors"]),"invalid cases")
