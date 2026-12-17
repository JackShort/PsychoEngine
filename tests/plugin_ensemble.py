"""Exercise fixed, placed ACT1 poses on an isolated copy of a crowd project."""
import base64
import copy
import json
import os
from pathlib import Path
import subprocess

from engine_fixture import fixture, ROOT
from motion_roster import copy_project

OUT=Path(os.environ.get("ENSEMBLE_PROOF",ROOT/"target/ensemble-proof")).resolve()
SOURCE=Path(os.environ.get("ENSEMBLE_SOURCE",ROOT/"examples/four-banners")).resolve()

def sdk(p):
    host=p.mcp("plugin.inspect",sdk="rust")["host"]["simulation"]
    assert host["animation"]["actors"]["part"]=="Cast"
    dest=p.temp/"sdk"
    dest.mkdir()
    for path,source in host["files"].items():
        (dest/path).write_text(source)
    guest=p.temp/"crowd.rs"
    guest.write_bytes((ROOT/"tests/fixtures/pose_roster.rs").read_bytes())
    wasm=guest.with_suffix(".wasm")
    subprocess.run(["rustc","--target","wasm32-unknown-unknown","--edition","2024",
        "--crate-type=cdylib","-C","panic=abort","-C","opt-level=s",
        "-C","link-arg=-zstack-size=131072","-C","strip=symbols",guest,"-o",wasm],
        cwd=p.temp,check=True)
    imports=["psy_v2."+n for n in ("frame","members","get","joint_read","joint_write","publish")]
    grants=sorted({i["requires"] for i in host["imports"] if i["name"] in imports})
    sim=dict(systems=["prePhysics","animation","postPhysics"],
        systemFuel=dict(prePhysics=500000,animation=1800000,postPhysics=4000000),
        channels=dict(attachments=dict(maxBytes=256*24*4)),
        components=dict(Profile=dict(fields=dict(
            meta=dict(type="u32",count=5),mesh=dict(type="u32",count=8)))))
    manifest=dict(abi=2,version="1.0.0",profile="simulation-v2",simulation=sim,
        targets=["headless","web"],limits=dict(fuel=4000000,memoryPages=8,hostCalls=16000,outputs=512),
        capabilities=grants,imports=imports)
    return dict(id="cast-probe",manifest=manifest,grants=grants,
                wasm=base64.b64encode(wasm.read_bytes()).decode())

def records(c,rev,**params):
    rows=[]
    cursor=None
    while True:
        args=dict(params,revision=rev,part="Cast",limit=90)
        if cursor:
            args["cursor"]=cursor
        page=c("plugin.animation.inspect",**args)
        rows.extend(page["rows"])
        cursor=page["cursor"]
        if not cursor:
            assert len(rows)==page["total"]
            return rows

def author(p):
    c=p.call
    p.root=p.temp/"crowd"
    copy_project(SOURCE,p.root)
    p.session=None
    opened=c("session.open",project=str(p.root),requestKey="source")
    p.session=opened["session"]
    rev=opened["revision"]
    roster=c("battle.roster",run=c("run.start",revision=rev,seat=255,requestKey="initial")["run"],links=True)
    assert roster["people"]==200 and roster["riderMountLinks"]==40
    rows=records(c,rev)
    assert len(rows)==240 and len({r["entity"] for r in rows})==240
    models={r["asset"]:r["sourceDigest"] for r in rows}
    assert len(models)==2,models
    rig={}
    for asset,digest in models.items():
        c("plugin.animation.bind",asset=asset,base=rev,meshId="0"*64,dryRun=True,reject="meshId changed")
        rev=c("plugin.animation.bind",asset=asset,base=rev,meshId=digest,
              requestKey="bind-"+asset)["revision"]
        info=p.mcp("plugin.animation.inspect",revision=rev,asset=asset,limit=1)
        bone=rig[asset]=info["binding"]
        assert bone["bound"] and bone["meshId"]==digest
        assert bone["poseKeys"][0]["parent"] is None
    print("Imported",[(name,len(v["poseKeys"])) for name,v in rig.items()])
    roster_names={name for g in roster["links"] for name in g["members"]}
    mounts={pair["mount"]:pair["rider"] for g in roster["links"] for pair in g["riders"]}
    assert len(mounts)==40
    assert {r["entity"] for r in rows}==roster_names|mounts.keys()
    assert {r["entity"]:r["partner"] for r in rows if r["kind"]=="horse"}==mounts
    rows=records(c,rev)
    assert all(r["bound"] and r["meshId"]==models[r["asset"]] for r in rows)
    assert c("plugin.inspect",revision=rev)["mode"]=="available"
    module=sdk(p)
    rev=c("plugin.install",base=rev,requestKey="link",**module)["revision"]
    assert c("plugin.inspect",revision=rev)["mode"]=="passive"
    # The public Psychoscript guide should be executable as written.
    guide=(ROOT/"docs/animation-bindings.md").read_text().split("## Fixed actor placements")[1]
    example=guide.split("```js\n")[1].split("```")[0]
    authored=c("script.run",source=example,requestKey="profile-example")
    assert authored["calls"]==3
    rev=authored["result"]["revision"]
    bindings={}
    for i,row in enumerate(rows):
        detail=2 if i%15==0 else (1 if i%2 else 0)
        keys=rig[row["asset"]]["poseKeys"]
        # A root edit on mounts also exercises the paired rider's seat.
        node=0 if row["kind"]=="horse" else keys[3]["poseKey"]
        values=dict(mesh=row["meshWords"],meta=[row["assetKey"],row["tag"],node,len(keys),detail])
        bindings[row["entity"]]={module["id"]:{"Profile":values}}
    rev=c("scene.patch",base=rev,ops=[dict(op="game.set",field="passive.bindings",value=bindings)],
          requestKey="placements")["revision"]
    assert c("plugin.animation.inspect",asset=next(iter(rig)),limit=1)["active"]
    return rev,roster,rig,rows,bindings

def inspect(p,rev,roster):
    c=p.call
    run=c("run.start",revision=rev,seat=255,requestKey="cast")["run"]
    cursor=0
    frames={}
    for tick in (1,2,8,9,34,35,56,57,70):
        result=c("run.step",run=run,expectedTick=cursor,ticks=tick-cursor,requestKey=f"cast-{tick}")
        assert result["tick"]==tick and not result["error"],result
        cursor=tick
        frames[tick]=result["digest"]
        print("tick",tick,frames[tick][:12])
        if tick==8:
            snap=c("run.snapshot",run=run,expectedTick=tick,requestKey="checkpoint")["snapshot"]
    controls=c("play.inspect",run=run)["jointControls"]
    assert controls["count"]==controls["placements"]==240 and controls["omitted"]==176
    assert all(r["owner"]=="cast-probe" and r["sourceTick"]==70 for r in controls["rows"])
    checked=c("battle.roster",run=run)
    assert checked["identityDigest"]==roster["identityDigest"] and checked["people"]==200
    c("run.restore",run=run,snapshot=snap,expectedTick=70,requestKey="resume")
    again=c("run.step",run=run,ticks=62,expectedTick=8,requestKey="resumed")
    assert again["digest"]==frames[70]
    c("run.seek",run=run,tick=34,expectedTick=70,requestKey="seek")
    assert c("run.step",run=run,ticks=36,expectedTick=34,requestKey="replayed")["digest"]==frames[70]
    return run,frames

def reject_overrun(p,rev,expected):
    # Failure occurs after moving 200 controller subjects and proposing all
    # 240 edits. Neither the controller nor the animation layer may advance.
    c=p.call
    capped=c("plugin.budget",base=rev,id="cast-probe",
             budget=dict(systemFuel=dict(postPhysics=1)),requestKey="short")["revision"]
    zero=c("run.start",revision=capped,seat=255,requestKey="fuel")
    bad=c("run.step",run=zero["run"],expectedTick=0,ticks=1,requestKey="exhaust")
    error=bad["error"]
    assert bad["tick"]==0 and bad["digest"]==zero["digest"]
    assert "PostPhysics" in error and "fuel" in error.lower(),error
    assert c("play.inspect",run=zero["run"])["jointControls"]["count"]==0
    reset=c("plugin.budget",base=capped,id="cast-probe",
            budget={},requestKey="uncap")["revision"]
    ready=c("run.start",revision=reset,seat=255,requestKey="ready")
    again=c("run.step",run=ready["run"],expectedTick=0,ticks=2,requestKey="recovered")
    assert again["digest"]==expected
    return reset,error

def reject_stale(p,rev,bindings):
    changed=copy.deepcopy(bindings)
    target=max(changed)
    changed[target]["cast-probe"]["Profile"]["mesh"][7]^=1
    c=p.call
    altered=c("scene.patch",base=rev,requestKey="altered",
        ops=[dict(op="game.set",field="passive.bindings",value=changed)])
    zero=c("run.start",revision=altered["revision"],seat=255,requestKey="stale")
    bad=c("run.step",run=zero["run"],expectedTick=0,ticks=1,requestKey="try-stale")
    assert bad["digest"]==zero["digest"] and bad["tick"]==0 and "status 65" in bad["error"],bad["error"]
    return bad["error"]

def test():
    with fixture("cast-test") as (p,browser):
        rev,roster,rig,rows,bindings=author(p)
        run,frames=inspect(p,rev,roster)
        print("Replayed",len(rows),"pinned actors",frames[70])
        proof=dict(placements=rows,frames=frames,roster=roster["identityDigest"],profiles=rig)
        if p.client:
            p.export(rev)
            proof["compare"]=p.compare(run)
            print(proof["compare"][-120:])
        rev,proof["overrun"]=reject_overrun(p,rev,frames[2])
        proof["rejected"]=reject_stale(p,rev,bindings)
        OUT.mkdir(parents=True,exist_ok=True)
        (OUT/"native.json").write_text(json.dumps(proof,indent=2))
        if browser:
            print(p.node("plugin_ensemble.mjs",p.base,OUT))

if __name__=="__main__":
    test()
