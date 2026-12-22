"""An exact public render.sweep check for overlap, discard, depth and recovery."""
import argparse
import base64
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys

from gpu_fixture import Client, root, key, digest

# All faces cover the screen, nearer than the world. Depth one is the nearest. The first pass writes depth on its right
# quarter only. The second draws four overlapping layers, with one carrying
# no blend weight. The last two layers discard the right half.
SOURCE="""
struct In {
   @builtin(position) pos:vec4f,
   @location(0) @interpolate(flat) layer:u32,
}
@vertex fn vs_main(@builtin(vertex_index) i:u32, @builtin(instance_index) layer:u32)->In {
   let a=array<vec2f,3>(vec2f(-1.,-1.),vec2f(3.,-1.),vec2f(-1.,3.));
   return In(vec4f(a[i],DEPTH,1.),layer);
}
@fragment fn fs_main(f:In)->OESurface {
   let u=f.pos.x/oe.screen.x;
   BODY
}
"""

def definition():
    doc=json.loads((root/"tests/fixtures/extension-grid.data.json").read_bytes())
    def layer(name,n,depth,blend,body):
        src=SOURCE.replace('DEPTH','1.' if depth=='write' else '0.999999').replace('BODY',body)
        return dict(id=name,stage='draw',vertices=3,instances=n,depth=depth,blend=blend,bindings=[],source=src)
    occluder=layer("edge",1,"write","replace","""
        if u<.75{discard;}
        return OESurface(vec4f(.02,.08,.12,1.),vec4f(0.));""")
    planes=layer("layers",4,"test","alpha","""
        if u>=.5 && f.layer>=2u{discard;}
        if f.layer==0u{return OESurface(vec4f(0.),vec4f(0.));}
        return OESurface(vec4f(.26,.22,.04,.35),vec4f(0.));""")
    hidden=layer("empty",1,"test","add","""
        if f.pos.x>=0.{discard;}
        return OESurface(vec4f(.1),vec4f(0.));""")
    # One covered sample only. Repeated binary16 additions stop changing at
    # 2048, so an exact count must never be claimed on this presentation.
    saturated=layer("saturated",2050,"none","add","return OESurface(vec4f(.0001,.0001,.0001,.01),vec4f(0.));")
    saturated["source"]=saturated["source"].replace("a[i],",
        "vec2f(-1.,1.)+(a[i]+1.)*oe.screen.zw*vec2f(.75,-.75),")
    # A measured draw beyond the abbreviated 16-pass report must remain
    # inspectable even if every earlier pass belongs to this package.
    padding=[dict(hidden,id=f"noop{i}")for i in range(14)]
    doc["capabilities"]=["gpu.frame","gpu.render"]
    doc["gpu"]=dict(abi=1,budget=dict(bytes=400,invocations=0,vertices=18+2050*3+len(padding)*3),
        resources={},passes=[occluder,*padding,hidden,planes,saturated])
    return doc

def author(dest,engine):
    for ext in [".psy",".game.psy"]:
        (dest/("layers"+ext)).write_bytes((root/("tests/fixtures/extension-grid"+ext)).read_bytes())
    (dest/"layers.data.json").write_text(json.dumps(definition()))
    subprocess.run([sys.executable,"-B",root/"scripts/author.py",dest/"layers.psy","--preview",
        "--engine",engine,"--out",dest],cwd=root,check=True)

def artifact(c,ref):
    buf=bytearray()
    while True:
        value=c("artifact.read",id=ref["image"],offset=len(buf),bytes=262144)
        assert value["kind"]=="image/png" and value["offset"]==len(buf)
        buf.extend(base64.b64decode(value["data"],validate=True))
        if value.get("next") is None:break
    assert sha256(buf).hexdigest()==ref["sha256"]
    return bytes(buf)

def exercise(c,out,auth,profile,width,height):
    n=width*height
    def draw(mode=None):
        options={} if mode is None else dict(measureDraw=dict(plugin="resonance",**{"pass":mode}))
        test=c("render.sweep",build=auth["build"],requestKey=key(),profile=profile,resolution=[width,height],
            warmup=0,columns=1,series=[dict(samples=[dict(tick=1,camera="$game",label="Overlap")])],**options)
        return test["tiles"][0]
    proof=dict(profile=profile,width=width,height=height,rows=[])
    baseline=draw()
    assert not baseline.get("coverage")
    for mode in ["layers","edge","empty","saturated","layers",None]:
        row=draw(mode)
        assert row["digest"]==baseline["digest"] and row["sha256"]==baseline["sha256"]
        if not mode:
            assert not row.get("coverage")
            continue
        data=row["coverage"]
        package=next(p for p in row["passes"] if p["id"]=="resonance")
        assert package["truncated"] and len(package["passes"])==16
        target=next(p for p in package["passes"] if p["name"]=="plugin.resonance."+mode)
        assert target["executed"]
        assert data["frame"]==row["frame"] and data["tick"]==row["tick"]
        assert data["size"]==[width,height] and data["bytes"]==4*n
        a,b=data["depthPassed"],data["positiveWeight"]
        assert a["lowerBound"]==b["lowerBound"]==(mode=="saturated"),(a,b)
        if mode=="layers":
            assert a["bins"]==[n//4,0,n//4,0,n//2,0,0,0],a
            assert b["bins"]==[n//4,n//4,0,n//2,0,0,0,0],b
            assert a["bounds"]==[0,0,width*3//4,height] and a["peak"]==4
            assert a["fragments"]==5*n//2 and b["fragments"]==7*n//4
            assert a["overlap"]==3*n//4 and b["overlap"]==n//2
        elif mode=="saturated":
            assert a==b and a["pixels"]==a["saturated"]==1 and a["bounds"]==[0,0,1,1],a
            assert a["peak"]==a["fragments"]==data["saturation"]==2048,a
            assert a["bins"]==[n-1,0,0,0,0,0,0,1],a
        elif mode=="edge":
            assert a==b and a["pixels"]==n//4 and a["bounds"]==[width*3//4,0,width,height]
        else:
            assert a==b and a["fragments"]==0 and a["mean"] is None and a["bounds"] is None
        image=artifact(c,data)
        (out/f"{profile}-{mode}.png").write_bytes(image)
        proof["rows"].append(data)
    assert proof["rows"][0]["sha256"]==proof["rows"][-1]["sha256"]
    proof["color"]=baseline["sha256"]
    proof["digest"]=baseline["digest"]
    print(profile,width,height,"digest, color and fragment counts match",flush=True)
    return proof

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("output",type=Path)
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    p.add_argument("--reuse",action="store_true")
    args=p.parse_args()
    dest=args.output.resolve()
    dest.mkdir(parents=True,exist_ok=args.reuse)
    engine=args.engine.resolve()
    if not args.reuse:author(dest,engine)
    auth=json.loads((dest/"author.json").read_bytes())
    c=Client(engine,dest/"state")
    c.session=auth["session"]
    try:
        checks=[exercise(c,dest,auth,*spec) for spec in [("standard",260,144),("compact",1160,560)]]
        for tag in ("absent","bad id"):
            try:c("render.sweep",build=auth["build"],requestKey=key(),series=[dict(samples=[dict(tick=0,camera="$game",label="Invalid")])],
                resolution=[128,72],measureDraw={"plugin":"resonance","pass":tag})
            except RuntimeError as e:
                assert "draw pass" in str(e) or "measureDraw" in str(e),str(e)
            else:raise AssertionError("invalid selection accepted")
        assert c("session.attach")["revision"]==auth["revision"]
        data=dict(engine=digest(engine),build=auth["build"],revision=auth["revision"],checks=checks,refusals=2)
        (dest/"proof.json").write_text(json.dumps(data,indent=2)+"\n")
    finally:
        c("render.close")

if __name__=="__main__":main()
