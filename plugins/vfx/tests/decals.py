"""Install VFX and exercise project decal policies through the public CLI and Psychoscript."""
from pathlib import Path
import argparse
import copy
import hashlib
import json
from project import Project, PLUGIN, artifact_bytes, build, key, write, with_libraries

def read(path):
    return json.loads(path.read_bytes())

def export(p,metrics):
    if not (p.out/"author.json").exists():
        sealed=build(p.client,p.path,p.rev,metrics)
        dist="dist/"+sealed["build"]
        p.client("export.web",build=sealed["build"],path=dist,requestKey=key())
        estimate=next(x for x in metrics["plugins"] if x["id"]=="vfx")["gpu"]["estimate"]
        write(p.out/"author.json",dict(**sealed,export=str(p.path/dist),release=p.release,estimate=estimate))
    author=read(p.out/"author.json")
    print("Build",author["build"],flush=True)
    assert author["release"]==p.release and author["revision"]==p.rev
    return author

def controls(args):
    """Prepare two optional control exports with no policy product at all."""
    pair={}
    for label,pkg in [("baseline",args.baseline),("plain",args.package)]:
        p=Project(pkg,args.out/f"control-{label}",args.engine)
        c=p.client
        stage=p.out/"scene.json"
        if not stage.exists():
            scene=c("script.run",source=with_libraries(PLUGIN/"tests/decals.psy"),
                    input=dict(bare=True),requestKey=key())["result"]
            write(stage,scene)
            p.rev=scene["revision"]
        scene=read(stage)
        assert scene["revision"]==p.rev and not scene["graphics"]
        assert len(scene["effect"]["emitters"])==1
        author=export(p,c("plugin.inspect",revision=p.rev))
        graph=read(Path(pkg)/"plugin.json")["wasm"]["manifest"]["gpu"]
        table="surfaces" in graph["resources"]
        variant=graph.get("productVariant")
        if label=="plain":
            assert table and variant["product"]=="surfaces" and variant["version"]==1
        else:
            assert variant is None, "Use the earlier VFX 0.9 or 0.10 release as the control"
        # Admission estimates retain the complete graph. The exported immutable
        # input has no policy product, so the new variant should not need the image.
        assert author["estimate"].get("materialIdBytesPerPixel",0)==(4 if table else 0)
        world=read(Path(author["export"])/author["client"]/"world.json")
        source=world["game"]["play"]["pluginInputs"]["vfx"]
        assert "surfaces" not in source.get("buffers",{})
        expected=dict(surfaces=table,materialImage=table and variant is None)
        run=c("run.start",build=author["build"],seat=0,requestKey=key())["run"]
        tick=0
        try:
            step=c("run.step",run=run,expectedTick=tick,ticks=15,requestKey=key())
            tick=step["tick"]
            seed=c("run.recording",run=run)["recording"]["seed"]
            pair[label]=dict(**author,source=scene["digest"],tick=tick,digest=step["digest"],seed=seed,expected=expected)
        finally:
            c("run.stop",run=run,expectedTick=tick,requestKey=key())
    assert pair["baseline"]["source"]==pair["plain"]["source"]
    assert pair["baseline"]["playerSha256"]==pair["plain"]["playerSha256"]
    assert pair["baseline"]["digest"]==pair["plain"]["digest"]
    write(args.out/"controls.json",pair)

def pressure(args):
    """Use the previous package, then both controls on this package. No renderer."""
    measurements=[]
    for label,pkg in [("baseline",args.baseline),("plain",args.package),("filtered",args.package)]:
        p=Project(pkg,args.out/f"burst-{label}",args.engine)
        emitters=[]
        for i in range(16):
            render=dict(type="decal")
            if label=="filtered":
                render["materialFilter"]=dict(version=1,mode=["allow","deny"][i%2],
                    ids=[2,7,9,10,45,193,2147483649,4294967295])
            emitters.append(dict(id=f"ring{i}",capacity=128,render=[render],
                spawn=dict(bursts=[dict(time=0,count=128)]),init=dict(life=1)))
        effect=dict(schema=1,id="chalk",emitters=emitters)
        plan=p.cook("create",dict(effect=effect))
        assert ("surfaces" in plan["files"])==(label=="filtered")
        config=artifact_bytes(p.client,plan["files"]["config"]["id"])
        setup=p.out/"setup.json"
        if not setup.exists():
            write(setup,p.bind(plan))
        assert read(setup)["revision"]==p.rev
        calls=[dict(tick=1,method="play",args=dict(request=1,seed=7))]
        guest=p.client("plugin.run",id="vfx",case=dict(ticks=3,calls=calls))["report"]
        write(p.out/"guest.json",guest)
        assert guest["methods"][0]["result"]["status"]==1
        channels={k:{f:v[f] for f in ("used","digest")} for k,v in guest["channels"].items()}
        assert channels["particles"]["used"]==2048*64
        measurements.append(dict(case=label,release=p.release,
            guest=hashlib.sha256((pkg/"bin/guest.wasm").read_bytes()).hexdigest(),
            config=hashlib.sha256(config).hexdigest(),channels=channels,
            fuel=[h["postPhysics"]["fuel"] for h in guest["hooks"]]))
    write(args.out/"pressure.json",measurements)
    for field in ("guest","config","channels","fuel"):
        assert all(m[field]==measurements[0][field] for m in measurements),field
    print("16 emitters and 2048 particles, identical guest, config, channels, fuel",measurements[0]["fuel"])

def prepare(p):
    c=p.client
    stage=p.out/"scene.json"
    if not stage.exists():
        program=p.cook("describe",dict(topic="decals"))["report"]["details"]["source"]
        assert program==(p.package/"examples/decals.psy").read_text()
        for enabled in (False,True):
            sample=c("script.run",source=program,input=dict(filtered=enabled),requestKey=key())["result"]
            assert sample["revision"]==p.rev
            assert bool(sample["filter"])==enabled
            assert bool(sample["edit"]["buffers"])==enabled
            assert sample["selection"]["bound"]==enabled
            assert sample["selection"]["materialIdBytesPerPixelIfSpecialized"]==4*int(enabled)
            assert len(sample["query"]["gpuRanges"])==1+int(enabled)
        authored=c("script.run",source=with_libraries(PLUGIN/"tests/decals.psy"),requestKey=key())["result"]
        write(stage,authored)
        p.rev=authored["revision"]
    scene=read(stage)
    assert scene["revision"]==p.rev
    plan=p.cook("inspect",dict(effect=scene["effect"]),save="inspect")
    table=plan["report"]["graphics"]["surfaces"]
    assert scene["graphics"]==plan["report"]["graphics"] and table["bytes"]==576
    metrics=c("plugin.inspect",revision=p.rev)
    assert metrics["host"]["simulation"]["gpuScene"]["@materialIds"]["field"]=="materialKindPlusOne"
    estimate=next(x for x in metrics["plugins"] if x["id"]=="vfx")["gpu"]["estimate"]
    assert estimate["materialIdBytesPerPixel"]==4 and estimate["normalBytesPerPixel"]==4
    assert estimate["bytes"]==1692736 and estimate["vertices"]==2236512 and estimate["invocations"]==34816
    author=export(p,metrics)
    run=c("run.start",build=author["build"],seat=0,requestKey=key())["run"]
    q=plan["report"]["query"]["extensionQueries"]
    t,samples=0,[]
    try:
        for tick,label,live in [(3,"off",0),(15,"plain",1),(33,"allow",1),(51,"deny",1),
                                (69,"reject",1),(87,"both",2),(105,"clear",0)]:
            step=c("run.step",run=run,expectedTick=t,ticks=tick-t,requestKey=key())
            t=step["tick"]
            assert t==tick
            rows=c("play.inspect",run=run,extensionQueries=q)["extensionQueries"]["rows"]
            assert sum(r["value"]["live"] for r in rows)==live,(tick,rows)
            samples.append(dict(tick=tick,label=label,digest=step["digest"],rows=rows,live=live))
        seed=c("run.recording",run=run)["recording"]["seed"]
        write(p.out/"native.json",dict(seed=seed,query=q,samples=samples))
    finally:
        c("run.stop",run=run,expectedTick=t,requestKey=key())
    print("Native",len(samples),"committed views",flush=True)
    other=copy.deepcopy(scene["effect"])
    other["emitters"][1]["render"][0]["materialFilter"]["ids"]=[3]
    changed=p.cook("validate",dict(effect=other))
    assert changed["report"]["graphics"]["surfaces"]["sha256"]!=table["sha256"]
    failures=[]
    for buffers,err in [({},"supply buffers.surfaces"),
                        ({"surfaces":changed["files"]["surfaces"]["id"]},"product surfaces"),
                        ({"surfaces":plan["files"]["config"]["id"]},"product surfaces")]:
        try:
            c("plugin.apply",id="vfx",base=p.rev,document=other["id"],expected=scene["digest"],
              source=plan["files"]["source"]["id"],config=plan["files"]["config"]["id"],
              invocation=plan["invocation"]["id"],buffers=buffers,dryRun=True,requestKey=key())
        except RuntimeError as e:
            assert err in str(e),e
            failures.append(err)
        else:
            raise AssertionError("unbound or substituted policy accepted")
    assert p.bind(plan,expected=scene["digest"],dry=True)["base"]==p.rev
    assert c("session.attach")["revision"]==p.rev
    write(p.out/"refusals.json",failures)

def pick(p):
    """Resolve the two kinds from a public, lossless player diagnostic."""
    author=read(p.out/"author.json")
    assert author["release"]==p.release and author["revision"]==p.rev
    c=p.client
    run=c("run.start",build=author["build"],seat=0,requestKey=key())["run"]
    tick=0
    try:
        step=c("run.step",run=run,expectedTick=tick,ticks=15,requestKey=key())
        tick=step["tick"]
        assert tick==15
        script="""
        const view=await call("view.diagnose",{
          build:ctx.input.build,run:ctx.input.run,tick:15,width:640,height:360,
          camera:{eye:[0,4,2.8],target:[0,.01,0],fov:50},passes:["materialIds"],
          overlays:[],isolate:false,requestKey:ctx.task+"/receivers"
        })
        const samples=await call("view.buffer",{
          artifact:view.buffers.context.materialIds,points:[[250,180],[380,180]]
        })
        const ids=samples.rows.map(p=>p.values.kindPlusOne)
        const fx=(await studio().plugin("vfx")).methods
        const effect=ctx.input.effect
        effect.emitters[1].render[0].materialFilter.ids=ids
        const selected=await fx.inspect({effect})
        return {evidence:view.evidence,tick:view.frameStamp.tick,stamp:view.frameStamp,
          rows:samples.rows,ids,policy:selected.report.emitters[1].materialFilter}
        """
        data=c("script.run",source=script,input=dict(run=run,build=author["build"],
            effect=read(p.out/"scene.json")["effect"]),requestKey=key())["result"]
        write(p.out/"picked.json",data)
        assert data["ids"][1]==2 and data["ids"][0]>0 and data["ids"][0]!=2
        assert data["policy"]["ids"]==sorted(data["ids"])
        assert c("run.inspect",run=run)["digest"]==step["digest"]
        assert c("session.attach")["revision"]==p.rev
        print("Picked materialIds using view.diagnose and view.buffer",data["ids"])
    finally:
        c("run.stop",run=run,expectedTick=tick,requestKey=key())

def save_live_capture(p,profile,sample):
    artifact=sample["artifact"]
    stamp=sample["stamp"]
    meta=p.client("artifact.read",id=artifact,bytes=1)["metadata"]
    assert meta["source"]=="WebGPU output"
    assert meta["instance"]==sample["profile"]["instance"]
    assert meta["inputBuild"]==sample["profile"]["inputBuild"] and meta["inputRevision"]==p.rev
    assert all(meta[k]==stamp[k] for k in ("tick","frame","gpuFrame","alpha"))
    pixels=artifact_bytes(p.client,artifact,"image/png")
    write(p.out/f"{profile}-capture.json",dict(metadata=meta,sha256=hashlib.sha256(pixels).hexdigest()))
    (p.out/f"{profile}-live.png").write_bytes(pixels)

def live(p, profile):
    """Read the real product twice in one continuing development game."""
    author=read(p.out/"author.json")
    scene=read(p.out/"scene.json")
    assert author["release"]==p.release and author["revision"]==p.rev==scene["revision"]
    c=p.client
    program=(p.package/"examples/probe-live.psy").read_text()
    def act(operation,**args):
        return c("runtime."+operation,requestKey=key(),**args)
    instance=act("open",build=author["build"],controls=True,profile=profile,width=640,height=360)["instance"]
    try:
        control=act("attach",instance=instance,access="control")["attachment"]
        act("input",attachment=control,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=240)])
        act("detach",attachment=control)
        readings=[]
        for capture in (False,True):
            reader=act("attach",instance=instance)["attachment"]
            inputs=dict(attachment=reader,document=scene["effect"]["id"],capture=capture)
            result=c("script.run",source=program,input=inputs,requestKey=key())["result"]
            act("detach",attachment=reader)
            readings.append(result)
            write(p.out/f"{profile}-live.json",readings)
            d,stamp=result["profile"],result["stamp"]
            assert result["source"]==scene["digest"]
            assert d["instance"]==instance and d["inputBuild"]==author["build"] and d["inputRevision"]==p.rev
            policy=d["surfaces"]
            assert policy["tick"]==stamp["tick"]==d["tick"]
            assert policy["frame"]==stamp["gpuFrame"]==d["frame"]
            assert policy["markers"]==[0,1,2,1,1,2]+[0]*10
            assert policy["filters"]["hidden"]["ids"]==[4294967295]
            if capture:
                assert result["artifact"] and stamp["gpuFrame"]>readings[0]["stamp"]["gpuFrame"]
                assert stamp["tick"]>readings[0]["stamp"]["tick"]
        assert c("session.attach")["revision"]==p.rev
        save_live_capture(p,profile,readings[-1])
        print(profile,"attached and reattached, verified real policy table at",
              [(r["stamp"]["tick"],r["stamp"]["gpuFrame"]) for r in readings])
    finally:
        act("close",instance=instance)

def sweep(p, profile, use_pick=False):
    """Exercise installed private instrumentation alongside the ordinary sprite pass."""
    scene=read(p.out/"scene.json")
    assert scene["revision"]==p.rev
    active=p.client("plugin.documents",id="vfx")["rows"]
    program=p.cook("describe",dict(topic="visibility"))["report"]["details"]["source"]
    assert program==(p.package/"examples/visibility.psy").read_text()
    # Inspect the red emitter while it shares one footprint with aqua.
    # The ordinary whole-draw pass has two submissions, the probe only one.
    effect=scene["effect"]
    expected=[2]
    if use_pick:
        # Replace both receivers privately. A match must reach lane eight,
        # across the vec4 boundary, on the material measured in this build.
        if not (p.out/"picked.json").exists():
            pick(p)
        sample=read(p.out/"picked.json")
        assert sample["stamp"]["build"]==read(p.out/"author.json")["build"]
        assert sample["stamp"]["revision"]==p.rev
        plate,ground=sample["ids"]
        assert ground==2 and plate>8
        changes=[plate,1,8,7,6,5,4,3]
        expected=sorted(changes)
        for emitter in effect["emitters"][4:6]:
            emitter["render"][0]["materialFilter"]["ids"]=changes
    opts=dict(effect=effect,seconds=[87/60],distancesM=[4.88],direction=[0,4,2.8],
              target=[0,.01,0],vfov=50,resolution=[320,180],profile=profile,warmup=0)
    request=dict(settings=opts,emitter="red",draw="sprite",wholeDraw=True)
    result=p.client("script.run",source=program,input=request,requestKey=key())["result"]
    suffix="-pick" if use_pick else ""
    write(p.out/f"{profile}-sweep{suffix}.json",result)
    assert p.client("session.attach")["revision"]==p.rev
    assert active==p.client("plugin.documents",id="vfx")["rows"]
    check_sweep(result,p.rev,profile,expected)

def check_sweep(result,revision,profile,expected):
    assert result["revision"]==revision and result["profile"]["quality"]==profile
    row,=result["shots"]
    assert row["materialFilter"]["ids"]==expected and row["materialFilter"]["marker"]==1
    assert row["sha256"]==row["control"]["sha256"]
    assert row["control"]["sightWords"]==[0]*8
    assert row["tick"]==87 and row["live"]==1
    assert row["coverage"]["pass"]=="spriteHits" and row["withoutDepth"]["pass"]=="spriteRaw"
    assert row["wholeDraw"]["pass"]=="sprite"
    marked=row["coverage"]["positiveWeight"]
    raw=row["withoutDepth"]["positiveWeight"]
    whole=row["wholeDraw"]["positiveWeight"]
    assert 100<marked["pixels"]<=raw["pixels"]<whole["pixels"]
    assert whole["peak"]==1 and row["wholeDraw"]["depthPassed"]["peak"]==2
    print(profile,"selected, raw, whole",marked["pixels"],raw["pixels"],whole["pixels"])

def verify(p):
    scene=read(p.out/"scene.json")
    author=read(p.out/"author.json")
    native=read(p.out/"native.json")
    assert author["release"]==p.release and author["revision"]==p.rev==scene["revision"]
    print("Verifying",author["build"],flush=True)
    verified={}
    for profile in ("standard","compact"):
        trace=read(p.out/f"{profile}-frames.json")
        receipt=read(p.out/f"{profile}-result.json")
        for data in [trace,receipt]:
            assert (data["build"],data["player"],data["release"],data["profile"])==(
                author["build"],author["playerSha256"],p.release,profile)
        samples=native["samples"]
        expected=[(x["label"],x) for x in samples]+[("replay",samples[2])]
        if "deny" in receipt.get("restores",{}):
            assert set(receipt["restores"])=={"allow","deny","both"}
            expected.extend([("replay-deny",samples[3]),("replay-both",samples[5])])
        assert len(trace["frames"])==len(expected)
        seen=[]
        for row,(expected_label,sample) in zip(trace["frames"],expected):
            assert row["digest"]==sample["digest"] and sample["tick"]==row["tick"]
            label=row["label"]
            assert label==expected_label
            observation={**{k:row[k] for k in ("tick","frame","checks","coverage")},
                         "build":author["build"],"extensionQueries":row["queries"]}
            args=dict(effect=scene["effect"],observation=observation,requestedTick=row["tick"])
            data=p.cook("profile",args)["report"]["diagnostics"]
            assert data["exact"] and data["frame"]==row["frame"]
            assert data["surfaces"]["markers"]==[0,1,2,1,1,2]+[0]*10
            assert len(data["surfaces"]["filters"])==5
            assert receipt["coverage"][label]==row["marked"]
            if sample["live"]:
                assert data["drawCoverage"]["pass"]=="sprite"
                assert data["drawCoverage"]["positiveWeight"]["pixels"]==sum(row["marked"].values())
            else:
                assert "unavailable" in data["drawCoverage"]
            if label=="replay":
                for index in (1,24):
                    bad=copy.deepcopy(args)
                    table=next(x for x in bad["observation"]["checks"] if x["resource"]=="surfaces")
                    table["words"][index]^=1
                    try:
                        p.cook("profile",bad)
                    except RuntimeError as e:
                        assert "markers or IDs differ" in str(e),e
                    else:
                        raise AssertionError("mismatched policy accepted")
            seen.append(dict(label=label,frame=row["frame"],tick=row["tick"],digest=row["digest"],
                             policy=data["surfaces"],coverage=data["drawCoverage"]))
        verified[profile]=seen
        print(profile,len(seen),"observations, changed marker and changed ID rejected",flush=True)
    assert p.client("session.attach")["revision"]==p.rev
    write(p.out/"verified.json",verified)

if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("mode", choices=["prepare","verify","pressure","sweep","pick","controls","live"])
    cli.add_argument("package",type=Path)
    cli.add_argument("out",type=Path)
    cli.add_argument("--engine",type=Path)
    cli.add_argument("--baseline",type=Path)
    cli.add_argument("--profile",choices=["standard","compact"],default="standard")
    cli.add_argument("--use-pick",action="store_true",help="Test a private eight-ID replacement using pick")
    args=cli.parse_args()
    if args.mode in ("pressure","controls"):
        if not args.baseline:cli.error(f"{args.mode} needs --baseline PATH to the 0.9 or 0.10 package")
        if args.mode=="controls":controls(args)
        else:pressure(args)
        raise SystemExit(0)
    p=Project(args.package,args.out,args.engine)
    if args.mode=="prepare":prepare(p)
    elif args.mode=="live":live(p,args.profile)
    elif args.mode=="pick":pick(p)
    elif args.mode=="sweep":sweep(p,args.profile,args.use_pick)
    else:verify(p)
