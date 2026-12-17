"""Make an offline, read-only comparison from a verified display-grid run."""
import argparse
import hashlib
import json
import math
import shutil
import struct
import tempfile
from pathlib import Path


def load(path):
    return json.loads(path.read_bytes())


def verify_png(src, dest, size):
    data = src.read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n" or list(struct.unpack(">II", data[16:24])) != size:
        raise ValueError(f"Unexpected image for {src.name}")
    dest.write_bytes(data)


def collect(grid, live, out):
    result = load(grid / "summary.json")
    sdk = load(live / "pins.json")
    for name in ("release", "player", "sdk"):
        if sdk[name] != result[name]:
            raise ValueError(f"Mismatched {name} in the live run")
    frames = {}
    for summary in result["profiles"]:
        profile = summary["profile"]
        assert profile in ("standard", "compact") and profile not in frames
        comp = summary["comparison"]
        assert summary["cpuReferenceCells"] == 256 and summary["cellMaxAbs"] <= 1e-5
        assert comp["profile"] == profile
        rows = []
        for folder, enabled in [(grid, True), (grid/"off", False)]:
            trace = load(folder / f"{profile}-frames.json")
            assert trace["enabled"] is enabled
            assert trace["profile"] == profile and trace["build"] in comp["builds"]
            assert trace["release"] == result["release"] and trace["player"] == result["player"]
            assert [trace["width"], trace["height"]] == summary["size"]
            by_label = {r["label"]: r for r in trace["frames"]}
            assert len(by_label) == len(trace["frames"])
            rows.append(by_label)
        on, off = rows
        assert on["hold"]["field"] == on["paused"]["field"]
        assert not any(on["clear"]["field"]["markers"])
        for label in ("repeat", "restored"):
            assert on[label]["rgbaSha256"] == on["jump"]["rgbaSha256"]
            assert on[label]["field"] == on["jump"]["field"]
            assert comp["replay"][label]["changed"] == 0
        assert on["otherView"]["field"] == on["jump"]["field"]
        active = load(live / f"{profile}-results.json")["results"]
        assert [r["applied"] for r in active] == [True, False]
        assert active[0]["cellMaxAbs"] < 1e-5
        frames[profile] = {"live": active, "cellError": summary["cellMaxAbs"],
                           "browser": summary["browser"], "pairs": {}}
        for label in ("early", "raised", "paused", "hold", "jump", "clear", "restored"):
            control = "jump" if label == "restored" else label
            a, b = on[label], off[control]
            assert a["camera"] == b["camera"] and a["tick"] == b["tick"]
            for k in ("source", "extra"):
                assert a["sha"][k] == b["sha"][k]
            pixels = comp["effects"][control]
            cells = a["field"].get("cells", [])
            if label == "clear":
                assert not cells and pixels["changed"] == 0
            else:
                assert len(cells) == 64 and pixels["visible"] > 0
                assert all(len(c)==4 and all(math.isfinite(x) for x in c) for c in cells)
            files = []
            for root, key, row, suffix in [(grid, label, a, "on"), (grid/"off", control, b, "off")]:
                assert row["filename"] == f"{profile}-{key}.png"
                target = f"{profile}-{key}-{suffix}.png"
                verify_png(root/row["filename"], out/target, summary["size"])
                files.append(target)
            frames[profile]["pairs"][label] = {
                "tick": a["tick"], "gpuFrame": a["frame"], "size": summary["size"],
                "images": files, "pixels": pixels, "threshold": comp["threshold"], "cells": cells,
                "camera": a["camera"], "raw": [a["rgbaSha256"],b["rgbaSha256"]],
                "source": a["sha"]["source"], "extra": a["sha"]["extra"]}
    assert set(frames) == {"standard", "compact"}
    data = json.dumps(frames, allow_nan=False, indent=2)
    for term in ("file:/", "/Users/", "127.0.0.1", "/private/", "sessionId"):
        if term in data:
            raise ValueError("Unexpected private data in review")
    (out/"pairs.json").write_text(data+"\n")
    for item in ("summary.json", "pressure.json"):
        shutil.copyfile(grid/item, out/item)
    html = Path(__file__).with_suffix(".html").read_text()
    (out/"index.html").write_text(html.replace("/*GRID_PAIRS*/null", data.replace("<",r"\u003c")))
    entries = [hashlib.sha256(p.read_bytes()).hexdigest()+"  "+p.name for p in sorted(out.iterdir())]
    (out/"SHA256SUMS").write_text("\n".join(entries)+"\n")
    print(f"Verified {len(entries)} artifacts across {len(frames)} profiles.")


if __name__=="__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("grid", "live", "out"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    if not __debug__ or args.out.exists():
        parser.error("Use assertions and a fresh output directory")
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.out.parent) as scratch:
        dest = Path(scratch)/"review"
        dest.mkdir()
        collect(args.grid,args.live,dest)
        dest.rename(args.out)
