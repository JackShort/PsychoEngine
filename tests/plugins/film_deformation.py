"""Measure deformation in actual film.render beauty and geometry OpenEXRs.

The independent decoder accepts only the review preset's single-part ZIP16
scanlines. Every reader checks the signed-off frame extent and digest.
"""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path
import subprocess
import struct
import sys
import zlib

from gpu_fixture import Client, root, record, key, digest


def read_exr(path, width, height, frame, plane, *, canonical=False):
    """Decode typed planar channels without an external EXR installation."""
    assert path.stat().st_size <= 8*1024*1024, path
    data=path.read_bytes()
    assert data[:8]==b'v/1\1\2\0\0\0', "expected single part OpenEXR"

    def string(buf,i):
        j=buf.index(0,i)
        return buf[i:j].decode("ascii"),j+1

    def word(buf,i=0):
        return struct.unpack_from("<I",buf,i)[0]

    attrs={}
    i=8
    while data[i]:
        name,i=string(data,i)
        _,i=string(data,i)
        n=word(data,i)
        assert n<=65536 and name not in attrs
        attrs[name]=data[i+4:i+4+n]
        i+=4+n
    i+=1
    if canonical:
        assert list(attrs)==sorted(attrs), "noncanonical OpenEXR header"
    assert attrs["name"].decode()==plane
    assert attrs["compression"]==b'\3' and attrs["lineOrder"]==b'\0'
    assert word(attrs["filmFrame"])==frame
    for field in ("dataWindow","displayWindow"):
        assert struct.unpack("<4i",attrs[field])==(0,0,width-1,height-1)
    count=(height+15)//16
    assert word(attrs["chunkCount"])==count
    offsets=struct.unpack_from(f"<{count}Q",data,i)
    channels=attrs["channels"]
    layout={}
    j=0
    while channels[j]:
        ch,j=string(channels,j)
        kind,_,sx,sy=struct.unpack_from("<4I",channels,j)
        assert kind in (0,1,2) and sx==sy==1 and ch not in layout
        layout[ch]=struct.Struct(f"<{width}"+("I","e","f")[kind])
        j+=16
    assert 1<=len(layout)<=4
    row_bytes=sum(v.size for v in layout.values())
    pixels={name:[] for name in layout}
    for block,start in enumerate(offsets):
        y,n=struct.unpack_from("<II",data,start)
        assert y==block*16 and 0<n<=row_bytes*16
        expected=min(16,height-y)*row_bytes
        raw=data[start+8:start+8+n]
        if len(raw)<expected:
            # Invert ZIP predictor before undoing the even/odd byte split.
            packed=bytearray(zlib.decompressobj().decompress(raw,expected+1))
            assert len(packed)==expected
            for k in range(1,len(packed)):
                packed[k]=(packed[k-1]+packed[k]-128)&255
            raw=bytearray(expected)
            raw[::2],raw[1::2]=packed[:expected//2],packed[expected//2:]
        assert len(raw)==expected
        offset=0
        for _ in range(min(16,height-y)):
            for name,row in layout.items():
                pixels[name].extend(row.unpack_from(raw,offset))
                offset+=row.size
        assert offset==expected
    assert all(len(v)==width*height and all(map(math.isfinite,v)) for v in pixels.values())
    return pixels
WIDTH,HEIGHT=320,180
FOV=50
F=HEIGHT/2/math.tan(math.radians(FOV/2))
DEPTH=4.8
PASSES=["normal","depth","motion","objectId","materialId"]


def timeline(fps,active):
    def shot(name,first,stop,tick,rate=1):
        return dict(id=name,range=[first,stop],startTick=tick,speed=rate,muteEvents=True,
                    tracks=dict(eye=[0.,1.25,5.],target=[0.,1.25,0.],focalMm=36*F/WIDTH))
    if fps==60:
        shots=[shot("rest",0,1,0,0)]
        if active:
            shots.extend([shot("run",1,4,0),shot("cut",4,5,3.5)])
    else:
        shots=[shot("stride",0,3,0)]
    return dict(version=1,title="Stream proof",sensorMm=36,aspect=[16,9],fps=[fps,1],shutter=0,shots=shots)


def render(c,folder,source,fps,label):
    active=label=="moved"
    build=source["build"]
    seq=timeline(fps,active)
    plan=c("film.plan",sequence=seq,build=build,revision=source["revision"],preset="review",
           width=WIDTH,height=HEIGHT,outputs=["png","exr"],passes=PASSES,spatial=1,
           temporal=1,warmup=1,requestKey=key())
    plan_id=plan["id"]
    print(label,fps,build,plan_id,flush=True)
    path=folder/"game"/plan["root"]
    if not (path/"manifest.json").is_file():
        job=c("film.render",plan=plan_id,requestKey=key())["id"]
        while True:
            state=c("job.wait",job=job,timeoutMs=60000)
            if state["state"] not in ["queued","running"]:break
        assert state["state"]=="succeeded",str(state)[:1200]
    verified=c("film.verify",plan=plan_id)
    assert verified["valid"],verified
    replay=c("film.replay",plan=plan_id,limit=0)
    assert replay["valid"] and replay["matchesPlan"],replay
    inspected=c("film.inspect",plan=plan_id,tileWidth=160)
    assert {"beauty",*PASSES}.issubset(inspected["channels"]),inspected["channels"]
    ids=json.loads((path/"ids.json").read_text())
    [object_id]=[int(k) for k,v in ids["objects"].items() if v=="panel"]
    frames=[]
    for frame in range(seq["shots"][-1]["range"][1]):
        row=json.loads((path/f"frames/{frame:06}.json").read_text())
        images={}
        hashes={}
        for channel in ["beauty",*PASSES]:
            name=("exr" if channel=="beauty" else f"passes/{channel}")+f"/{frame:06}.exr"
            file=path/name
            hashes[channel]=digest(file)
            assert hashes[channel]==row["files"][name]["sha256"]
            images[channel]=read_exr(file,WIDTH,HEIGHT,frame,channel)
        camera=row["sample"]["views"][0]["camera"]
        stats=observe(images,object_id,camera,label,frame,fps)
        decoded={}
        for name,channels in images.items():
            h=sha256()
            for ch,values in sorted(channels.items()):
                h.update(ch.encode("ascii"))
                h.update(struct.pack(f"<{len(values)}"+("I" if ch=="ID" else "f"),*values))
            decoded[name]=h.hexdigest()
        frames.append(dict(frame=frame,hashes=hashes,decoded=decoded,**stats))
        print(" frame",frame,"source",stats["source"],"pixels",stats["pixels"],
              "centerX",stats.get("cx"),"motion",stats.get("motion"),flush=True)
    return dict(plan=plan_id,build=build,verified=True,fps=fps,frames=frames,
                manifestSha256=digest(path/"manifest.json"),
                replayed=replay["compared"],objectId=object_id)


def observe(images,tag,camera,label,frame,fps):
    depth=images["depth"]["Z"]
    ids=images["objectId"]["ID"]
    mask=[i for i,id in enumerate(ids) if id==tag]
    front=[i for i in mask if abs(depth[i]-DEPTH)<.03]
    x=[i%WIDTH+.5 for i in front]
    y=[i//WIDTH+.5 for i in front]
    result=dict(tick=camera["tick"],source=camera["takeTick"],alpha=camera["alpha"],
                fov=camera["fov"],pixels=len(mask),front=len(front),center=ids[(HEIGHT//2)*WIDTH+WIDTH//2])
    assert abs(result["fov"]-FOV)<1e-6
    assert camera["eye"]==[0.,1.25,5.] and camera["target"]==[0.,1.25,0.]
    if label in ("base","removed"):
        assert not mask, (label,result)
        return result
    assert front and len(front)>=5000,result
    index=int(sum(y)/len(y))*WIDTH+int(sum(x)/len(x))
    result.update(cx=sum(x)/len(x),cy=sum(y)/len(y),bbox=[min(x),min(y),max(x),max(y)])
    assert ids[index]==tag and all(images["beauty"]["A"][i]==1. for i in front)
    # A surface without a material layer comes after the 64 built-in kinds and
    # all 248 layers. The pass adds one, so zero means no surface.
    assert all(images["materialId"]["ID"][i]==64+248+1 for i in front)
    for k,channels in [("beauty","RGB"),("normal","XYZ"),("motion","XY")]:
        result[k]=[images[k][q][index] for q in channels]
    result.update(depth=depth[index],material=images["materialId"]["ID"][index])
    # Derive expectations independently from half a metre per source tick,
    # vertical field of view and known front-face depth.
    moved=label=="moved"
    tick=([0.,.5,1.5,2.5,4.] if fps==60 else [1.25,3.75,6.25])[frame]
    assert abs(result["source"]-tick)<1e-7
    assert result["tick"]==math.ceil(tick) and result["alpha"]==1+tick-math.ceil(tick)
    cx=WIDTH*.5+.5*tick*F/DEPTH
    cy=HEIGHT*.5
    cut=(frame in (0,1,4) if fps==60 else frame==0)
    dx=0. if cut else .5*(60/fps)*F/DEPTH
    expected=(.6,0.,.8) if moved else (0.,0.,1.)
    errors=dict(center=math.dist([cx,cy],[result["cx"],result["cy"]]),
        depth=max(abs(depth[i]-DEPTH) for i in front),
        normal=max(math.dist([images["normal"][k][i] for k in "XYZ"],expected) for i in front),
        motion=max(math.hypot(images["motion"]["X"][i]-dx,images["motion"]["Y"][i]) for i in front))
    result.update(cut=cut,expectedMotion=dx,maxError=errors)
    assert errors["center"]<=.5 and errors["normal"]<.003 and errors["depth"]<.01,result
    assert errors["motion"]<(.001 if cut else .09),result
    assert result["beauty"][0]>result["beauty"][1]>result["beauty"][2]>0
    assert (result["center"]==tag)==(abs(cx-WIDTH*.5)<.8*F/DEPTH)
    return result


def verify(folder,engine):
    document=json.loads((folder/"deformation.json").read_text())
    c=Client(engine,folder/"state")
    c.env.pop("ENGINE_SOCKET",None)
    c.session=document["session"]
    cases={}
    for label,fps in [("moved",60),("moved",24),("reference",60),("base",60),("removed",60)]:
        cases[f"{label}{fps}"]=render(c,folder,document["builds"][label],fps,label)
    def first(case):
        return cases[case+"60"]["frames"][0]["decoded"]
    assert first("base")==first("removed")
    for channel,value in first("reference").items():
        assert (value==first("moved")[channel])==(channel not in ("beauty","normal")),channel
    record(folder/"films.json",dict(cases=cases,engineSha256=digest(engine),width=WIDTH,height=HEIGHT,
           authorHostSha256=document["engineSha256"],
           playerSha256=document["builds"]["moved"]["playerSha256"]))
    return cases


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder",type=Path)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    args=parser.parse_args()
    folder,engine=args.folder.resolve(),args.engine.resolve()
    if not (folder/"deformation.json").is_file():
        subprocess.run([sys.executable,"-B",root/"tests/plugins/gpu-deformation.py",folder,"--engine",engine],
                       check=True,cwd=root)
    verify(folder,engine)
