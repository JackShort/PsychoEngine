"""Collect a local review copy of a completed run, excluding projects and code."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import shutil

def archive(root, out):
    files = {f:f for f in ("steps.json","qualification-input.json","evidence.json")}
    files.update({
        "falls.png":"vfx-f/views-standard/sheet.png",
        "portal.png":"vfx-portal/views-standard/sheet.png",
        "iris.mp4":"vfx-portal/motion/iris.mp4",
        "ribbons.png":"vfx-knots/standard-42.png",
        "lighting/lighting.json":"lighting/lighting.json",
    })
    for profile in ("standard","compact"):
        for kind in ("amber","blue","restored","screen","occluded","idle"):
            name = f"lighting/{profile}/{kind}.png"
            files[name]=name
        for file in ("native.png","muted.png","restored.png","cleared.png","native-light-proof.json"):
            files[f"lights/{profile}/{file}"]=f"vfx-lamps/{profile}/{file}"
    for name in ("qualification.json","falls-atlas.png","falls-atlas.json","falls-mask.png",
                 "falls-24.webm","falls-60.webm"):
        files["bake/"+name]="baking/evidence/"+name
    def load(name):
        return json.loads((root/name).read_bytes())
    checks, sealed, result = map(load, ("steps.json","qualification-input.json","evidence.json"))
    assert checks["report"]["exit"] == 0
    assert all(c["exit"]==0 for c in checks.values())
    assert sealed["sdk"] == result["sdk"] and sealed["version"] == result["packageVersion"]
    assert result["film"]["release"]==result["release"] and result["film"]["player"]==result["player"]
    assert result["lights"]["build"]==load("vfx-lamps/author.json")["build"]
    if "moduleEvents" in result:
        files["events/control.json"]="vfx-module-events/event-control.json"
        for profile in ("standard","compact"):
            for label in ("pending","paused","born","glowing","cleared","from-pending","from-paused"):
                files[f"events/{profile}/{label}.png"]=f"vfx-module-events/event-{profile}-{label}.png"
            files[f"events/{profile}/off.png"]=f"vfx-module-events/event-off/event-{profile}-glowing.png"
            files[f"events/{profile}/pixels.json"]=f"vfx-module-events/event-{profile}-pixels.json"
    if "epochs" in result:
        files["epochs.json"]="vfx-epochs/epochs.json"
        files["swaps/live.json"]="vfx-live-input/live-input.json"
        for profile in ("standard","compact"):
            for name in ("report.json","project.png","fallback.png","restored.png"):
                files[f"swaps/{profile}/{name}"]=f"vfx-products/{profile}/{name}"
    if "choices" in result:
        for profile in ("standard", "compact"):
            files[f"choices/{profile}.json"]=f"vfx-choices/choices-{profile}.json"
            for frame in load(f"vfx-choices/choices-{profile}.json")["frames"]:
                filename=f"choices-{profile}-{frame['label']}.png"
                assert frame["filename"]==filename and Path(filename).name==filename
                files[f"choices/{profile}/{frame['label']}.png"]=f"vfx-choices/{filename}"
    stamps = {}
    for name, relative in sorted(files.items()):
        data=(root/relative).read_bytes()
        assert data,relative
        if name.endswith(".json"):
            json.loads(data)
            assert not any(k in data for k in (b"/Users/",b"/home/",b"file://")), relative
        stamps[name]=sha256(data).hexdigest()
    assert result["film"]["mp4"]==stamps["iris.mp4"]
    assert result["waterfall"]["384"]["profiles"]["standard"]["sheet"]==stamps["falls.png"]
    out.mkdir(parents=True,exist_ok=False)
    for name, relative in sorted(files.items()):
        path=out/name
        path.parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(root/relative,path)
        assert sha256(path.read_bytes()).hexdigest()==stamps[name]
    (out/"hashes.json").write_text(json.dumps(stamps,indent=2)+"\n")
    print(len(stamps),"artifacts,",len(checks),"steps,",result["release"])

if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument("run",type=Path)
    cli.add_argument("out",type=Path)
    args=cli.parse_args()
    archive(args.run,args.out)
