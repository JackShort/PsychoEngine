"""Verify a fitted, baked, periodic garment and its quality report through the CLI."""
import argparse
import json
import math
from pathlib import Path

from model_authoring import Client, root, workplace


def run(engine, out):
    client = Client(engine, out / "state")
    project = out / "project"
    client("project.create", path=str(project), requestKey="new")
    opened = client("session.open", project=str(project), branch="main", requestKey="open")
    client.session = opened["session"]
    revision = opened["revision"]
    fixture = dict(author="Test artist", license="Test geometry", distribute=False)

    def edit(key, name, **opts):
        nonlocal revision
        reply = client("models.prepare", base=revision, requestKey=key, id=name, **opts)
        revision = reply["revision"]
        details = reply["details"]
        assert set(details) == {"id", "author", "license", "bytes", "digest", "distribute", "inputs", "report"}
        (out / f"{name}.json").write_text(json.dumps(details, indent=2))
        print(name, details["digest"], details["report"]["triangles"])
        return details

    def refuse(key, why, **opts):
        before = revision
        try:
            edit(key, key, **opts)
        except RuntimeError as error:
            assert why in str(error), error
        else:
            raise AssertionError(f"accepted invalid operation {key}")
        assert before == revision == client("session.attach")["revision"]

    fixed = edit("wool", "wool", geometry=dict(kind="drape", fabric="wool", segments=[8, 5]), **fixture)
    info = fixed["report"]["preparation"]["drape"]
    assert info["samples"] == info["sourceMorphBytes"] == 0
    assert info["vertices"] == 54 and info["quality"]["pinned"] == 9
    assert not fixed["report"]["clips"]
    assert fixed["report"]["textureLayers"] == 1

    panel = dict(kind="drape", width=.45, hem=.71, length=.82, segments=[12, 10],
                 depth=.015, wrap=.021, trail=.114, fabric="silk", color="#89323d",
                 trim=dict(color="#ebbc74", width=.022),
                 motion=dict(name="flow", seconds=1.6, samples=12, wind=[0, 0, -1.8], gust=[4, 0, -1]),
                 supports=[dict(a=[0, -.23, .128], b=[0, -.52, .127], radius=.172)])
    settings = dict(coarseTriangles=76, threshold=125)
    first = edit("flow", "flow", geometry=panel, settings=settings, **fixture)
    again = edit("same", "same", geometry=panel, settings=settings, **fixture)
    assert first["digest"] == again["digest"] and first["report"] == again["report"]
    info = first["report"]["preparation"]["drape"]
    quality = info["quality"]
    assert info["samples"] == 12 and info["vertices"] == 143
    assert info["sourceMorphBytes"] == 12 * 143 * 12
    assert quality["contactProjections"] > 0 and quality["peakPinError"] < 1e-6
    assert quality["peakDisplacement"] > .015 and quality["peakSupportPenetration"] < .01
    assert first["report"]["clips"][0]["name"] == "flow"
    assert first["report"]["coarseTriangles"] < first["report"]["triangles"]
    for lod in ["coarse", "fine"]:
        def weights(t):
            result = client("models.pose", id="flow", table="morphs", clip="flow", seconds=t, lod=lod)
            rows = result["rows"]
            assert [row["target"] for row in rows] == [f"fold-{n:02}" for n in range(12)]
            assert abs(sum(row["weight"] for row in rows) - 1.) < 1e-5
            return [row["weight"] for row in rows]

        start = weights(0)
        assert weights(.8) != start
        assert all(abs(a - b) < 1e-6 for a, b in zip(start, weights(1.6)))

    garment = dict(kind="drape", width=.364, hem=.798, length=1.082, segments=[26, 18], depth=.026,
                   pleats=4.12, wrap=.023, trail=.218, fabric="silk",
                   motion=dict(samples=20, wind=[.31, .33, -3.26], gust=[4.42, .63, -2.93]),
                   supports=[dict(a=[0, -.246, .12], b=[0, -.58, .09], radius=.162),
                             dict(a=[0, -.648, .104], b=[0, -.85, .166], radius=.208)])
    long = edit("long", "long", geometry=garment, **fixture)
    quality = long["report"]["preparation"]["drape"]["quality"]
    assert quality["pinned"] == 27 and quality["solvedPhaseChecks"] == 80
    assert quality["peakSupportPenetration"] < 1e-6 and quality["peakDisplacement"] > .2
    assert quality["peakStretch"] < .05 and quality["peakCompression"] < .05
    for i, (invalid, reason) in enumerate([
        (dict(segments=[4, 0]), "drape.segments needs"),
        (dict(segments=[4, 6], pleats=3), "invalid panel"),
        (dict(depth=.173), "invalid panel"),
        (dict(supports=[dict(a=[0, 0, 0], b=[0, 0, 0], radius=.14)]), "fixed top edge intersects"),
        (dict(motion=dict(samples=65)), "motion accepts"),
        (dict(trim=dict(color="gold", width=.02)), "trim needs"),
        (dict(motion=dict(seconds=8), segments=[48, 32]), "55 million solver operations"),
        (dict(motion=dict(gust=[0, 0, 0], friction=5)), "unknown field"),
    ]):
        refuse(f"bad-{i}", reason, geometry=dict(kind="drape", **invalid), **fixture)
    refuse("rig", "an animated drape keeps its panel node", geometry=panel, settings=dict(rig=dict(type="chain")), **fixture)
    print("Verified pinned cloth, quality, cubic playback at both levels, immutable revisions and invalid panels.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    options = parser.parse_args()
    with workplace(options.out, "model-drape-") as destination:
        run(options.engine.resolve(), destination)
