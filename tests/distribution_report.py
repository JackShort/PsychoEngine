"""Reduce a clean install test to replayable facts without local session data."""
from pathlib import Path
import argparse
import base64
import subprocess
import hashlib
import json

def read(path):
    return json.loads(path.read_bytes())

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def report(fixtures,trial,destination):
    prep,live,capture = (read(trial/(key+".json")) for key in ("prepared","browser","capture"))
    version = prep["version"]
    proof = read(fixtures/("local-evidence-"+version+".json"))
    target = prep["inventory"]["target"]
    package = proof["packages"][target]
    assert proof["fixture"] is True
    assert proof["api"]["schema"]==prep["schema"]
    assert prep["inventory"]["verified"] and prep["inventory"]["signingKey"]==proof["signed"]["publicKey"]
    assert prep["inventory"]["files"]==package["inventory"]["entries"]
    for name,sha in proof["signed"]["files"].items():
        assert digest(fixtures/("v"+version)/name)==sha
    assert prep["build"]==live["build"]==capture["build"]
    assert capture["instance"]==live["instance"] and capture["stamp"]==live["frame"]
    frame = capture["stamp"]
    assert frame["gpuFrame"]==capture["passes"]["graph"]["frame"]==capture["renderer"]["frame"]
    assert frame["tick"]==capture["gameplay"]["tick"] and frame["input"]["moveY"]==1
    assert live["state"]==capture["gameplay"]["state"] and live["state"]["travel"]>0
    assert live["reconnected"]["frame"]>frame["frame"] and live["reconnected"]["tick"]>frame["tick"]
    assert "Standalone player passed "+prep["build"] in live["standalone"]
    assert "ocean" in prep["plugins"] and prep["mcp"]["changes"]>=1
    if "sea" in live["state"]:
        assert live["state"]["sea"]=="ocean" and live["state"]["wave"]!=prep["state"]["wave"]
    # Each artifact.read verifies the engine's BLAKE3 content address. Check
    # every returned slice, reconstruct the PNG and give it an independent SHA.
    home=(trial/"empty home").resolve()
    exe=home/".local/share/psychoengine/bin/pe"
    png=bytearray()
    while True:
        req=dict(session=prep["session"],id=live["image"],offset=len(png),bytes=262144)
        page=json.loads(subprocess.check_output([exe,"artifact.read",json.dumps(req)],cwd=home,
                    env=dict(HOME=str(home),PATH=str(exe.parent),PSYCHOENGINE_BROWSER_OFFLINE="1"),timeout=30))
        assert page["digest"]==capture["artifact"]["digest"] and page["offset"]==len(png)
        png.extend(base64.b64decode(page["data"],validate=True))
        if page["next"] is None:
            break
        assert len(png)==page["next"] and page["data"]
    assert len(png)==capture["artifact"]["bytes"] and png.startswith(b"\x89PNG\r\n\x1a\n")
    def stamp(name):
        row=live[name]
        return {field:row[field] for field in ("frame","gpuFrame","sampleTicks","tick","alpha")}
    def player(state):
        return {k:state[k] for k in ("travel","phase","wave","sea") if k in state}
    data = dict(version=version,target=target,fixture=True,registry=prep["registry"],
        api=prep["schema"],archiveDigest=proof["signed"]["files"][package["archive"]],
        inventory=prep["inventory"]["files"],licenseStatus=prep["inventory"]["licenseStatus"],
        mcp=prep["mcp"],plugins={k:dict(version=v["version"],sha256=v["sha256"]) for k,v in prep["plugins"].items()},
        build=prep["build"],player=prep["player"],profile=capture["renderer"]["profile"],
        backend=capture["renderer"]["device"]["backend"],size=[capture["width"],capture["height"]],
        probe=prep["ocean"],initial=player(prep["state"]),before=stamp("before"),
        input=dict(moveY=1),presented=stamp("frame"),observed=player(live["state"]),
        pngSha256=hashlib.sha256(png).hexdigest(),passes=live["passes"],reconnected=stamp("reconnected"),
        sameInstance=True,standalone=True)
    if "versions" in prep:
        data.update(versions=[x["active"] for x in prep["versions"]],rejections=prep["rejected"],
                    sameInstanceAcrossRollback=True)
    destination.mkdir(parents=True,exist_ok=False)
    (destination/"receipt.json").write_text(json.dumps(data,indent=2,sort_keys=True)+"\n")
    (destination/"input.png").write_bytes(png)
    print("Verified",data["build"],"with",len(data["passes"]),"reported passes")
    return data

if __name__=="__main__":
    ap=argparse.ArgumentParser(description=__doc__)
    for key in ("fixtures","trial","out"):
        ap.add_argument(key,type=Path)
    args=ap.parse_args()
    if not __debug__:
        ap.error("Assertions must be enabled")
    report(args.fixtures,args.trial,args.out)
