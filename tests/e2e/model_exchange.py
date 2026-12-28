"""Exercise project-owned exchange files and prepared VMD1 through the public CLI."""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import struct

from model_authoring import Client, root, workplace
from model_import_levels import grid


def binary_gltf(document):
    data = json.loads(document.read_bytes())
    payload = base64.b64decode(data["buffers"][0].pop("uri").split(",", 1)[1])
    text = json.dumps(data, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    payload += b"\0" * (-len(payload) % 4)
    return (struct.pack("<4sII", b"glTF", 2, 28 + len(text) + len(payload))
            + struct.pack("<I4s", len(text), b"JSON") + text
            + struct.pack("<I4s", len(payload), b"BIN\0") + payload)


def run(engine, out):
    client = Client(engine, out / "state")
    project = out / "project"
    client("project.create", path=str(project), requestKey="new")
    opened = client("session.open", project=str(project), branch="main", requestKey="open")
    client.session = opened["session"]
    revision = opened["revision"]
    assets = project / "assets"
    assets.mkdir(exist_ok=True)
    grid(assets / "grid.gltf")
    (assets / "grid.glb").write_bytes(binary_gltf(assets / "grid.gltf"))

    def mutate(command, key, **opts):
        nonlocal revision
        reply = client(command, base=revision, requestKey=key, **opts)
        revision = reply["revision"]
        return reply["details"]

    def load(name, ext, settings):
        data = (assets / f"grid.{ext}").read_bytes()
        details = mutate("asset.import", f"load-{name}", id=name, path=f"assets/grid.{ext}",
                         author="Fixture", license="Test geometry", distribute=True, settings=settings)
        (out / f"{name}-import.json").write_text(json.dumps(details, indent=2))
        asset = details["asset"]
        payload = (project / ".engine/blobs" / asset["digest"]).read_bytes()
        print(name, asset["format"], asset["digest"], len(payload))
        assert hashlib.sha256(payload).hexdigest() == details["sha256"]
        assert details["report"]["triangles"] == 2400
        assert asset["settings"]["report"] == details["report"]
        if any(k in settings for k in ("visual", "measure", "topology", "animations")):
            assert asset["format"] == "model" and payload[:4] == b"VMD1"
            assert asset["settings"]["importer"] == 2 and asset["settings"]["sourceDigest"]
        else:
            assert asset["format"] == ext and payload == data
            assert "sourceDigest" not in asset["settings"] and "importer" not in asset["settings"]
        return asset

    inputs = {}
    for fmt in ("gltf", "glb"):
        inputs[fmt] = load(fmt, fmt, {})
    inputs["cooked"] = load("cooked", "glb", {"visual": True})
    measured = load("measured", "gltf", {"measure": True})
    assert measured["settings"]["sourceDigest"] == inputs["gltf"]["digest"]
    prepared = measured["settings"]["report"]["preparation"]
    assert prepared["sourceTriangles"] == 2400 and prepared["sourceVertices"] == 1323
    repaired = load("repaired", "glb", {"topology": {"normals": True}})
    repair = repaired["settings"]["report"]["preparation"]["topology"]
    assert repair["repairedTriangles"] == 2400 and repair["recalculatedNormals"]
    channel = dict(node="island_0", path="translation", times=[0, .5], values=[[0, 0, 0], [0, 1, 0]])
    clip = dict(name="lift", channels=[channel])
    animated = load("animated", "gltf", {"animations": [clip]})
    report = animated["settings"]["report"]
    assert report["preparation"]["authored"] == [dict(name="lift", seconds=.5, channels=1)]
    assert report["clips"][0]["name"] == "lift"
    for i, (bad, reason) in enumerate([
        (dict(clip, unknown=True), "unknown field"),
        (dict(clip, channels=[dict(channel, times=[0])]), "provide one value"),
        (dict(clip, channels=[dict(channel, node="absent")]), "unknown or ambiguous node"),
        (dict(clip, channels=[dict(channel, values=[[0, 0], [0, 1]])]), "invalid TRS"),
    ]):
        try:
            load(f"invalid_{i}", "gltf", {"animations": [bad]})
        except RuntimeError as error:
            assert reason in str(error), error
        else:
            raise AssertionError(f"accepted invalid authored clip {bad}")
        assert client("session.attach")["revision"] == revision
    (assets / "grid.gltf").unlink()
    (assets / "grid.glb").unlink()
    mesh_ids, rig_ids, variants = set(), set(), set()
    for name, asset in inputs.items():
        mesh = client("models.mesh", id=name, table="pieces")
        (out / f"{name}-mesh.json").write_text(json.dumps(mesh, indent=2))
        assert mesh["digest"] == asset["digest"]
        mesh_ids.add(mesh["meshId"])
        rig_ids.add(mesh["rigId"])
        assert len(mesh["rows"]) == 2
        inspect = client("models.inspect", id=name, table="triangles", piece=0, limit=3)
        assert len(inspect["rows"]) == 3
        derived = mutate("models.prepare", f"derive-{name}", id=f"derived_{name}", source=name,
                         settings={"coarseTriangles": 130, "threshold": 145})
        (out / f"{name}-derived.json").write_text(json.dumps(derived, indent=2))
        assert derived["inputs"][0]["digest"] == asset["digest"]
        variants.add(derived["digest"])
        print(name, mesh["meshId"], mesh["rigId"], derived["digest"])
    assert len(mesh_ids) == len(rig_ids) == len(variants) == 1
    print("Verified GLB, glTF and prepared model identity, provenance and variant geometry.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    opts = parser.parse_args()
    with workplace(opts.out, "model-exchange-") as directory:
        run(opts.engine.resolve(), directory)
