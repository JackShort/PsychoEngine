"""Build, replay and swap a material policy without changing any simulation bytes."""
import argparse
import base64
import copy
from hashlib import sha256
import json
from pathlib import Path
import time

from project import PLUGIN, Project, artifact_bytes, build, key, with_libraries, write
from authoring import refusal


def read(path):
    return json.loads(path.read_bytes())


def edition(p, role, source):
    c=p.client
    saved=p.out/(role+"-build.json")
    if not saved.exists():
        assert p.rev==source["revision"]
        item=build(c,p.path,p.rev,c("plugin.inspect",revision=p.rev))
        path="dist/"+item["build"]
        c("export.web",build=item["build"],path=path,requestKey=key())
        write(saved,dict(**item,export=str(p.path/path)))
    game=read(saved)
    assert game["revision"]==source["revision"]
    world=read(Path(game["export"])/game["client"]/"world.json")
    data=world["game"]["play"]["pluginInputs"]["vfx"]
    config=base64.b64decode(data["data"],validate=True)
    game.update(inputDigest=data["digest"],config=sha256(config).hexdigest(),
                buffersPresent="buffers" in data,buffers=data.get("buffers",{}),source=source["digest"])
    run=c("run.start",build=game["build"],seat=0,requestKey=key())["run"]
    tick=0
    try:
        states=[]
        for goal in (3,15):
            step=c("run.step",run=run,expectedTick=tick,ticks=goal-tick,requestKey=key())
            tick=step["tick"]
            assert tick==goal
            states.append(dict(tick=tick,digest=step["digest"]))
        game.update(states=states,seed=c("run.recording",run=run)["recording"]["seed"])
    finally:
        c("run.stop",run=run,expectedTick=tick,requestKey=key())
    print(role,game["build"],list(game["buffers"]),flush=True)
    return game


def prepare(p,auxiliary=False):
    c=p.client
    manifest=read(p.package/"plugin.json")
    graph=manifest["wasm"]["manifest"]["gpu"]
    variant=graph.get("productVariant")
    assert manifest["version"]==("0.11.0" if variant else "0.10.0")
    assert graph["resources"]["surfaces"]["bytes"]==576
    if variant:
        assert variant["version"]==1 and variant["product"]=="surfaces"
    games={}
    for role in ["plain","filtered"]:
        source=p.out/(role+"-scene.json")
        if not source.exists():
            if role=="plain":
                program=with_libraries(PLUGIN/"tests/decals.psy")
                scene=c("script.run",source=program,input=dict(bare=True,held=True,auxiliary=auxiliary),requestKey=key())["result"]
                p.rev=scene["revision"]
            else:
                prior=read(p.out/"plain-scene.json")
                effect=copy.deepcopy(prior["effect"])
                effect["emitters"][0]["render"][0]["materialFilter"]=dict(version=1,mode="allow",ids=[2])
                plan=p.cook("inspect",dict(effect=effect))
                p.bind(plan,expected=prior["digest"])
                scene=dict(effect=effect,revision=p.rev,digest=plan["report"]["digest"],graphics=plan["report"]["graphics"])
            write(source,scene)
        scene=read(source)
        assert ("presentation" in scene["effect"]["emitters"][0])==auxiliary,"Use a fresh output directory"
        inspect=p.cook("inspect",dict(effect=scene["effect"],surfaces=True))["report"]
        assert scene["graphics"]==inspect["graphics"]
        assert inspect["query"]["gpuRanges"][1]["resource"]=="surfaces"
        if variant:
            assert inspect["budget"]["graph"]["selection"]["bound"]==(role=="filtered")
        games[role]=edition(p,role,scene)
    a,b=games["plain"],games["filtered"]
    assert a["config"]==b["config"] and a["inputDigest"]!=b["inputDigest"]
    assert a["playerSha256"]==b["playerSha256"]
    assert set(a["buffers"])==({"looks"} if auxiliary else set())
    assert {k:v for k,v in b["buffers"].items() if k!="surfaces"}==a["buffers"]
    assert len(base64.b64decode(b["buffers"]["surfaces"],validate=True))==576
    reviews={}
    for name,start,end in [("forward",a,b),("reverse",b,a)]:
        review=c("plugin.preflight",id="vfx",fromBuild=start["build"],build=end["build"])
        write(p.out/(name+".json"),review)
        assert review["compatible"] and review["review"]["strategy"]=="migrate",review
        row=reviews[name]=review["review"]
        assert row["change"]["expected"]==start["inputDigest"] and row["target"]==end["inputDigest"]
        assert row["bufferBytes"]==sum(len(base64.b64decode(v,validate=True)) for v in end["buffers"].values())
        assert sorted(row["buffers"])==sorted(end["buffers"])
    return write(p.out/"transitions.json",dict(games=games,reviews=reviews,version=manifest["version"],
        variant=variant,auxiliary=auxiliary,release=p.release,guest=sha256((p.package/"bin/guest.wasm").read_bytes()).hexdigest()))


def replay(p,case):
    c=p.client
    games=case["games"]
    run=c("run.start",build=games["plain"]["build"],seat=0,requestKey=key())["run"]
    t=0
    def change(op,**args):
        nonlocal t
        row=c("run."+op,run=run,expectedTick=t,requestKey=key(),**args)
        t=row["tick"]
        return row
    try:
        for name,role in [("forward","filtered"),("reverse","plain")]:
            change("step",ticks=16)
            response=change("reload",revision=games[role]["revision"],pluginInput=case["reviews"][name]["change"])
            assert response["pluginInput"]["review"]["target"]==games[role]["inputDigest"]
        end=change("step",ticks=16)
        record=c("run.recording",run=run)
        assert len(record["recording"]["epochs"])==2
        points=[]
        for tick in [15,16,31,32,47,21,0,48]:
            row=change("seek",tick=tick)
            role="filtered" if 16<=tick<32 else "plain"
            active=c("run.inspect",run=run)["pluginInputs"]["vfx"]
            assert t==tick and active==games[role]["inputDigest"]
            points.append(dict(tick=t,role=role,input=active,digest=row["digest"]))
        assert points[-1]["digest"]==end["digest"]
        args=dict(revision=record["revision"],recording=record["recording"])
        if record.get("baseBuild"):args["baseBuild"]=record["baseBuild"]
        fresh=c("run.start",**args,requestKey=key())
        c("run.stop",run=fresh["run"],expectedTick=fresh["tick"],requestKey=key())
        assert fresh["digest"]==end["digest"] and fresh["tick"]==48
        write(p.out/"replayed.json",dict(points=points,baseBuild=args.get("baseBuild"),digest=end["digest"],
            resumed=fresh["digest"],epochs=record["recording"]["epochs"]))
        print("Native swaps, eight seeks and restarted replay passed",flush=True)
    finally:
        c("run.stop",run=run,expectedTick=t,requestKey=key())


def meters(p,profile):
    """Privately remove the policy in the currently filtered project, then restore it."""
    c=p.client
    before=c("plugin.documents",id="vfx")["rows"]
    program=p.cook("describe",dict(topic="visibility"))["report"]["details"]["source"]
    marked={}
    for role in ("plain","filtered"):
        effect=read(p.out/(role+"-scene.json"))["effect"]
        settings=dict(effect=effect,seconds=[.25],distancesM=[4.88],direction=[0,4,2.8],
                      target=[0,.01,0],vfov=50,resolution=[320,180],profile=profile,warmup=0)
        request=dict(settings=settings,emitter="open",draw="sprite",wholeDraw=True)
        packet=c("script.run",source=program,input=request,requestKey=key())["result"]
        write(p.out/profile/(role+"-meters.json"),packet)
        row,=packet["shots"]
        assert row["tick"]==15 and row["live"]==1 and row["sha256"]==row["control"]["sha256"]
        assert bool(row.get("materialFilter"))==(role=="filtered")
        assert row["coverage"]["pass"]=="spriteHits" and row["withoutDepth"]["pass"]=="spriteRaw"
        assert row["wholeDraw"]["pass"]=="sprite"
        marked[role]=row["coverage"]["positiveWeight"]["pixels"]
        assert 100<marked[role]<=row["withoutDepth"]["positiveWeight"]["pixels"]
        assert row["wholeDraw"]["positiveWeight"]["pixels"]==marked[role]
        assert c("session.attach")["revision"]==p.rev and c("plugin.documents",id="vfx")["rows"]==before
    assert marked["plain"]>marked["filtered"]
    print(profile,"single-emitter meters",marked,flush=True)


def live(p,case,profile):
    c=p.client
    path=p.out/profile
    path.mkdir(exist_ok=True)
    before=case["games"]["plain"]["build"]
    after=case["games"]["filtered"]["build"]
    def act(op,**args):
        return c("runtime."+op,requestKey=key(),**args)
    inst=act("open",build=before,controls=True,profile=profile,width=640,height=360)["instance"]
    samples=[]
    def take(label,role,tick):
        for _ in range(20):
            if c("runtime.query",attachment=reader,parts=["gameplay"])["stamp"]["tick"]>=tick:break
            time.sleep(.09)
        group=dict(plugin="vfx",resource="surfaces",x=0,y=0,width=576,height=1)
        result=act("capture",attachment=reader,parts=["renderer","camera"],gpuRanges=[group])
        expected=case["games"][role]
        stamp=result["stamp"]
        assert result["instance"]==inst and stamp.get("inputBuild",before)==expected["build"]
        assert stamp["tick"]>=tick and result["renderer"]["profile"]==profile
        view=result["gpuRanges"][0]
        assert view["gpuFrame"]==stamp["gpuFrame"]
        data=base64.b64decode(view["data"],validate=True)
        selected=role=="filtered"
        desired=base64.b64decode(expected["buffers"]["surfaces"]) if selected else bytes(576)
        assert data==desired
        package=next(x for x in result["renderer"]["extensions"]["packages"] if x["id"]=="vfx")
        table=next(x for x in package["resources"] if x["id"]=="surfaces")
        assert package["inputDigest"]==expected["inputDigest"]
        assert table["initial"]["origin"]==("project" if selected else "package")
        assert table["initial"]["bytes"]==(576 if selected else 0)
        if case["variant"]:
            # This is an actual mutable instance, even when it launched from
            # the same build used for the immutable browser comparison.
            observation=dict(stamp=stamp,instance=inst,build=result["build"],revision=result["revision"],
                             renderer={"extensions":{"packages":[package]}},gpuRanges=[view])
            args=dict(effect=read(p.out/(role+"-scene.json"))["effect"],observation=observation)
            report=p.cook("profile",args)["report"]["diagnostics"]
            variant=report["graph"]["productVariant"]
            assert variant==package["productVariant"] and variant["mode"]=="conservative"
            assert report["inputBuild"]==expected["build"] and report["inputDigest"]==expected["inputDigest"]
            assert bool(report["surfaces"]["filters"])==selected
            assert report["tick"]==stamp["tick"] and report["frame"]==stamp["gpuFrame"]
            write(path/(label+"-observed.json"),report)
        image=artifact_bytes(c,result["artifact"]["id"])
        (path/(label+".png")).write_bytes(image)
        samples.append(dict(label=label,role=role,stamp=stamp,initial=table["initial"],
            digest=package["inputDigest"],table=sha256(data).hexdigest(),png=sha256(image).hexdigest(),
            variant=package.get("productVariant")))
        print(label,stamp["tick"],stamp["gpuFrame"],table["initial"]["origin"],flush=True)
        write(path/"live.json",dict(instance=inst,samples=samples,profile=profile))
    try:
        reader=act("attach",instance=inst)["attachment"]
        ctrl=act("attach",instance=inst,access="control")["attachment"]
        act("input",attachment=ctrl,actions=[dict(type="press",key="Enter"),dict(type="wait",ms=380)])
        take("plain","plain",16)
        req=dict(id="vfx",attachment=ctrl,fromBuild=before,build=after,requestKey=key())
        refusal(lambda:c("plugin.swap",**dict(req,attachment=reader,requestKey=key())),"runtime_read_only")
        first=c("plugin.swap",**req)
        assert first==c("plugin.swap",**req)
        write(path/"enabled.json",first)
        take("selected","filtered",first["tick"]+17)
        second=c("plugin.swap",**first["rollback"],attachment=ctrl,requestKey=key())
        write(path/"disabled.json",second)
        take("rollback","plain",second["tick"]+17)
        assert samples[0]["table"]==samples[2]["table"]!=samples[1]["table"]
    finally:
        act("close",instance=inst)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package",type=Path)
    parser.add_argument("out",type=Path)
    parser.add_argument("action",choices=["prepare","replay","standard","compact","meters-standard","meters-compact"])
    parser.add_argument("--auxiliary",action="store_true",help="Prepare both inputs with a separate presentation product")
    parser.add_argument("--engine",type=Path)
    args=parser.parse_args()
    project=Project(args.package,args.out,args.engine)
    if args.action=="prepare":
        prepare(project,args.auxiliary)
    else:
        record=read(project.out/"transitions.json")
        assert record["release"]==project.release
        if args.action=="replay":replay(project,record)
        elif args.action.startswith("meters-"):meters(project,args.action.split("-")[1])
        else:live(project,record,args.action)
