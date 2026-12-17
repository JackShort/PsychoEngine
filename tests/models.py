"""Public model authoring, preparation, replacement and optional WebGPU proof."""
import argparse
import base64
import colorsys
import json
import subprocess
import sys
import tempfile
import time
import uuid
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from author import Client, root


def asset(key, kind, color, bend):
    return dict(id=key, geometry=dict(kind=kind, color=color, size=[1.7, 3.4, 1.7],
                translation=[0, 1.7, 0], segments=24, bevel=0.14, metallic=0.34, roughness=0.28),
                author="Engine tests", license="Local fixture", distribute=True,
                settings=dict(rig=dict(type="custom", testPose=False, joints=[
                    dict(name="base", position=[0, 0, 0]),
                    dict(name="middle", parent="base", position=[0, 1.6, 0]),
                    dict(name="tip", parent="middle", position=[0, 2.6, 0], tip=[0, 3.4, 0])
                ]), animations=[dict(name="turn", channels=[
                    dict(node="middle", path="rotation", times=[0, 0.8, 1.6],
                         values=[[0, 0, 0, 1], [0, 0, bend, 1], [0, 0, 0, 1]])])],
                markers=dict(turn=[dict(time=0.8, name="apex")]),
                topology="rebuild", uv=dict(mode="atlas", padding=3, bake=True),
                triangles=2700, coarseTriangles=180, threshold=56))


def author(client, out):
    project=out/"fixture"
    client("project.create", path=str(project), template="blank", requestKey="create")
    session=client("session.open", project=str(project), requestKey="open")
    client.session=session["session"]
    # A private two-by-two TGA fixture exercises mixed 64 and 256 pixel startup
    # levels without relying on a marketplace source or a separate image tool.
    surface=project/"assets"/"tile.tga"
    surface.parent.mkdir(parents=True,exist_ok=True)
    surface.write_bytes(bytes.fromhex("000002000000000000000000020002001820 736454 51453b 51453b 736454"))
    tile=client("asset.import",id="plinth",path=str(surface),settings=dict(kind="surface",slot=12),
                author="Engine tests",license="Local fixture",distribute=True,
                base=client("session.attach")["revision"],requestKey="tile")
    assert tile["details"]["report"]["levels"]==[64,256,512]
    request=dict(source="""
      const a=await call("models.prepare",{...ctx.input.first,base:ctx.revision,requestKey:"one"})
      const b=await call("models.prepare",{...ctx.input.second,base:a.revision,requestKey:"two"})
      const pose=await call("models.pose",{revision:b.revision,id:"display",clip:"turn",seconds:0.8,table:"bones"})
      return {first:a.details.digest,second:b.details.digest,revision:b.revision,
        variants:a.details.report.preparation.variants,uv:b.details.report.preparation.uv,
        tip:pose.rows[2].position}
    """,input=dict(first=asset("display","capsule","#ec4d2b",0.23),
                   second=asset("donor","box","#148ede",-0.36)),requestKey="prepare")
    report=client("script.run",**request)
    assert client("script.run",**request)==report
    r=report["result"]
    assert r["first"]!=r["second"] and abs(r["tip"][0])>0.1
    for lod in ("coarse","fine"):
        assert r["uv"][lod]["overlapPairs"]==0
        assert r["variants"][lod]["deformation"]["available"]
    # The same immutable sample through the MCP adapter.
    rpc={"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "name":"models_pose","arguments":dict(session=client.session,revision=r["revision"],
             id="display",clip="turn",seconds=0.8,table="bones")}}
    mcp=subprocess.run([client.binary,"mcp","--tools","models"],env=client.env,cwd=root,
                       input=json.dumps(rpc)+"\n",text=True,capture_output=True,timeout=30,check=True)
    bones=json.loads(mcp.stdout)["result"]["structuredContent"]
    assert bones["total"]==3 and bones["rows"][2]["position"]==r["tip"]
    ops=[
        dict(op="game.set",field="play",value=dict(state=dict(steps=0))),
        dict(op="script.set",id="game",source="function step(f){return {state:{steps:f.tick}}} return {step}"),
        dict(op="component.set",entity="camera",component="Transform",value={"translation":[2.4,2.2,6.2]}),
        dict(op="component.set",entity="camera",component="Camera",value={"target":[0,1.65,0],"fov":43}),
        dict(op="create",id="base",components={"Visual":{"kind":"box","size":[2.2,0.18,2.2],
             "translation":[0,-0.04,0],"bevel":0.14,"material":"plinth","repeat":4}}),
        dict(op="create",id="subject",components={"Driver":{},"Visual":{"kind":"model","asset":"display","clip":"turn"}})
    ]
    before=client("scene.patch",base=r["revision"],ops=ops,requestKey="scene")["revision"]
    sample=client("run.start",revision=before,requestKey="start")
    step=client("run.step",run=sample["run"],expectedTick=0,ticks=45,requestKey="step")
    options=dict(id="display",replacement="donor")
    review=client("models.compatibility",revision=before,**options)
    assert review["compatible"] and review["nextDigest"]==r["second"],review
    client("models.replace",base=before,dryRun=True,**options)
    assert client("session.attach")["revision"]==before
    after=client("models.replace",base=before,requestKey="patch",**options)["revision"]
    swap=client("run.reload",run=sample["run"],expectedTick=45,revision=after,requestKey="reload")
    assert swap["digest"]==step["digest"]
    assert client("models.inspect",id="display")["digest"]==r["second"]
    rollback=client("revision.revert",base=after,revision=after,requestKey="undo")
    assert client("models.inspect",id="display")["digest"]==r["first"]
    restored=client("run.reload",run=sample["run"],expectedTick=45,revision=rollback["revision"],requestKey="restore")
    assert restored["digest"]==step["digest"]
    return dict(session=client.session,old=before,new=after,original=r["first"],replacement=r["second"],
                restored=rollback["revision"],digest=step["digest"])


def build(client,summary):
    for name in ("old","new"):
        job=client("build.create",revision=summary[name],requestKey="build-"+name)["id"]
        status=client("job.wait",job=job,timeoutMs=90000)
        assert status["state"]=="succeeded",status
        summary[name+"Build"]=status["result"]["build"]
    match=dict(fromBuild=summary["oldBuild"],build=summary["newBuild"])
    report=client("models.preflight",**match)
    assert report["compatible"] and report["changed"][0]["id"]=="display",report


def save_capture(client,out,label,data):
    (out/(label+".json")).write_text(json.dumps(data,indent=2))
    descriptor=data["artifact"]
    offset=0
    with (out/(label+".png")).open("wb")as fp:
        while offset is not None:
            chunk=client("artifact.read",id=descriptor["id"],offset=offset,bytes=262144)
            fp.write(base64.b64decode(chunk["data"]))
            offset=chunk["next"]
    assert (out/(label+".png")).stat().st_size==descriptor["bytes"]


def browser(client,out,summary):
    nonce=str(uuid.uuid4())
    def call(op,key,**params):
        return client(op,requestKey=nonce+"-"+key,**params)
    def rejected(op,key,contains,**params):
        try:
            call(op,key,**params)
        except RuntimeError as exc:
            assert contains in str(exc),exc
            return
        raise AssertionError("unexpectedly accepted "+op)
    current=summary["oldBuild"]
    target=summary["newBuild"]
    instance=call("runtime.open","open",build=current,controls=True,width=820,height=540)["instance"]
    try:
        read=call("runtime.attach","read",instance=instance)["attachment"]
        control=call("runtime.attach","write",instance=instance,access="control")["attachment"]
        def capture(label,model):
            deadline=time.monotonic()+12
            while True:
                state=client("runtime.query",attachment=read,parts=["renderer","memory"])
                geometry=state["renderer"]["geometry"]
                maps=state["renderer"]["materials"]
                if geometry["visuals"]["partsFine"]>0 and maps[0]>=256 and maps[12]>=256:
                    break
                assert time.monotonic()<deadline,state["renderer"]
                time.sleep(0.04)
            assert state["modelBuild"]==model,state
            assert state["memory"]["streaming"]["errors"]==[]
            compact=client("runtime.query",attachment=read,parts=["memory"])
            assert compact["modelBuild"]==model and "renderer" not in compact
            data=call("runtime.capture",label,attachment=read,parts=["renderer","gameplay","entities"])
            assert data["modelBuild"]==model
            assert data["renderer"]["geometry"]["modelGeneration"]==dict(initial=0,changed=1,restored=2)[label]
            save_capture(client,out,label,data)
            return data
        plan=dict(fromBuild=current,build=target)
        rejected("models.swap","read-only","runtime_read_only",attachment=read,**plan)
        rejected("models.swap","stale","tick mismatch",attachment=control,expectedTick=700000,**plan)
        call("runtime.input","play",attachment=control,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=520)])
        first=capture("initial",current)
        accepted=call("models.swap","live",attachment=control,**plan)
        assert call("models.swap","live",attachment=control,**plan)==accepted
        assert accepted["modelGeneration"]==1 and accepted["modelBuild"]==target
        assert "indirectLighting" in accepted["invalidated"]
        changed=capture("changed",target)
        rejected("models.swap","out-of-date","Model build mismatch",attachment=control,**plan)
        undone=call("models.swap","back",attachment=control,**accepted["rollback"])
        assert undone["modelGeneration"]==2 and undone["modelBuild"]==current
        restored=capture("restored",current)
        ticks=[x["stamp"]["tick"] for x in (first,changed,restored)]
        assert 0<ticks[0]<=accepted["tick"]<=ticks[1]<=undone["tick"]<=ticks[2],ticks
        for data in (first,changed,restored):
            assert any(e["id"]=="subject" for e in data["entities"]["rows"])
        assert first["artifact"]["digest"]!=changed["artifact"]["digest"]
        summary["live"]=dict(ticks=ticks,swap=accepted,rollback=undone)
    finally:
        call("runtime.close","close",instance=instance)


def author_bank(client,out):
    """Forty distinct material layers and geometry pages, three copies each."""
    project=out/"bank"
    client("project.create",path=str(project),template="blank",requestKey="create-bank")
    session=client("session.open",project=str(project),requestKey="open-bank")
    client.session=session["session"]
    ops=[
        dict(op="game.set",field="play",value=dict(state=dict(steps=0))),
        dict(op="script.set",id="game",source="function step(f){return {state:{steps:f.tick}}} return {step}"),
        dict(op="component.set",entity="camera",component="Transform",value={"translation":[0,6.15,19]}),
        dict(op="component.set",entity="camera",component="Camera",value={"target":[0,6.15,0],"fov":41})
    ]
    sources=[]
    for index in range(40):
        name="swatch-"+str(index)
        kind=("capsule","box","sphere","torus","cylinder")[index%5]
        rgb=colorsys.hsv_to_rgb((index*0.618034)%1,0.75,0.98)
        geometry=dict(kind=kind,color="#"+"".join(f"{round(v*255):02x}" for v in rgb),
                      segments=22+(index%7),bevel=0.12,roughness=0.23+0.065*(index//5),
                      metallic=0.095*(index//5),size=[1.07,1.25,1.07])
        settings=dict(triangles=1600,coarseTriangles=48,threshold=20,uv=dict(padding=2,bake=True))
        visual=dict(kind="model",asset=name)
        if kind=="torus":
            visual["rotation"]=[0.5,0,0,0.8660254]
        if kind=="capsule":
            settings["rig"]=dict(type="chain",segments=4)
            visual["clip"]="rig-check"
        sources.append(dict(id=name,geometry=geometry,author="Engine tests",license="Local fixture",
                            distribute=True,settings=settings))
        for k in range(3):
            x=(index%5+5*k-7)*1.36
            y=0.85+(index//5)*1.51
            ops.append(dict(op="create",id=f"copy-{index}-{k}",
                            components=dict(Transform=dict(translation=[x,y,0]),Visual=visual)))
    for first in range(0,len(sources),8):
        response=client("script.run",source="""
            let revision=ctx.revision
            for(const asset of ctx.input.items){
                const result=await call("models.prepare",{...asset,base:revision,requestKey:asset.id})
                revision=result.revision
            }
            return revision
        """,input=dict(items=sources[first:first+8]),requestKey="group-"+str(first))
    revision=client("scene.patch",base=response["result"],ops=ops,requestKey="add-bank")["revision"]
    return dict(session=client.session,revision=revision)


def bank(client,out,args):
    saved=out/"bank.json"
    if args.resume:
        summary=json.loads(saved.read_text())
        client.session=summary["session"]
    else:
        summary=author_bank(client,out)
        saved.write_text(json.dumps(summary,indent=2))
    if (args.build or args.browser) and "build" not in summary:
        job=client("build.create",revision=summary["revision"],requestKey="build-bank")["id"]
        status=client("job.wait",job=job,timeoutMs=90000)
        assert status["state"]=="succeeded",status
        summary["build"]=status["result"]["build"]
        saved.write_text(json.dumps(summary,indent=2))
    if not args.browser:
        return summary
    nonce=str(uuid.uuid4())
    instance=client("runtime.open",build=summary["build"],controls=True,width=1040,height=680,
                    requestKey=nonce+"-open")["instance"]
    try:
        read=client("runtime.attach",instance=instance,requestKey=nonce+"-read")["attachment"]
        write=client("runtime.attach",instance=instance,access="control",requestKey=nonce+"-write")["attachment"]
        client("runtime.input",attachment=write,requestKey=nonce+"-play",
               actions=[dict(type="press",key="Enter")])
        deadline=time.monotonic()+40
        while True:
            state=client("runtime.query",attachment=read,parts=["renderer","memory"])
            view=state["renderer"]
            visual=view["geometry"]["visuals"]
            if sum(n>=256 for n in view["materials"])==40 and visual["partsFine"]==120:
                break
            assert time.monotonic()<deadline,(visual,view["materials"],state["memory"]["streaming"])
            time.sleep(0.12)
        data=client("runtime.capture",attachment=read,requestKey=nonce+"-proof",parts=["renderer","passes","memory"])
        save_capture(client,out,"bank-frame",data)
        visual=data["renderer"]["geometry"]["visuals"]
        assert visual["draws"]==visual["models"]==40,visual
        assert visual["visible"]==visual["entities"]==visual["partsFine"]==120,visual
        assert visual["skinnedParts"]==24 and visual["missingClips"]==0,visual
        assert data["memory"]["streaming"]["errors"]==[]
        summary.update(visuals=visual,materials=data["renderer"]["materials"][:40],
                       estimatedBytes=data["renderer"]["memoryEstimate"])
        saved.write_text(json.dumps(summary,indent=2))
        return summary
    finally:
        client("runtime.close",instance=instance,requestKey=nonce+"-close")


if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--out",type=Path)
    parser.add_argument("--build",action="store_true")
    parser.add_argument("--browser",action="store_true")
    parser.add_argument("--bank",action="store_true",help="Load 40 unique textured models and 120 placements")
    parser.add_argument("--resume",action="store_true")
    args=parser.parse_args()
    out=args.out.resolve() if args.out else Path(tempfile.mkdtemp(prefix="models-",dir=root/"target"))
    out.mkdir(parents=True,exist_ok=True)
    client=Client(args.engine.resolve(),out/"sessions")
    client.env.pop("ENGINE_SOCKET",None)
    if args.bank:
        print(json.dumps({"output":str(out),**bank(client,out,args)},indent=2))
        sys.exit(0)
    saved=out/"models.json"
    if args.resume:
        summary=json.loads(saved.read_text())
        client.session=summary["session"]
    else:
        summary=author(client,out)
        saved.write_text(json.dumps(summary,indent=2))
    if args.build or args.browser:
        if not summary.get("newBuild"):
            build(client,summary)
            saved.write_text(json.dumps(summary,indent=2))
    if args.browser:
        browser(client,out,summary)
        saved.write_text(json.dumps(summary,indent=2))
    print(json.dumps({"output":str(out),**summary},indent=2))
