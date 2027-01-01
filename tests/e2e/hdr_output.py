"""Predict the presented HDR frames of tests/e2e/hdr-output.mjs with grade.inspect.

Each sample's scene-linear value goes through grade.inspect with the frame's
grade, exposure and the canvas headroom. Its `encoded` value must match what
the extended-range surface received within two code values of SDR white,
above white as well as below it. Without a folder it makes the scene and
plays it with hdr-output.mjs first.
"""
from pathlib import Path
import json, subprocess, sys
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, record


def test(folder):
    receipt = json.loads((folder / "author.json").read_text())
    c = Client(root / "target/release/engine", folder / "state")
    c.session = receipt["session"]
    rev = receipt["revision"]
    data = json.loads((folder / "hdr" / "display.json").read_text())
    assert data["build"] == receipt["build"]
    rows, above = [], 0
    for s in data["sets"]:
        # Eye adaptation needs the frame's histogram, which one sample lacks.
        if s["grade"].get("autoExposure"):
            continue
        ref = c("grade.inspect", revision=rev, grade=s["grade"], samples=s["samples"], height=data["height"],
                exposure=s["exposure"], headroom=data["headroom"])
        assert ref["headroom"] == data["headroom"] and len(ref["rows"]) == len(s["presented"]) == 16
        errors = [max(abs(a - b) * 255 for a, b in zip(p["encoded"], shown)) for p, shown in zip(ref["rows"], s["presented"])]
        above += sum(max(shown) > 1.004 for shown in s["presented"])
        rows.append(dict(curve=ref["grade"]["curve"], frame=s["frame"], maxCodeError=max(errors), errors=errors,
                         predicted=[p["encoded"] for p in ref["rows"]], presented=s["presented"]))
        print(ref["grade"]["curve"], "max code error", round(max(errors), 2))
    # SDR predictions keep their meaning: headroom 1 is the SDR transform.
    flat = c("grade.inspect", revision=rev, samples=data["sets"][0]["samples"], exposure=data["sets"][0]["exposure"], headroom=1)
    assert "encoded" not in flat["rows"][0] and flat["headroom"] == 1
    for bad in (0.5, 65):
        try:
            c("grade.inspect", revision=rev, headroom=bad)
            raise AssertionError("Unexpectedly accepted headroom " + str(bad))
        except RuntimeError:
            pass
    record(folder / "hdr" / "prediction.json", dict(build=receipt["build"], headroom=data["headroom"], rows=rows))
    assert above > 0, "no presented sample above white"
    assert all(r["maxCodeError"] <= 2 for r in rows), "HDR prediction exceeds 2 codes"
    print("Verified", 16 * len(rows), "HDR points,", above, "above white, against grade.inspect", receipt["build"])


if __name__ == "__main__":
    if len(sys.argv) > 1:
        test(Path(sys.argv[1]).resolve())
    else:
        from authored_scene import authored
        with authored("grading") as made:
            subprocess.run(["node", "tests/e2e/hdr-output.mjs", str(made)], cwd=root, check=True, timeout=300)
            test(made)
