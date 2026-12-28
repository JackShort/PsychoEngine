"""Verify deterministic UV unwrapping and rebaked materials on a real project."""
import argparse
import json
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

    def inspect(name, table, **opts):
        rows = []
        cursor = None
        while True:
            page = client("models.inspect", id=name, table=table, limit=3,
                          **({"cursor": cursor} if cursor else {}), **opts)
            rows.extend(page["rows"])
            assert len(rows) <= page["total"]
            if not page["truncated"]:
                break
            assert page["cursor"] and page["cursor"] != cursor
            cursor = page["cursor"]
        assert len(rows) == page["total"]
        (out / f"{name}-{table}.json").write_text(json.dumps(rows, indent=2))
        return rows

    original = edit("box", "box", geometry=dict(kind="box"), **fixture)
    uv, = inspect("box", "uv")
    assert uv["overlapPairs"] >= 6 and uv["coverage"] is None
    previous = None
    for name in ["first", "second"]:
        packed = edit(name, name, source="box", settings=dict(uv=dict(mode="box", padding=5)))
        assert original["digest"] != packed["digest"]
        uv = packed["report"]["preparation"]["uv"]
        fine = uv["fine"]
        assert uv["charts"] == fine["charts"] == 6
        assert fine["overlapComplete"] and fine["overlapPairs"] == fine["degenerateUv"] == 0
        assert fine["seams"] == 12 and fine["boundaries"] == 0
        assert fine["safePaddingPixels"] >= 5
        assert .55 < fine["coverage"] < .67 and abs(fine["coverage"] - uv["coverage"]) < 1e-4
        assert fine["texelsPerMetre"] > 140 and fine == uv["coarse"]
        charts = inspect(name, "charts")
        assert len(charts) == 6 and all(row["triangles"] == 2 and row["chartCoverage"] > .999 for row in charts)
        # Public model documents carry the complete float used to pin the source.
        assert charts[0]["min"] == [0.010742247104644775] * 2
        assert charts[0]["max"] == [0.3212890028953552] * 2
        seams = inspect(name, "seams")
        assert len(seams) == 12 and all(row["kind"] == "split" for row in seams)
        assert not previous or packed["digest"] == previous
        previous = packed["digest"]

    geometry = dict(parts=[
        dict(kind="box", translation=[-.55, 0, 0], color="#d09552", roughness=.2, metallic=.9),
        dict(kind="box", translation=[.55, 0, 0], color="#205090", roughness=.7, metallic=.1),
    ])
    settings = dict(rig=dict(type="chain", segments=3), uv=dict(mode="atlas", padding=4, bake=True),
                    triangles=120, coarseTriangles=22)
    painted = edit("paint", "painted", geometry=geometry, settings=settings, **fixture)
    prep = painted["report"]["preparation"]
    assert "rigging" not in painted["report"]
    assert prep["rigging"]["bones"][0]["radius"] == 0.15333333611488342
    uv = prep["uv"]
    assert uv["baking"]["outputLayers"] == 1 and uv["baking"]["subpixelCharts"] == 0
    assert uv["charts"] == 12 and uv["padding"] == 4 and uv["coverage"] > .5
    stats = prep["variants"]["fine"]
    assert stats["bind"]["silhouetteError"] < .001 and stats["deformation"]["silhouetteError"] < .001
    assert stats["bind"]["materialContinuity"] > .975
    torus = edit("curve", "arch", geometry=dict(kind="torus", segments=48, tube=.15),
                 settings=dict(uv=dict(padding=2, maxAngle=77), triangles=1800, coarseTriangles=420), **fixture)
    uv = torus["report"]["preparation"]["uv"]
    fine = uv["fine"]
    assert fine["charts"] > 4 and fine["overlapPairs"] == fine["degenerateUv"] == 0
    assert fine["safePaddingPixels"] >= 1.9 and uv["additionalCoarseCharts"] > 0
    assert uv["coarse"]["overlapPairs"] == 0
    for key in ["texelsPerMeter", "texelsPerMetre"]:
        low = edit(key, key, source="box", settings=dict(uv={key: 50}))
        assert low["report"]["preparation"]["uv"]["texelsPerMetre"] == 50
    for i, invalid in enumerate(["bad", {"padding": 17}, {"maxAngle": 86}, {"resolution": 256}, {"texelsPerMetre": 0}]):
        refuse(f"bad-{i}", "uv expects atlas or box", source="box", settings=dict(uv=invalid))
    refuse("unknown", "unknown field", source="box", settings=dict(uv={"bad": "field"}))
    refuse("levels", "levels needs a model without blend shapes and baked UVs", source="box",
           settings=dict(uv="atlas", triangles=24, coarseTriangles=5, levels=[dict(triangles=10, below=300)]))
    refuse("overflow", "atlas_full", geometry=dict(parts=[dict(kind="box", translation=[i, 0, 0]) for i in range(50)]),
           settings=dict(uv=dict(padding=16)), **fixture)
    print("Verified UV charts, packing, skin and PBR rebaking, both levels, repeatability and errors.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    options = parser.parse_args()
    with workplace(options.out, "model-atlas-") as destination:
        run(options.engine.resolve(), destination)
