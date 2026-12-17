"""Prove that offline film presents the committed replay level, including reverse cuts."""
import argparse
from collections import Counter
import json
import math
import shutil
from pathlib import Path
from tempfile import TemporaryDirectory

from film_deformation import read_exr
from gpu_fixture import Client, await_build, digest, key, root

SCREEN = dict(width=320, height=200)
SOURCE = root/"tests/fixtures/cinema-levels.psy"
CHANGES = [(0,"amber"),(4,"azure"),(8,"azure"),(13,"amber")]
SUBJECTS = ["witness","arch","moon"]
FORMAT = dict(preset="preview", temporal=3, spatial=1, warmup=1, samplingSeed=519,
              outputs=["png","exr"], passes=["objectId","motion"], **SCREEN)
SHOTS = [
    dict(id="forward", range=[0,7], camera="game"),
    dict(id="reverse", range=[7,13], startTick=17, speed=-1, muteEvents=True, camera="game"),
    dict(id="hold", range=[13,18], startTick=2, speed=0, muteEvents=True, camera="game"),
    dict(id="blue", range=[16,20], startTick=6, speed=0, muteEvents=True, camera="game", dissolve=2),
]
SEQ = dict(version=1, title="Two chambers", fps=[24,1], aspect=[8,5], shutter=360, shots=SHOTS)
REVIEW = dict(subjects=SUBJECTS, measures=["visibility","meshClearance"])


def author(c, out):
    game=out/"project"
    c("project.create", path=str(game), template="blank", requestKey=key())
    opened=c("session.open", project=str(game), requestKey=key())
    c.session=opened["session"]
    patch=c("script.run", source=SOURCE.read_text(), requestKey=key(),
            input=dict(base=opened["revision"]))["result"]
    job=await_build(c,c("build.create",revision=patch["revision"], requestKey=key()))
    assert job["state"]=="succeeded",job
    build=job["result"]["build"]
    assert c("build.verify", build=build)["verified"]>0
    app=next((game/".engine"/"builds"/build).rglob("world.json")).parent
    run=c("run.start",build=build,seat=0,requestKey=key())["run"]
    c("run.step",run=run,expectedTick=0,ticks=19,requestKey=key())
    recording=c("run.recording",run=run)["recording"]
    return dict(build=build,revision=patch["revision"], playerSha256=digest(app/"player_bg.wasm"),
                recording=recording,recipe=digest(SOURCE))


def rows(c, params):
    report=c("sequence.sample", **params)
    return report.get("rows") or c("artifact.read",id=report["artifact"])["data"]["rows"]


def epoch(tick):
    return max(e for e in CHANGES if e[0]<=tick)


def survey(c,source):
    stage=dict(build=source["build"],revision=source["revision"],recording=source["recording"],sequence=SEQ)
    frames=rows(c,dict(**stage,**SCREEN,**REVIEW,range=[0,20]))
    summary=[]
    for frame in frames:
        n=frame["frame"]
        for view in frame["views"]:
            cam=view["camera"]
            clock=cam["tick"]
            room=epoch(clock)
            expected="moon" if room[1]=="azure" else "arch"
            absent="moon" if expected=="arch" else "arch"
            subjects={s["id"]:s for s in view["subjects"]}
            summary.append(dict(frame=n,tick=clock,level=cam.get("level"),start=cam.get("levelSince"),
                shot=view["shot"],eye=cam["eye"],cut=view["cut"],target=expected,
                witness=subjects["witness"]["tags"],ids=subjects[expected].get("tags"),
                unloaded=subjects[absent]["status"],clearance=view["clearance"]["fromFrame"],
                discontinuity=view["trajectory"]["discontinuity"]))
    return summary,stage
def check_survey(c,overview,stage):
    assert len(overview)==22
    starts={}
    maps={}
    for row in overview:
        tick,shot,n=row["tick"],row["shot"],row["frame"]
        start,level=epoch(tick)
        assert (row["start"],row["level"])==(start,level), row
        assert row["unloaded"]=="missing" and row["ids"], row
        assert abs(row["eye"][0]-(.42 if level=="azure" else -.42))<1e-6,row
        if shot in starts:
            transition=starts[shot]!=start
            assert transition==row["cut"]==row["discontinuity"],row
            assert row["clearance"]==(n if transition else n-1),row
        else:
            assert row["discontinuity"] and row["clearance"]==n,row
        starts[shot]=start
        maps[level]=[row["ids"],row["witness"]]
    assert maps["amber"][0]==maps["azure"][0] and maps["amber"][1]!=maps["azure"][1],maps
    # A static target must not remain aimable while its owning level is unloaded.
    missing=dict(SEQ,shots=[dict(id="wrong", range=[0,1], startTick=4, camera="game", focusOn="arch")])
    try:
        c("sequence.validate",**dict(stage,sequence=missing))
    except RuntimeError as err:
        assert "arch" in str(err) and "unavailable" in str(err),err
    else:
        raise AssertionError("inactive focus was silently accepted")
    plan=c("film.plan",**stage,**FORMAT,**REVIEW,requestKey=key())
    for frame in [1,3,4,5,9,11,16,17]:
        schedule=c("film.schedule",plan=plan["id"],frame=frame)
        for sample in schedule["rows"]:
            [view]=[r for r in overview if r["frame"]==frame and r["shot"]==sample["shot"]]
            assert (sample["level"],sample["levelSince"])==(view["level"],view["start"]),sample
            assert epoch(sample["tick"])==(sample["levelSince"],sample["level"])
            assert epoch(math.ceil(sample["takeTick"]))==(sample["levelSince"],sample["level"])
    return plan


def render(c,project,plan):
    pid=plan["id"]
    home=project/plan["root"]
    print("Rendering", pid, flush=True)
    if not (home/"manifest.json").is_file():
        job=await_build(c,c("film.render",plan=pid,requestKey=key()),900)
        assert job["state"]=="succeeded",job
    assert c("film.verify",plan=pid)["valid"]
    replay=c("film.replay",plan=pid,limit=0)
    assert replay["valid"] and replay["matchesPlan"] and replay["matchesLedger"]
    assert replay["matchesLevels"] and replay["firstLevelMismatch"] is None
    assert replay["differences"]==0 and replay["states"]==replay["compared"]
    return home


def image_report(c,project,plan):
    home=render(c,project,plan)
    states=json.loads((home/"states.json").read_text())
    assert states["levels"]==[dict(level=name,tick=tick) for tick,name in CHANGES],states
    ledger=c("film.replay",plan=plan["id"],limit=32)
    assert ledger["levelVisits"]==len(CHANGES) and ledger["next"] is None
    for row in ledger["rows"]:
        assert row["match"] and (row["levelSince"],row["level"])==epoch(row["tick"]),row
    ids=json.loads((home/"ids.json").read_text())
    assert ids["initial"]=="amber" and ids["objects"]==ids["levels"]["amber"]["objects"]
    measurements=[]
    for i in range(20):
        sample=json.loads((home/f"frames/{i:06}.json").read_text())["sample"]
        level=sample["geometryLevel"]
        tags=ids["levels"][level]["objects"]
        primary=max(sample["views"],key=lambda v:v["weight"])
        assert primary["camera"]["level"]==level
        label="arch" if level=="amber" else "moon"
        def plane(name):
            return read_exr(home/f"passes/{name}/{i:06}.exr",SCREEN["width"],SCREEN["height"],i,name,
                            canonical=True)
        pixels=plane("objectId")["ID"]
        counts=Counter(pixels)
        center=pixels[(SCREEN["height"]//2)*SCREEN["width"]+SCREEN["width"]//2]
        assert tags[str(center)]==label and counts[center]>1300,(i,center,label,counts)
        motion=c("film.schedule",plan=plan["id"],channel="motion",frame=i)
        if primary["cut"]:
            assert motion["previous"] is None
            data=plane("motion")
            move=max(abs(d[j]) for d in data.values() for j,tag in enumerate(pixels) if tag==center)
            assert move<.01,(i,move)
        hidden=[]
        for view in sample["views"]:
            subjects={s["id"]:s for s in view["subjects"]}
            main="arch" if view["camera"]["level"]=="amber" else "moon"
            witness=subjects["witness"]["visibility"]
            assert witness["visiblePixels"]>0 and witness["status"]=="partial", (view["shot"],i,witness)
            assert any(v["id"]==main for v in witness["occluders"]),witness
            hidden.append([v["id"] for v in witness["occluders"]])
            if view is primary:
                assert subjects[main]["visibility"]["visiblePixels"]==counts[center]
        measurements.append(dict(frame=i,level=level,target=label,tag=center,pixels=counts[center],
                                  cut=primary["cut"],motionPrevious=motion["previous"] is not None,
                                  blockedBy=hidden))
    return dict(manifest=digest(home/"manifest.json"),levels=states["levels"],frames=measurements,
                replay={k:ledger[k] for k in ("levelVisits","matchesLevels","compared","differences")})

def verify_ledger(engine,out,plan):
    """Challenge only a disposable copy of this synthetic project's ledger."""
    data=json.loads((out/"setup.json").read_text())
    assert data["source"]["recipe"]==digest(SOURCE)
    assert plan.startswith("film_") and len(plan)==69 and plan[5:].isalnum()
    original=(out/"project").resolve()
    assert original.is_relative_to(out.resolve()) and not original.is_relative_to(root/"examples")
    with TemporaryDirectory() as name:
        folder=Path(name).resolve()
        project=folder/"project"
        shutil.copytree(original,project,symlinks=True)
        path=project/".engine/films"/plan/"states.json"
        assert path.resolve().is_relative_to(project) and not path.is_symlink()
        backup=path.read_bytes()
        cases={}
        c=Client(engine.resolve(),folder/"state")
        c.session=c("session.open",project=str(project),requestKey=key())["session"]
        for case,index in [("clean",None),("wrongRoom",1),("sameRoomRestartOmitted",2),
                           ("extra",4),("missing",0),("reordered",1),("restored",None)]:
            ledger=json.loads(backup)
            if case=="wrongRoom":
                ledger["levels"][1]["level"]="amber"
            elif case=="sameRoomRestartOmitted":
                del ledger["levels"][2]
            elif case=="extra":
                ledger["levels"].append(dict(level="azure",tick=18))
            elif case=="missing":
                del ledger["levels"]
            elif case=="reordered":
                entries=ledger["levels"]
                entries[1],entries[2]=entries[2],entries[1]
            path.write_bytes(backup if index is None else json.dumps(ledger).encode())
            summary=c("film.replay",plan=plan,limit=32)
            assert summary["matchesPlan"] and summary["differences"]==0
            assert summary["states"]==summary["compared"]==len(summary["rows"])
            assert summary["levelVisits"]==4
            for row in summary["rows"]:
                assert row["match"] and (row["levelSince"],row["level"])==epoch(row["tick"])
            for flag in ("valid","matchesLevels","matchesLedger"):
                assert summary[flag]==(index is None),(case,flag,summary)
            first=summary["firstLevelMismatch"]
            if index is not None:
                assert first["visit"]==index,(case,index,first)
            else:
                assert first is None
            cases[case]={k:summary[k] for k in ("matchesPlan","matchesLedger","matchesLevels",
                "firstLevelMismatch","compared","valid","differences")}
        assert path.read_bytes()==backup
    return dict(engineSha256=digest(engine),plan=plan,tests=cases)


def witchlight(c,out,build,headless):
    """Run only on an isolated local copy. Keep media in the private project."""
    project=(out/"project").resolve()
    assert project.is_relative_to(out) and not project.is_relative_to(root/"examples")
    opened=c("session.open",project=str(project),requestKey=key())
    c.session=opened["session"]
    app=next((project/".engine"/"builds"/build).glob("app-*"))
    c("build.verify",build=build)
    stage=dict(build=build, take="ascent")
    discover=dict(version=1,fps=[60,1],aspect=[16,9],shots=[
        dict(id="after",range=[0,1],startTick=404,speed=0,muteEvents=True,camera="game")])
    [frame]=rows(c,dict(**stage,sequence=discover,frame=0))
    shot=frame["views"][0]["camera"]
    assert shot["level"]=="summit",shot
    cut=shot["levelSince"]
    seq=dict(version=1,title="Across the cloud sea",fps=[24,1],shutter=180,aspect=[16,9],
             bindings=dict(face=dict(entity="witch",rig=dict(node="head"))),
             shots=[dict(id="door",camera="game",range=[0,4],startTick=cut-5,focusOn="face"),
                    dict(id="beacon",camera="game",range=[4,5],startTick=402,focusOn="face"),
                    dict(id="return",camera="game",range=[5,6],startTick=cut-5,focusOn="face")])
    settings=dict(width=640,height=360,subjects=["face","vault","gate"],
                  measures=["visibility","clearance"])
    params=dict(**stage,**settings,sequence=seq)
    seen=rows(c,dict(**params,range=[0,6]))
    rooms=[row["geometryLevel"] for row in seen]
    assert rooms==["wood","wood","summit","summit","summit","wood"],rooms
    assert seen[2]["views"][0]["cut"] and seen[2]["views"][0]["trajectory"]["discontinuity"]
    plan=c("film.plan",**params,preset="review",temporal=2,spatial=2,warmup=2,samplingSeed=64,
           outputs=["png","exr","wav"],passes=["objectId","motion"],requestKey=key())
    report=dict(build=build,plan=plan["id"],take=plan["take"],sourcePlayerSha256=digest(app/"player_bg.wasm"),
                cut=cut,rooms=rooms,stateHash=plan["stateHash"],eventHash=plan["eventHash"])
    print("Witchlight",build,cut,rooms,flush=True)
    if headless:
        return report
    home=render(c,project,plan)
    report.update(manifest=digest(home/"manifest.json"),frames=[])
    states=json.loads((home/"states.json").read_text())
    assert states["levels"]==[dict(level="wood",tick=0),dict(level="summit",tick=cut)]
    for i,room in enumerate(rooms):
        receipt=json.loads((home/f"frames/{i:06}.json").read_text())
        [visit]=receipt["reports"]["beauty"]["visits"]
        assert visit["level"]==room
        [view]=receipt["sample"]["views"]
        subjects={item["id"]:item for item in view["subjects"]}
        face=subjects["face"]
        assert face["rig"]["node"]=="head"
        assert subjects["vault" if room=="wood" else "gate"]["status"]=="missing"
        ids=read_exr(home/f"passes/objectId/{i:06}.exr",640,360,i,"objectId",canonical=True)["ID"]
        pixels=sum(v in face["tags"] for v in ids)
        assert face["visibility"]["visiblePixels"]==pixels and pixels>120,(i,pixels)
        report["frames"].append(dict(visit=visit,heroPixels=pixels,rigTarget=face["rig"]["node"],
            cut=view["cut"],frame=i,head=[round(v,4) for v in face["worldAnchor"]],
            centerCamera=[round(v,4) for v in view["camera"]["eye"]]))
    assert report["frames"][0]["visit"]["geometryPages"]!=report["frames"][2]["visit"]["geometryPages"]
    def cast(i):
        return read_exr(home/f"passes/objectId/{i:06}.exr",640,360,i,"objectId")["ID"]
    assert cast(0)==cast(5),"reverse seek lost the original level geometry"
    report["sameFrameOnReturn"]=True
    return report

def verify(engine,out,headless,game):
    out.mkdir(parents=True,exist_ok=True)
    c=Client(engine.resolve(),out/"state")
    report=dict(engineSha256=digest(engine))
    if game:
        report["witchlight"]=witchlight(c,out,game,headless)
    else:
        setup=out/"setup.json"
        if not setup.is_file():
            setup.write_text(json.dumps(dict(source=author(c,out),session=c.session)))
        data=json.loads(setup.read_text())
        c.session=data["session"]
        source=data["source"]
        assert digest(SOURCE)==source["recipe"], "use a fresh output folder for the updated fixture"
        overview,stage=survey(c,source)
        report.update(source={k:v for k,v in source.items() if k!="recording"},survey=overview)
        (out/"survey.json").write_text(json.dumps(overview,indent=2))
        plan=check_survey(c,overview,stage)
        recipe=root/"examples/programs/cinema-levels.psy"
        report["review"]=c("script.run",source=recipe.read_text(),requestKey=key(),
                           input=dict(**stage,range=[0,20]))["result"]
        assert report["review"]["take"]==plan["take"]
        assert report["review"]["stateHash"]==plan["stateHash"]
        assert [(v["frame"],v["level"],v["entered"]) for v in report["review"]["cuts"]]==[
            (v["frame"],v["level"],v["start"]) for v in overview if v["discontinuity"]]
        held=dict(SEQ,shots=[dict(id="observe",range=[0,480],camera="game",
                                  startTick=5,speed=0,muteEvents=True)])
        report["pagedReview"]=c("script.run",source=recipe.read_text(),requestKey=key(),
            input={**stage,"sequence":held,"range":[0,480]})["result"]
        paged=report["pagedReview"]
        assert paged["pages"]>=2 and paged["frames"]==480 and len(paged["cuts"])==1
        assert paged["cuts"][0]["level"]=="azure" and paged["cuts"][0]["entered"]==4
        print("Profiled",len(overview),"views",flush=True)
        report.update(plan=plan["id"],take=plan["take"],stateHash=plan["stateHash"])
        if not headless:
            report["render"]=image_report(c,out/"project",plan)
            report["ledger"]=verify_ledger(engine,out,plan["id"])
    (out/"report.json").write_text(json.dumps(report,indent=2)+"\n")
    print("Passed",out/"report.json",flush=True)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--out",type=Path)
    parser.add_argument("--headless",action="store_true",help="Skip GPU renders")
    parser.add_argument("--witchlight",help="Witchlight build already cloned to OUT/project")
    parser.add_argument("--ledger-only",action="store_true",help="Audit an earlier synthetic proof in --out")
    args=parser.parse_args()
    if args.ledger_only:
        assert args.out and not args.witchlight
        plan=json.loads((args.out/"report.json").read_text())["plan"]
        print(json.dumps(verify_ledger(args.engine,args.out.resolve(),plan),indent=2))
    elif args.out:
        verify(args.engine,args.out.resolve(),args.headless,args.witchlight)
    else:
        assert not args.witchlight, "select a private copy with --out"
        with TemporaryDirectory() as folder:
            verify(args.engine,Path(folder),args.headless,None)

