"""Verify derived mesh levels, dry-run measurement, allocation replay and attribution."""
import argparse
import json
import struct
from pathlib import Path

from model_authoring import Client, root, workplace
from model_import_levels import grid


def run(engine, out):
    c = Client(engine, out / "state")
    project = out / "project"
    c("project.create", path=str(project), requestKey="new")
    opened = c("session.open", project=str(project), branch="main", requestKey="open")
    c.session = opened["session"]
    revision = opened["revision"]
    (project / "assets").mkdir(exist_ok=True)
    grid(project / "assets/grid.gltf")

    def read(name):
        asset = c("models.mesh", id=name)
        payload = (project / ".engine/blobs" / asset["digest"]).read_bytes()
        assert payload[:4] == b"VMD1"
        length, size, detail = struct.unpack_from("<III", payload, 4)
        start = 20 + length
        return json.loads(payload[20:start]), payload[start:start+size], payload[start+size:start+size+detail]

    def prepare(name, source, settings, dry=False, key=None, **extra):
        nonlocal revision
        reply = c("models.prepare", id=name, base=revision, requestKey=key or f"derive-{name}",
                  source=source, settings=settings, dryRun=dry, **extra)
        if not dry:
            revision = reply["revision"]
        details = reply["details"]
        (out / f"{name}.json").write_text(json.dumps(details, indent=2))
        print(name, details.get("digest"), details.get("lodAdvice", {}).get("status"))
        return details

    def refuse(name, source, settings, expected, **extra):
        before = c("session.attach")["revision"]
        try:
            prepare(name, source, settings, **extra)
        except RuntimeError as exc:
            assert expected in str(exc), exc
        else:
            raise AssertionError(f"accepted invalid request {name}")
        assert before == c("session.attach")["revision"] == revision

    loaded = c("asset.import", id="original", base=revision, path="assets/grid.gltf",
               license="Generated geometry", author="Fixture", distribute=False, requestKey="import",
               settings=dict(visual=True, mergeStatic=False, triangles=2500, coarseTriangles=2500))
    revision = loaded["revision"]
    source_digest = c("models.mesh", id="original")["digest"]
    source, stream, detail = read("original")
    assert not detail and len(source["pieces"]) == 3
    settings = dict(triangles=1500, coarseTriangles=210, threshold=83,
                    levels=[dict(triangles=900, below=600), dict(triangles=450, below=300)])
    trial = prepare("trial", "original", settings, True)
    assert c("session.attach")["revision"] == revision
    result = prepare("adopted", "original", settings)
    assert result["digest"] == trial["digest"]
    assert result["license"] == "Generated geometry" and result["author"] == "Fixture"
    assert not result["distribute"] and result["inputs"][0]["digest"] == source_digest
    derived, coarse, detail = read("adopted")
    report = result["report"]
    assert report["parts"] == 2 and report["runtimeNodes"] == 0
    assert report["triangles"] == 1500 and report["coarseTriangles"] == 210
    assert [v["triangles"] for v in report["levels"]] == [900, 450]
    assert report["preparation"]["sourceTriangles"] == 2400
    assert len(coarse) < len(detail) and derived["detail"]["threshold"] == 83
    assert len(derived["steps"]) == 2 and derived.get("vertex_count", 0) == 0
    assert derived["source"] == "" and not derived.get("mesh_id")
    for name, bad in [
        ("threshold", 0), ("triangles", 0), ("coarseTriangles", 0),
        ("lockBorders", 1), ("maxCoarseError", -1), ("levels", [True]),
    ]:
        refuse(f"invalid-{name}", "original", {name: bad}, name)
    refuse("adopted", "original", {}, "derived asset ID", key="overwrite")
    refuse("unpinned", "original", {}, "source digest", derivedFrom=[dict(id="original", digest="f" * 64)])

    request = dict(coarseTriangles=420, threshold=83,
                   lodAdvice=dict(maxStreamBytes=64000, maxAddedStretch=0.1,
                                  maxSilhouetteError=0.2, minMaterialContinuity=0.9,
                                  maxDepthRmsMetres=0.5))
    refuse("missing-dry", "original", request, "dryRun")
    probe = prepare("probe", "original", request, True)
    advice = probe["lodAdvice"]
    assert advice["scope"] == "conventional" and advice["status"] == "recommended", advice
    assert "coarseTriangles" in advice["currentViolations"] and advice["candidates"]
    assert c("session.attach")["revision"] == revision
    assert not (project / ".engine/blobs" / probe["digest"]).exists()
    plan = advice["recommendation"]["settings"]
    pin = plan["coarseAllocation"]
    assert pin["expectedDigest"] == probe["digest"] and pin["sourceDigest"] == source_digest
    for field in ["sourceDigest", "sourceRecord", "expectedDigest"]:
        altered = dict(plan, coarseAllocation=dict(pin, **{field: "0" * 64}))
        refuse(f"stale-{field}", "original", altered, field)
    made = prepare("planned", "original", plan)
    assert made["digest"] == probe["digest"] and not made["distribute"]
    package, low, high = read("planned")
    assert high == stream and package["detail"]["threshold"] == 83
    assert len(low) == pin["maxStreamBytes"] and len(package["pieces"]) == len(source["pieces"])
    assert read("original") == (source, stream, b"")
    fits = prepare("fits", "planned", request, True)["lodAdvice"]
    assert fits["status"] == "alreadyFits" and not fits["candidates"]
    impossible = dict(request, lodAdvice=dict(request["lodAdvice"], maxStreamBytes=1))
    rejected = prepare("impossible", "original", impossible, True)["lodAdvice"]
    assert rejected["recommendation"] is None and rejected["status"] != "recommended"
    print("Prepared geometry, measured dry-runs, exact replay, pins and grants verified.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    opts = parser.parse_args()
    with workplace(opts.out, "prepare-levels-") as directory:
        run(opts.engine.resolve(), directory)
