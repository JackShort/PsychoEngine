"""Validate actual per-object EXRs against committed centre samples and shadows.

Uses the reviewed kit's independent ZIP scanline reader. This script neither
changes nor encodes a frame. A new package run always uses a new project.
"""
from hashlib import sha256
from array import array
import json
import math
import os
from pathlib import Path
import sys

sys.path.insert(0,str(Path(os.environ["ENGINE_HOME"])/"tests/plugins"))
from film_deformation import read_exr

WIDTH,HEIGHT=560,350


def measure(base,frame,subjects):
    row=json.loads((base/"frames"/f"{frame:06}.json").read_text())
    time=row["sample"]["views"][0]["camera"]["takeTick"]
    hashes={}
    def read(kind):
        item=f"passes/{kind}/{frame:06}.exr"
        path=base/item
        assert sha256(path.read_bytes()).hexdigest()==row["files"][item]["sha256"]
        decoded=read_exr(path,WIDTH,HEIGHT,frame,kind)
        # Compare all decoded pixels, independent of ZIP blocks and headers.
        digest=sha256()
        for name in sorted(decoded):
            values=array("I" if kind=="objectId" else "f",decoded[name])
            assert values.itemsize==4
            if sys.byteorder!="little":
                values.byteswap()
            digest.update(name.encode("ascii")+b"\0")
            digest.update(values)
        hashes[kind]=digest.hexdigest()
        return decoded
    ids=read("objectId")["ID"]
    z=read("depth")["Z"]
    motion=read("motion")
    normal=read("normal")
    active="mantle" if frame>=18 else "sail"
    where=[i for i,v in enumerate(ids) if v==subjects[active]]
    assert len(where)>5000,(frame,active,len(where))
    depths=sorted(z[i] for i in where)
    xy=sorted(math.hypot(motion["X"][i],motion["Y"][i]) for i in where)
    err=max(abs(math.hypot(*(normal[name][i] for name in "XYZ"))-1) for i in where)
    # The longest visible span of background between the two fabric lobes.
    gap=max((b-a-1 for a,b in zip(where,where[1:]) if a//WIDTH==b//WIDTH),default=0)
    record=dict(frame=frame,time=time,subject=active,pixels=len(where),decoded=hashes,
        depth_m=depths[len(where)//2],meanMotion_px=sum(xy)/len(where),
        p95Motion_px=xy[len(where)*95//100],motionMax_px=xy[-1],
        normalLengthError=err,gapPixels=gap,
        maskSha256=sha256(bytes(v==subjects[active] for v in ids)).hexdigest())
    assert 1<depths[0]<=depths[-1]<12 and err<.004,record
    if frame%9==0:
        assert xy[-1]<.001,record
    else:
        assert record["p95Motion_px"]>.0001,record
    return record


def inspect(folder):
    plans=json.loads((folder/"film.json").read_text())
    result={}
    for rate,plan in plans.items():
        assert plan["valid"]
        root=folder/"blank/.engine/films"/plan["plan"]
        subjects={v:int(k) for k,v in json.loads((root/"ids.json").read_text())["objects"].items()
                  if v in ("sail","mantle")}
        rows=[]
        for frame,event in enumerate(plan["samples"]["rows"]):
            entry=measure(root,frame,subjects)
            assert entry["time"]==event["views"][0]["camera"]["takeTick"]
            rows.append(entry)
            if frame%9==8:
                print(rate,entry["subject"],frame,"depth",entry["depth_m"],
                      "motion",entry["p95Motion_px"],"gap",entry["gapPixels"],flush=True)
        assert len(rows)==27 and rows[17]["gapPixels"]>rows[0]["gapPixels"]+5
        result[rate]=rows
    (folder/"film-channels.json").write_text(json.dumps(result,indent=2)+"\n")
    for a,b in zip(result["24"],result["60"]):
        assert a["time"]==b["time"] and a["maskSha256"]==b["maskSha256"],(a,b)
        assert a["decoded"]==b["decoded"],(a["frame"],a["decoded"],b["decoded"])
    shadow=folder/"shadows.json"
    if shadow.exists():
        marks=json.loads(shadow.read_text())["rows"]
        assert len(marks)==27
        for a,b in zip(marks,result["24"]):
            assert a["time"]==b["time"] and a["added"]>500
    return result


if __name__=="__main__":
    inspect(Path(sys.argv[1]))
