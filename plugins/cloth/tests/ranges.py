"""Installed guest checks for indexed draws and ordinary model overlays."""
from copy import deepcopy
from pathlib import Path
from tempfile import TemporaryDirectory
import struct

from verify import add, guestbuild
from numerics import actor, probe
from curves import refine
from fabric import prepare
from example import sheet


def bound(asset,overlay=0):
    panel=deepcopy(asset)
    data=panel["records"]
    data["Surface"]["overlay"]=overlay
    n=data["Render"]["vertices"]
    data["Scatter"]=dict(slot=0,count=n,map=list(range(n))+[0xffffffff]*(512-n))
    return panel


def run(p):
    # 32 exact triangles, 36 with a partial group, and 288 mapped to 32.
    regular=prepare(sheet(4,4))
    partial=prepare(sheet(3,6))
    dense=refine(regular,segments=3)
    assert dense["records"]["Render"]["triangles"]==288
    def commands(entries):
        info=probe(p,entries,2,[])
        rows=info["channels"]["drawRanges"]
        count=rows["used"]//4
        assert rows["used"]==count*4
        assert len(rows["preview"])>=rows["used"]
        return list(struct.unpack(f"<{count}I",bytes(rows["preview"][:4*count]))),info
    for model,groups in ((regular,1),(partial,2),(dense,9)):
        assert commands([actor(model)])[0]==list(range(groups))
        assert commands([actor(bound(model))])[0]==[]
    for mode in (1,2,3,4,5):
        expected=1 if mode in (2,5) else 9
        assert commands([actor(bound(dense,mode))])[0]==list(range(expected))
    linked=actor(bound(dense),name="bound")
    free=actor(partial,name="free")
    values,info=commands([linked,free])
    packet=struct.unpack_from("<I",bytes(info["channels"]["scatterMap"]["preview"]),4)[0]
    assert packet in (0,1)
    offset=(1-packet)<<8
    assert values==[offset,offset+1]
    other=commands([free,linked])
    assert values==other[0] and info["stateDigest"]==other[1]["stateDigest"]
    asleep=deepcopy(free)
    asleep["components"]["Surface"]["active"]=False
    assert commands([asleep,linked])[0]==[]
    hidden=deepcopy(linked)
    hidden["components"]["Surface"]["active"]=False
    assert commands([free,hidden])[0]==[0,1]
    return dict(exact=1,partial=2,dense=9,linked=0,mixed=values,peak=info["peak"])


if __name__=="__main__":
    with TemporaryDirectory() as tmp:
        p=guestbuild.Project(Path(tmp))
        add(p,p.base,"install")
        print(p.call("plugin.package.list")["lock"]["cloth"]["sha256"],run(p))
