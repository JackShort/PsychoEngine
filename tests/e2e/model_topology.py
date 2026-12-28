"""Verify topology repair, UV measurements and prepared asset grants on a real project."""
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

    unit_box = dict(kind="box")
    box = edit("box", "box", geometry=unit_box, settings=dict(topology=dict(mode="rebuild", relax=.1)), **fixture)
    report = box["report"]["preparation"]
    assert report["sourceTriangles"] == 12
    assert report["topology"]["repairedTriangles"] == 12 and report["topology"]["rebuiltTriangles"] == 48
    assert report["variants"]["fine"]["bind"]["silhouetteError"] < .005
    assert report["variants"]["fine"]["bind"]["materialContinuity"] > .999
    assert box["report"]["triangles"] == 48 and not box["distribute"]
    uv, = inspect("box", "uv")
    assert uv["charts"] == 6 and uv["seams"] > 0 and uv["boundaries"] == 0
    assert uv["overlapPairs"] > 0 and uv["coverage"] is None
    assert uv["overlapComplete"] and math.isclose(uv["areaSquareMetres"], 6.)
    charts = inspect("box", "charts")
    seams = inspect("box", "seams")
    overlaps = inspect("box", "overlaps")
    assert len(charts) == uv["charts"] and len(seams) == uv["seams"]
    assert len(overlaps) == uv["listedPairs"] and all(row["first"]["face"] != row["other"]["face"] for row in overlaps)
    assert all(row["kind"] == "split" for row in seams)
    plane = edit("plane", "plane", geometry=dict(kind="plane", size=[2, 1, 3], uvMeters=[2, 3]), **fixture)
    uv, = inspect("plane", "uv")
    assert uv["charts"] == 1 and uv["boundaries"] == 4 and uv["overlapPairs"] == 0
    assert uv["coverage"] == 1 and uv["areaSquareMetres"] == 6
    assert abs(uv["texelsPerMetre"] - 512 / math.sqrt(6)) < .001
    assert all(row["kind"] == "boundary" for row in inspect("plane", "seams"))

    mesh = dict(kind="mesh", positions=[[0, 0, 0], [2, 0, 0], [0, 1, 0], [0, 0, 0]],
                indices=[0, 1, 2, 2, 3, 1, 1, 1, 3], normals=[[0, 0, 1]] * 4,
                uv=[[0, 0], [2, 0], [0, 1], [0, 0]])
    fixed = edit("fixed", "fixed", geometry=mesh, settings=dict(topology=dict(normals=True)), **fixture)
    repair = fixed["report"]["preparation"]["topology"]
    assert repair["weldedVertices"] == repair["removedDuplicate"] == repair["removedDegenerate"] == 1
    assert repair["repairedTriangles"] == 1 and repair["recalculatedNormals"]
    for index, limit in enumerate([2.4, 2.1, 1.5, .4], 1):
        model = edit(f"split-{index}", f"split-{index}", source="fixed",
                     settings=dict(topology=dict(mode="rebuild", maxEdge=limit, flips=False)))
        assert model["report"]["preparation"]["topology"]["rebuiltTriangles"] == index
        rows = inspect(f"split-{index}", "triangles")
        assert len(rows) == index and math.isclose(sum(row["area"] for row in rows), 1.)

    p = dict(id="plane", digest=plane["digest"])
    pinned = edit("pinned", "pinned", source="box", derivedFrom=[p], **dict(fixture, distribute=True))
    assert [row["id"] for row in pinned["inputs"]] == ["box", "plane"]
    assert not pinned["distribute"]
    refuse("duplicate-pins", "duplicate derivedFrom", source="box", derivedFrom=[p, p])
    refuse("bad-pin", "id and digest", source="box", derivedFrom=[dict(p, extra=1)])
    refuse("bad-topology", "topology", source="box", settings=dict(topology=dict(passes=4)))
    refuse("unknown-option", "unknown field", source="box", settings=dict(topology=dict(unknown=1)))
    refuse("bad-visual", "unknown", geometry=dict(unit_box, unknown=1), **fixture)
    refuse("two-inputs", "either source", source="box", geometry=mesh, **fixture)
    refuse("uncredited", "author", geometry=unit_box)
    refuse("bad-surface", "expected a surface", source="box", settings=dict(surface="plane"))
    copies = dict(type="chain", segments=3, weightCopies=[dict(piece=0, **{"from": 0}, to=[1])])
    refuse("unindexed", "explicit mesh.indices", geometry=unit_box, settings=dict(rig=copies), **fixture)
    refuse("already-derived", "directly authored", source="fixed", settings=dict(rig=copies))
    print("Verified topology, UV islands, seams, overlap pairs and source attribution.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    options = parser.parse_args()
    with workplace(options.out, "model-topology-") as destination:
        run(options.engine.resolve(), destination)
