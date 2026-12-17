"""Verify saved Harbour results across two WebGPU profiles and the native mix."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import wave

def read(file):
    return json.loads(file.read_bytes())

def digest(file):
    return sha256(file.read_bytes()).hexdigest()

def inventory(root):
    return {str(p.relative_to(root)):digest(p) for p in sorted(root.rglob("*")) if p.is_file()}

def verify(native, frames):
    route = read(native/"route.json")
    recorded = read(frames/"route.json")
    assert route["checkpoints"] == recorded["checkpoints"]
    assert route["lock"] == recorded["lock"] and len(route["lock"]) == 11
    assert route["build"] == recorded["build"]
    assert route["commands"] == recorded["commands"] and route["options"] == recorded["options"]
    binaries = inventory(native/"web")
    assert binaries and binaries == inventory(frames/"web")
    app = "app-" + route["build"] + "/"
    commit = {row["tick"]:row["digest"] for row in route["checkpoints"]}
    assert len(commit) == 21 and max(commit) == 120
    recovery = read(native/"restore.json")
    assert recovery["snapshotTick"] == 18
    assert [c["tick"] for c in recovery["matched"]] == [19,42,62,101,120]
    for row in recovery["matched"]:
        assert commit[row["tick"]] == row["digest"]
    issues = read(native/"summary.json")
    assert issues["tick"] == 120 and issues["open"] and not issues["issues"]
    effects = read(native/"effects.json")
    assert effects == read(frames/"effects.json")
    assert all(not item["lost"] for item in effects.values() if item)
    last = effects["120"]
    assert last["hits"] > 0 and last["children"] > 0 and last["spray"] > 0 and last["hz"] == 330
    audio = read(native/"chime-evidence.json")
    assert audio["playerSha256"] == binaries[app+"player_bg.wasm"]
    with wave.open(str(native/"chime.wav"),"rb") as stream:
        assert (stream.getnchannels(),stream.getsampwidth(),stream.getframerate(),stream.getnframes()) == (2,2,48000,96000)
        assert sha256(stream.readframes(stream.getnframes())).hexdigest() == audio["sha256"]
    assert audio["samples"] == 96000 and audio["peakError"] == 0 and audio["dropped"] == 0
    assert audio["blockSizes"] == [1,17,127,128,353,800,4096]
    assert (audio["starts"],audio["edits"],audio["stops"]) == (1,2,1)
    profiles = {}
    for key in ["standard","compact"]:
        report = read(frames/key/"frames.json")
        assert report["build"] == route["build"] and report["revision"] == recorded["revision"]
        assert report["compact"] == (key=="compact")
        rows = report["rows"]
        assert report["matched"] == len(rows) == len(commit)
        assert {r["tick"]:r["digest"] for r in rows} == commit
        assert all(r["state"].get("effect") == effects[str(r["tick"])] for r in rows)
        captures = {}
        for r in rows:
            if r.get("image"):
                assert r["image"] == "frame-"+str(r["tick"])+".png"
                captures[r["tick"]] = digest(frames/key/r["image"])
        assert list(captures) == route["options"]["captures"]
        passes = rows[-1]["resources"]["passes"]
        assert "plugin.vfx.sprite" in passes and "plugin.vfx.classify" in passes
        profiles[key] = dict(size=[report["width"],report["height"]],matches=len(rows),
                             finalPasses=len(passes),images=captures)
    limits = read(native/"host-limits.json")
    assert limits["systemFuelPerTick"] <= limits["systemLimit"]
    budget = read(native/"reservations.json")
    assert budget["fuel"] == limits["systemFuelPerTick"]
    return dict(build=route["build"],nativeRevision=route["revision"],captureRevision=recorded["revision"],
                filesMatched=len(binaries),manifestSha256=binaries[app+"manifest.json"],
                packages={k:{f:v[f] for f in ["version","sha256"]} for k,v in route["lock"].items()},
                reservations={k:v for k,v in budget.items() if k not in ["packages","limits"]},
                limit=limits["systemLimit"],profiles=profiles,restore=recovery,
                checkpoints=commit,effect=last,audio=audio)

if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("route",type=Path)
    ap.add_argument("--captures",type=Path,help="Separate run with byte-identical exports")
    args = ap.parse_args()
    print(json.dumps(verify(args.route,args.captures or args.route),indent=2))
