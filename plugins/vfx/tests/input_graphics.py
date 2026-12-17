"""Change project GPU products on an attached game and read the actual buffers.

The paired asset has a 60-vertex spindle and a masked flipbook. The second
revision omits both products and uses the package's 48-vertex fallback.
The script, graph, code, assets and camera are identical in the two builds.
"""
import argparse
import base64
from hashlib import sha256
import json
from pathlib import Path
import time

from graphics import fixture,assets
from project import PLUGIN,Project,artifact_bytes,build,key,with_libraries,write
from authoring import refusal


def prepare(p):
    c=p.client
    art=assets(p)
    effect=fixture(art)
    answer=c("script.run",source=with_libraries(PLUGIN/"examples/graphics.psy"),
             input=dict(effect=effect,files=art["files"],
                        gameplay=(PLUGIN/"examples/graphics.game.psy").read_text()),
             requestKey=key())["result"]
    p.rev=answer["revision"]
    props=c("plugin.inspect")
    pair=build(c,p.path,p.rev,props)
    previous=c("plugin.documents",document="paired")["rows"][0]
    del effect["graphics"]
    plan=p.cook("validate",dict(effect=effect))
    p.bind(plan,previous["digest"])
    default=build(c,p.path,p.rev,props)
    def review(frm,to):
        obj=c("plugin.preflight",id="vfx",fromBuild=frm["build"],build=to["build"])
        assert obj["compatible"] and obj["review"]["strategy"]=="migrate",obj
        return obj["review"]
    forward=review(pair,default)
    reverse=review(default,pair)
    assert forward["bufferBytes"]==0 and reverse["bufferBytes"]==1952+943232
    assert reverse["buffers"]==["atlas","forms"]
    assert forward["target"]==reverse["change"]["expected"]
    assert pair["playerSha256"]==default["playerSha256"]
    return write(p.out/"graphics-swap.json",dict(pair=pair,default=default,forward=forward,reverse=reverse))


def check(p,profile,override=False):
    c=p.client
    case=json.loads((p.out/"graphics-swap.json").read_bytes())
    before,after=case["pair"]["build"],case["default"]["build"]
    def config(which):
        meta=case[which]
        data=(p.path/".engine/builds"/meta["build"]/meta["client"]/"world.json").read_bytes()
        play=json.loads(data)["game"]["play"]
        return play["pluginInputs"]["vfx"]
    project=config("pair")
    buffers={k:base64.b64decode(s,validate=True) for k,s in project["buffers"].items()}
    assert len(buffers["atlas"])==943232
    # Probe both ends and the body of the image. Looking only at the
    # leading bytes would miss an upload with a correct header and no texels.
    slices=[("forms",0,1952),("atlas",0,80),("atlas",421000,3584),("atlas",943232-256,256)]
    gpu=[dict(plugin="vfx",resource=k,x=x,y=0,width=n,height=1) for k,x,n in slices]
    def act(op,**args):return c("runtime."+op,requestKey=key(),**args)
    size=(640,360) if profile=="compact" else (960,540)
    if override:
        size=(960,540) if profile=="compact" else (640,360)
        refusal(lambda:act("open",build=before,profile="invalid"),"standard or compact")
    inst=act("open",build=before,controls=True,width=size[0],height=size[1],
             **(dict(profile=profile) if override else {}))["instance"]
    results=[]
    def wait_for(reader,controller,n):
        for _ in range(20):
            row=c("runtime.query",attachment=reader,parts=["gameplay"])
            if row["stamp"]["tick"]>=n:return
            time.sleep(.08)
        raise AssertionError(("game stalled",row["stamp"]))
    def observe(reader,tag,which):
        app=case[which]
        result=act("capture",attachment=reader,parts=["renderer","camera"],gpuRanges=gpu)
        assert result["instance"]==inst and result["build"]==before
        stamp=result["stamp"]
        assert stamp.get("inputBuild",before)==app["build"]
        if override:
            meta=result["artifact"]["metadata"]
            assert meta["inputBuild"]==app["build"] and meta["inputRevision"]==app["revision"]
            assert result["artifact"]["revision"]==case["pair"]["revision"]
            assert meta["frame"]==stamp["frame"] and meta["gpuFrame"]==stamp["gpuFrame"]
        assert result["renderer"]["profile"]==profile
        report=result["renderer"]["extensions"]
        assert report["tick"]==stamp["tick"] and report["frame"]==stamp["gpuFrame"]
        package=next(row for row in report["packages"] if row["id"]=="vfx")
        assert config(which)["digest"]==package["inputDigest"]
        mesh=next(v for v in package["passes"] if v["name"].endswith(".mesh"))
        signed=which=="default"
        assert mesh["verticesPerInstance"]==(48 if signed else 60) and mesh["submittedVertices"]>0,mesh
        products={r["id"]:r["initial"] for r in package["resources"] if r["id"] in buffers}
        assert len(products)==2
        assert all(x["origin"]==("package" if signed else "project") for x in products.values())
        hashes=[]
        assert len(slices)==len(result["gpuRanges"])
        for bound,view in zip(slices,result["gpuRanges"]):
            name,offset,size=bound
            assert view.get("bytes")==size and stamp["gpuFrame"]==view["gpuFrame"],view.get("unavailable")
            data=base64.b64decode(view["data"],validate=True)
            if not signed:assert data==buffers[name][offset:offset+size],(name,offset)
            hashes.append(sha256(data).hexdigest())
        path=p.out/profile/(tag+".png")
        path.parent.mkdir(parents=True,exist_ok=True)
        image=artifact_bytes(c,result["artifact"]["id"])
        path.write_bytes(image)
        row=dict(tick=stamp["tick"],frame=stamp["frame"],gpuFrame=stamp["gpuFrame"],
                 build=app["build"],revision=app["revision"],capture=result["artifact"]["metadata"],
                 input=package["inputDigest"],vertices=mesh["verticesPerInstance"],
                 submitted=mesh["submittedVertices"],initial=products,resetTick=package["inputResetTick"],
                 resets=report["resets"],hashes=hashes,image=sha256(image).hexdigest())
        results.append(row)
        print("Read",profile,tag,row["tick"],row["vertices"],row["hashes"][0][:10],flush=True)
        return row
    try:
        reader=act("attach",instance=inst)["attachment"]
        ctrl=act("attach",instance=inst,access="control")["attachment"]
        act("input",attachment=ctrl,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=480)])
        wait_for(reader,ctrl,10)
        a=observe(reader,"project","pair")
        req=dict(id="vfx",attachment=ctrl,fromBuild=before,build=after,requestKey=key())
        denied=refusal(lambda:c("plugin.swap",**dict(req,attachment=reader,requestKey=key())),"runtime_read_only")
        first=c("plugin.swap",**req)
        assert c("plugin.swap",**req)==first
        assert first["receipt"]["key"]==c.prefix+req["requestKey"]
        assert first["epoch"]["input"]["review"]==case["forward"]
        wait_for(reader,ctrl,first["tick"]+4)
        b=observe(reader,"fallback","default")
        second=c("plugin.swap",**first["rollback"],attachment=ctrl,requestKey=key())
        assert second["epoch"]["input"]["review"]==case["reverse"]
        wait_for(reader,ctrl,second["tick"]+4)
        d=observe(reader,"restored","pair")
        assert a["hashes"]==d["hashes"] and b["hashes"][0]!=a["hashes"][0]
        assert b["hashes"][2]!=a["hashes"][2] and a["image"]!=b["image"]
        assert a["tick"]<=first["tick"]<b["tick"]<=second["tick"]<d["tick"]
        assert a["resets"]==b["resets"]==d["resets"]
        assert first["tick"]<=b["resetTick"]<=b["tick"]
        assert second["tick"]<=d["resetTick"]<=d["tick"]
        write(p.out/profile/"report.json",dict(instance=inst,profile=profile,override=override,size=size,release=p.release,
            player=case["pair"]["playerSha256"],snapshots=results,denial=denied,
            first=first["epoch"],reverse=second["epoch"],slices=slices))
    finally:
        act("close",instance=inst)


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("package",type=Path)
    cli.add_argument("out",type=Path)
    cli.add_argument("action",choices=["prepare","standard","compact"])
    cli.add_argument("--engine")
    cli.add_argument("--profile-lock",action="store_true")
    args=cli.parse_args()
    p=Project(args.package,args.out,args.engine)
    if args.action=="prepare":prepare(p)
    else:check(p,args.action,args.profile_lock)
