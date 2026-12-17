"""Summarize a completed weather study without replaying or changing its builds."""
from hashlib import sha256
import argparse
import json
from pathlib import Path

SAMPLE_TICKS = (2, 602, 902, 1202, 1203)


def read(path):
    return json.loads(path.read_text())


def hashfile(path):
    return sha256(path.read_bytes()).hexdigest()


def pick(value, *names):
    return {k: value[k] for k in names}


def report(folder, name="active"):
    receipt = read(folder / (name + ".json"))
    player = Path(receipt["root"]) / ("app-" + receipt["build"])
    runtime = hashfile(player / "player_bg.wasm")
    material = pick(receipt, "name", "tag", "build", "inputs", "layers")
    material["player"] = runtime
    material["samples"] = []
    material["recording"] = receipt["recording"]["integrity"]
    material["sound"] = pick(receipt["mix"], "scheduled", "clipped", "firstSignal", "dropped")
    for row in receipt["observations"]:
        if row["tick"] not in SAMPLE_TICKS:
            continue
        state = row["state"]
        sample = pick(row, "tick", "digest")
        sample["core"] = pick(state["core"], "wind", "rain", "snow", "clouds", "extinction")
        if name == "active":
            sample["sample"] = pick(state["reading"], "tick", "rain", "snow", "mean", "gust",
                                    "wind", "wetness", "standing", "snowCover")
            sample["covered"] = pick(state["shelter"], "rain", "snow", "sheltered")
            sample["budget"] = state["budget"]
        material["samples"].append(sample)
    material["profiles"] = {}
    for profile in ["standard", "compact"]:
        frames = read(folder / name / profile / "frames.json")
        assert frames["build"] == receipt["build"]
        d = pick(frames, "quality", "width", "height", "device", "replay")
        d["peakFrameMemoryEstimate"] = max(frame["bytes"] for frame in frames["frames"])
        if "measure" in frames:
            d["workload"] = pick(frames["measure"], "warm", "start", "frames", "timingMs", "peakBytes")
            d["workload"]["synchronized"] = frames["measure"].get("synchronized", False)
        if name == "active":
            package = frames["frames"][0]["extensions"]["packages"][0]
            d["installed"] = pick(package, "digest", "bytes")
            d["layers"] = frames["frames"][0]["stats"][11]
            d["optics"] = {}
            for frame in frames["flight"]:
                d["optics"][frame["id"]] = {k: frame["metrics"][k]["mean"]
                                              for k in ("transmittance", "opticalDepth")}
            stage = next(x for x in frames["frames"] if x["id"] == "exposed")
            d["precipitation"] = dict(airborne=stage["stats"][:3], impacts=stage["stats"][3:6],
                                      blocked=stage["stats"][6:9], sites=stage["receivers"])
        material["profiles"][profile] = d
    return material


def compare(folder):
    data = {name: report(folder, name) for name in ("baseline", "active", "restored")}
    control, active, removed = data["baseline"], data["active"], data["restored"]
    assert control["build"] == removed["build"]
    assert control["samples"] == removed["samples"]
    assert control["player"] == active["player"] == removed["player"]
    data["matched"] = {}
    for name, rows in read(folder / "comparison.json").items():
        assert all(x["reset"] < 1e-5 for x in rows)
        data["matched"][name] = dict(images=len(rows), identical=sum(r["sameBytes"] for r in rows),
                                      maxReset=max(r["reset"] for r in rows),
                                      maxChanged=max(r["changed"] for r in rows))
    live = read(folder / "active/live.json")
    assert live["build"] == active["build"] and live["instance"] == live["reconnect"]["instance"]
    data["live"] = []
    for frame in live["frames"]:
        assert frame["nativeDigest"] == frame["digest"] and frame["sameReadings"]
        data["live"].append(pick(frame["stamp"], "frame", "tick", "sampleTicks", "alpha", "gpuFrame"))
    data["cinema"] = {}
    for mode in ["weather", "flight"]:
        sequence = read(folder / ("active/" + mode + "-replay.json"))
        assert sequence["audit"]["valid"]
        data["cinema"][mode] = dict(ticks=sequence["ticks"], hash=sequence["sheetSha256"],
                                    compared=sequence["audit"]["compared"])
    data["recovery"] = read(folder / "active/recovery.json")
    assert data["recovery"]["build"] == active["build"]
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("harbour", type=Path)
    parser.add_argument("mountain", type=Path)
    parser.add_argument("two", type=Path, help="Second cloud layer on the same harbour")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    result = dict(harbour=compare(args.harbour), mountain=compare(args.mountain),
                  upper=report(args.two))
    variants = [result["harbour"]["active"], result["mountain"]["active"], result["upper"]]
    for value in variants[1:]:
        assert value["player"] == variants[0]["player"]
        for key in ("pin", "manifest", "wasm", "game", "location"):
            assert value["inputs"][key] == variants[0]["inputs"][key], key
        for quality in ("standard", "compact"):
            assert value["profiles"][quality]["installed"] == variants[0]["profiles"][quality]["installed"]
    assert result["upper"]["profiles"]["standard"]["layers"] == 2
    assert result["upper"]["profiles"]["compact"]["layers"] == 1
    args.out.write_text(json.dumps(result, indent=2) + "\n")
    print("Checked both presets, two layers, both profiles, runtime recovery and replay", args.out)


if __name__ == "__main__":
    main()
