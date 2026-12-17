"""Qualify a local package with an isolated public SDK and export Windward."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys

from numerics import (ROOT, PERMISSIONS, guestbuild, actor, banner, sail, mantle, pressure,
                      transfer, garment, seams, folded, crossing, ground, wind, concurrent, mini_parity, preview, controls,
                      exhaustion, cosmetic)
from grouped import grouped
from build import sdk_types, VERSION, DEFORM, build, declarations, simulation
from examples.yard.loom import model,bound
from routes import muster, cache
from rider import run as courier
from shadows import control
from continuity import verify as continuity

YARD = ROOT / "examples/yard"
GRANT = {"cloth": sorted(PERMISSIONS)}
PUBLIC_KIT = "8d3c79e7bcbd4fee35cbfc56949f6ac1459bf653f178980736ca8bc88b0e8c24"


def verify_sdk(home, pin):
    check = subprocess.check_output([sys.executable, "-B", str(home/"scripts/plugin-sdk.py"),
                                     str(home), "--verify", "--expect", pin])
    report = json.loads(check)
    assert guestbuild.cli() == (home/"engine").resolve() and report["sha256"] == pin
    return {k:report[k] for k in ("release", "sha256", "entries")}


def add(project, revision, key):
    return project.call("plugin.package.install", base=revision, path=str(ROOT), allow=GRANT,
                        requestKey=key)["revision"]


def install(p):
    assert (ROOT/"lib/cloth.d.ts").read_text()==declarations.render(simulation())
    compiled = build(p, write_files=False)
    assert compiled == guestbuild.guest_payload(ROOT), "Rebuild with this reviewed SDK first"
    assert not p.call("plugin.inspect")["plugins"] and not p.call("plugin.package.list")["lock"]
    plan = p.call("plugin.package.install", path=str(ROOT), base=p.base, dryRun=True)["details"]
    assert plan["status"] == "review_permissions" and not plan["executed"]
    denied = p.call("plugin.package.install", path=str(ROOT), base=p.base, requestKey="deny",
                    allow={"cloth":sorted(PERMISSIONS-{"body.actuate"})}, reject="body.actuate")
    assert p.call("session.attach")["revision"] == p.base
    rev = add(p, p.base, "install")
    stock=sdk_types(p)
    assert (ROOT/"lib/extensions.d.ts").read_bytes()==stock
    test = p.call("plugin.package.test", id="cloth", examples=True)
    assert test["ok"] and test["examples"]["passed"] and test["tests"][0]["passed"] >= 4
    lock = p.call("plugin.package.list")["lock"]["cloth"]
    definition = p.call("plugin.inspect")["plugins"][0]
    assert definition["id"] == "cloth" and lock["version"] == VERSION
    sample = p.call("script.run",source=(ROOT/"examples/use.psy").read_text(),input={},
                    requestKey="probe")["result"]
    assert sample["mask"] == 126 and sample["openingM"] > .08
    wasm = (ROOT/"lib/cloth.wasm").read_bytes()
    return rev, dict(version=VERSION,package=lock["sha256"],manifest=definition["digest"],
                     wasmSha256=guestbuild.sha(wasm),wasmBytes=len(wasm),permissions=GRANT,
                     denied=denied["message"],tests=test["tests"],examples=test["examples"],
                     sdkTypes=dict(bytes=len(stock),sha256=guestbuild.sha(stock)),
                     gpu=compiled["manifest"]["gpu"]["budget"],sample=sample)


def cook_checks(p,folder):
    # Load by absolute file path to avoid colliding with the local tests folder.
    spec=importlib.util.spec_from_file_location("fabric_checks",ROOT/"cook/tests.py")
    module=importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    subprocess.run([sys.executable,"-B",str(ROOT/"cook/tests.py"),str(folder/"cook")],check=True)
    subprocess.run([sys.executable,"-B",str(ROOT/"cook/mesh_tests.py")],check=True)
    subprocess.run([sys.executable,"-B",str(ROOT/"cook/texture_tests.py")],check=True)
    report=json.loads((folder/"cook/report.json").read_text())
    report["simulation"]=module.dynamic(p)
    guestbuild.write(folder/"cook/report.json",report)
    return dict(mapping=[row["report"]["mapping"] for row in report["cape"]],
                rejected=[item["code"] for item in report["errors"]],maps=report["maps"],
                **report["simulation"])


def malformed(p):
    suite = {}
    invalid = [actor(banner(),name=f"banner{i}") for i in range(5)]
    absent = actor(banner())
    absent["components"]["Anchors"]["spaces"][0] = 3
    excess = [actor(mantle(), name=f"coat{i}") for i in range(4)]
    for row in excess:
        row["components"]["Fabric"].pop("supports")
    cases = [("panels",invalid,31),("pose", [absent],46),("fuel",excess,52)]
    before = p.call("session.attach")["revision"]
    for label, rows, status in cases:
        case = dict(ticks=1, entities=rows)
        failed = p.call("plugin.run", id="cloth", case=case, reject=f"status {status}")
        suite[label] = dict(error=failed["message"],affected=[row["id"] for row in rows])
        assert p.call("session.attach")["revision"] == before
    return suite


def stage(p,home,tag,indexed=True):
    library = (home/"examples/programs/lib/scene.psy").read_text()
    source = library + "\n" + (ROOT/"examples/plan.psy").read_text()+"\n"+(YARD/"author.psy").read_text()
    data = {}
    if indexed:
        canvas, cloak = sail(threshold=49), mantle()
        if DEFORM:
            canvas=model(p,canvas,"mainsail",1)
            cloak=model(p,cloak,"velvet",0)
            data["projection"]=dict(sail=canvas["projection"],mantle=cloak["projection"])
        else:
            # Included sentinels exercise untouched rigid parts and a sparse slot.
            canvas["records"]["Scatter"]=dict(slot=1,count=5,map=[0,0xffffffff,6,5,2]+[0xffffffff]*507)
        patterns = dict(sail=canvas["records"], mantle=cloak["records"],
                        seam=canvas["ids"]["seams"]["curved"],clasp=cloak["ids"]["attachments"]["clasp"])
        params = dict(patterns=patterns,gameplay=(YARD/"game.psy").read_text())
        if DEFORM:
            params.update(models=dict(sail=canvas["visual"],mantle=cloak["visual"]))
        guestbuild.write(p.temp/"patterns.json", dict(sail=canvas,mantle=cloak))
        data["assets"] = {k:{name:a[name] for name in ("assetSha256","restSha256","bindingSha256")}
                          for k,a in (("sail",canvas),("mantle",cloak))}
    else:
        params = dict(fallback=(YARD/"fallback.psy").read_text())
    staged = p.call("script.run",source=source,input=params,requestKey="scene-"+tag)["result"]
    assert "revision" in staged, staged
    rev = staged["revision"]
    if indexed:
        ui = dict(version=1,jsx=(YARD/"game.jsx").read_text(),css=(YARD/"game.css").read_text(),
                  initial={}, fonts={"figures":"builtin:mono"},hotKeys={"Escape":"back","Back":"back"})
        rev = p.call("ui.set", base=rev, source=ui, requestKey="controls")["revision"]
        if DEFORM:
            data["stream"]=bound(p,rev,dict(mantle=cloak,sail=canvas))
    p.export(rev,tag)
    data.update(build=p.build,revision=rev,dist=str(p.dist))
    guestbuild.write(p.temp/(tag+".json"), data)
    return data


def replay(p, demo):
    run = p.call("run.start", build=demo["build"],seat=0,requestKey="replay")["run"]
    for t, name in ((48,"stitch"),(82,"tear"),(112,"turn"),(142,"view"),(180,"clasp"),
                    (194,"mend"),(205,"view")):
        for tick, value in ((t,{name:1}),(t+1,{})):
            key = "input-"+str(tick)
            cmd = dict(action="input",id=key,tick=tick,input=value)
            p.call("run.input",run=run,expectedTick=0,command=cmd,requestKey=key)
    output = {}
    def advance(a,b,key):
        r = p.call("run.step",run=run,ticks=b-a,expectedTick=a,requestKey=key)
        assert r["tick"]==b and not r.get("error"), r.get("error")
        snap = p.call("play.inspect",run=run)
        channel = snap["extensions"]["cloth"]["channels"]["deformation"]
        assert channel["tick"] == b and channel["used"] == 44032
        assert not snap["state"]["failed"]
        return dict(tick=b,digest=r["digest"],state=snap["state"],revision=channel["revision"])
    start = 0
    for tick in (42,70,109,144,179,180,181,207,220):
        output[tick] = advance(start,tick,"native-"+str(tick))
        start = tick
        if tick == 70:
            snapshot = p.call("run.snapshot",run=run,expectedTick=tick,requestKey="save")["snapshot"]
    assert not output[42]["state"]["cut"] and output[70]["state"]["cut"]
    assert output[109]["state"]["opening"] > 45
    assert not output[180]["state"]["released"] and output[181]["state"]["released"]
    assert not output[220]["state"]["cut"]
    recording = p.call("run.recording",run=run)["recording"]
    p.call("run.restore",run=run,snapshot=snapshot,expectedTick=220,requestKey="restore")
    assert advance(70,220,"resume") == output[220]
    p.call("run.seek",run=run,expectedTick=220,tick=42,requestKey="rewind")
    assert advance(42,220,"seek") == output[220]
    guestbuild.write(p.temp/"recording.json",recording)
    guestbuild.write(p.temp/"checkpoints.json",output)
    return dict(digest=output[220]["digest"],restored=True,seek=True,claspVisible=181,
                widthCm=output[109]["state"]["opening"])


def qualify(folder, home, pin, browser=False):
    folder.mkdir(parents=True)
    sdk = verify_sdk(home,pin)
    p = guestbuild.Project(folder)
    revision, package = install(p)
    report = dict(sdk=sdk,package=package,invalid=malformed(p),cook=cook_checks(p,folder))
    source=(home/"examples/programs/lib/scene.psy").read_text()+"\n"+(YARD/"author.psy").read_text()
    missing=p.call("script.run",source=source,input=dict(fallback=(YARD/"fallback.psy").read_text()),
                   requestKey="unfitted")["result"]
    assert missing["status"]=="missingBakedAsset" and missing["id"]=="canvas"
    assert p.call("session.attach")["revision"]==revision
    report["missing"]=missing
    for test in (pressure,transfer,seams,garment,folded,crossing,ground,wind,concurrent,mini_parity,
                 preview,controls,exhaustion,cosmetic,grouped):
        report[test.__name__] = test(p)
        print(test.__name__,"passed",flush=True)
        guestbuild.write(folder/"measurements.json",report)
    # Remove before staging the baseline. Reinstall only after a complete,
    # separately verified zero-plugin export has been created.
    p.call("plugin.package.remove",id="cloth",base=revision,requestKey="remove")
    assert not p.call("plugin.inspect")["plugins"] and not p.call("plugin.package.list")["lock"]
    fallback = p.call("script.run",source=(YARD/"prepare.psy").read_text(),input={},
                      requestKey="prepare")["result"]
    report["fallback"] = fallback
    baseline = stage(p,home,"baked",False)
    print("baked",baseline["build"],flush=True)
    add(p,baseline["revision"],"reinstall")
    assert p.call("plugin.package.list")["lock"]["cloth"]["sha256"] == package["package"]
    live = stage(p,home,"demo")
    print("live",live["build"],flush=True)
    report["replay"] = replay(p,live)
    report["cache"] = cache(p)
    if DEFORM:
        report["control"] = control(p,live)
    report["muster"] = muster(folder,home,GRANT,package["package"])
    report["independent"] = muster(folder,home,GRANT,package["package"],independent=True)
    report["rider"] = courier(folder/"rider",home)
    subprocess.run([sys.executable,"-B",str(ROOT/"tests/fastener.py"),str(folder/"rider")],check=True)
    for name in ("capsule","hull"):
        subprocess.run([sys.executable,"-B",str(ROOT/("tests/"+name+".py")),str(folder/(name+".json"))],check=True)
    report["transition"] = continuity(folder/"transition")
    guestbuild.write(folder/"measurements.json",report)
    subprocess.run([sys.executable,"-B",str(ROOT/"tests/fuel.py"),str(folder)],check=True)
    if browser:
        subprocess.run(["node",str(ROOT/"tests/zero.mjs"),str(folder)],check=True)
        subprocess.run(["node",str(ROOT/"tests/browser.mjs"),str(folder)],check=True)
        for extras in ([], ["--compact"]):
            subprocess.run(["node",str(ROOT/"tests/courier.mjs"),str(folder/"rider"),*extras],check=True)
        if DEFORM:
            subprocess.run(["node",str(ROOT/"tests/shadows.mjs"),str(folder)],check=True)
        subprocess.run(["node",str(ROOT/"tests/muster.mjs"),str(folder)],check=True)
        subprocess.run(["node",str(ROOT/"tests/muster.mjs"),str(folder),"both","independent"],check=True)
    assert verify_sdk(home,pin) == sdk
    guestbuild.write(folder/"sdk-after.json",sdk)
    print("Verified",folder,flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out",type=Path,help="New, isolated directory outside the SDK and package")
    parser.add_argument("--expect",default=os.environ.get("PIN",PUBLIC_KIT))
    parser.add_argument("--browser",action="store_true")
    args = parser.parse_args()
    qualify(args.out.resolve(),Path(os.environ["ENGINE_HOME"]).resolve(),args.expect,args.browser)
