"""Inspect the cooked VMD1 addressed by asset.import for a multi-material static scene."""
import argparse
import base64
import json
import struct
from pathlib import Path

from model_authoring import Client, root, workplace


def grid(path):
    """Three islands in three nodes. The first and last share a finish."""
    n = 21
    points = [(i / (n - 1), j / (n - 1), ((i + j) % 3) * .0125)
              for j in range(n) for i in range(n)]
    triangles = []
    for j in range(n - 1):
        for i in range(n - 1):
            a = i + j * n
            triangles.extend((a, a + 1, a + n, a + n, a + 1, a + n + 1))
    position = b"".join(struct.pack("<3f", *v) for v in points)
    indices = struct.pack(f"<{len(triangles)}H", *triangles)
    payload = position + indices
    uri = "data:application/octet-stream;base64," + base64.b64encode(payload).decode()
    path.write_text(json.dumps(dict(
        asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0, 1, 2])],
        buffers=[dict(byteLength=len(payload), uri=uri)],
        bufferViews=[dict(buffer=0, byteOffset=0, byteLength=len(position)),
                     dict(buffer=0, byteOffset=len(position), byteLength=len(indices))],
        accessors=[dict(bufferView=0, componentType=5126, count=len(points),
                        type="VEC3", min=[0, 0, 0], max=[1, 1, .025]),
                   dict(bufferView=1, componentType=5123, count=len(triangles), type="SCALAR")],
        materials=[dict(name=name) for name in ("steel", "paint")],
        nodes=[dict(mesh=i, name=f"island_{i}", translation=[i * 2, 0, 0]) for i in range(3)],
        meshes=[dict(primitives=[dict(attributes=dict(POSITION=0), indices=1, material=i)])
                for i in [0, 1, 0]],
    )))


def run(engine, out):
    c = Client(engine, out / "state")
    project = out / "project"
    c("project.create", path=str(project), requestKey="new")
    opened = c("session.open", project=str(project), requestKey="open")
    c.session = opened["session"]
    revision = opened["revision"]
    (project / "assets").mkdir(exist_ok=True)
    grid(project / "assets" / "grid.gltf")

    def cook(name, **settings):
        nonlocal revision
        result = c("asset.import", base=revision, id=name, requestKey=f"load-{name}",
                   path="assets/grid.gltf", distribute=False, author="Engine tests",
                   license="Generated geometry", settings=dict(visual=True, **settings))
        revision = result["revision"]
        asset = c("models.mesh", id=name, table="pieces")
        blob = (project / ".engine/blobs" / asset["digest"]).read_bytes()
        assert blob[:4] == b"VMD1"
        length, = struct.unpack_from("<I", blob, 4)
        model = json.loads(blob[20:20 + length])
        (out / f"{name}.json").write_text(json.dumps(model, indent=2))
        report = result["details"]["report"]
        print(name, len(model["pieces"]), report["triangles"], report["coarseTriangles"],
              [step["below"] for step in model.get("steps", [])], asset["meshId"])
        return model, report

    combined, report = cook("default")
    assert len(combined["pieces"]) == 2
    assert not combined.get("detail") and report["triangles"] == 2400
    assert report["nodes"] == 3 and report["runtimeNodes"] == 0
    assert report["parts"] == 2 and report["inputParts"] == 3
    assert report["max"][0] == 5
    split, report = cook("split", mergeStatic=False, fitWidth=10, pivot="floor")
    assert len(split["pieces"]) == 3 and report["runtimeNodes"] == 3
    assert report["min"][0] == -5 and report["max"][0] == 5
    assert [p["node"] for p in split["pieces"]] == [0, 1, 2]
    chain, report = cook("chain", triangles=1500, coarseTriangles=210,
                         levels=[dict(triangles=900, below=600), dict(triangles=450, below=300)])
    assert chain["detail"]["threshold"] == 112
    assert report["triangles"] < 2400
    assert [s["below"] for s in chain["steps"]] == [600, 300]
    fine = chain["detail"]["ranges"]
    levels = [sum(count for _, count in fine) // 3]
    for step in chain["steps"]:
        assert len(step["ranges"]) == 2
        levels.append(sum(count for _, count in step["ranges"]) // 3)
    levels.append(report["coarseTriangles"])
    assert all(a > b > 0 for a, b in zip(levels, levels[1:])), levels
    assert [row["triangles"] for row in report["levels"]] == levels[1:3]
    held, report = cook("held", coarseTriangles=60, threshold=175,
                        lockBorders=True, maxCoarseError=.005)
    assert report["coarsePolicy"]["lockBorders"]
    assert report["coarsePolicy"]["achievedError"] <= .005001
    for i, bad in enumerate([
        dict(threshold=0), dict(triangles=0), dict(coarseTriangles=0),
        dict(lockBorders=4), dict(maxCoarseError=2), dict(levels=True),
        dict(levels=[dict(triangles=900, below=1)]),
    ]):
        old = revision
        try:
            cook(f"bad{i}", **bad)
        except RuntimeError as error:
            assert next(iter(bad)) in str(error), error
        else:
            raise AssertionError(f"accepted {bad}")
        assert revision == old
    print("Static merging, node transforms, coarse errors, multiple levels and refusals verified.")


def large_sources(engine, out):
    """Exercise the real file preflight, decoder and final project budgets."""
    out.mkdir()
    c = Client(engine, out / "state")
    project = out / "project"
    c("project.create", path=str(project), requestKey="new")
    opened = c("session.open", project=str(project), requestKey="open")
    c.session = opened["session"]
    revision = opened["revision"]
    assets = project / "assets"
    assets.mkdir(exist_ok=True)
    grid(assets / "grid.gltf")
    gltf = json.loads((assets / "grid.gltf").read_bytes())
    raw = base64.b64decode(gltf["buffers"][0].pop("uri").split(",", 1)[1])
    source = assets / "islands.glb"
    mib = 1024 * 1024

    def source_glb(size):
        # All variants describe the same grid with an unused tail in its binary
        # buffer. A sparse file exercises the exact limit without wasting disk.
        binary = size
        while True:
            gltf["buffers"][0]["byteLength"] = binary
            document = json.dumps(gltf, separators=(",", ":")).encode()
            document += b" " * (-len(document) % 4)
            if binary == size - 28 - len(document):
                break
            binary = size - 28 - len(document)
        assert binary >= len(raw) and not binary % 4
        with source.open("wb") as f:
            f.write(struct.pack("<4sIII4s", b"glTF", 2, size, len(document), b"JSON"))
            f.write(document)
            f.write(struct.pack("<I4s", binary, b"BIN\0"))
            f.write(raw)
            f.truncate(size)

    def web(key, cap=None):
        nonlocal revision
        budget = dict(target="web")
        if cap:
            budget["assets"] = dict(maxFileBytes=cap, totalBytes=max(512 * mib, cap))
        revision = c("scene.patch", base=revision, requestKey=key,
                     ops=[dict(op="game.set", field="budgets", value=budget)])["revision"]

    def cook(key):
        nonlocal revision
        reply = c("asset.import", base=revision, id=key, requestKey="load-" + key,
                  path="assets/islands.glb", distribute=False, author="Engine tests",
                  license="Generated geometry", settings=dict(visual=True))
        revision = reply["revision"]
        asset = reply["details"]["asset"]
        assert asset["format"] == "model"
        assert reply["details"]["report"]["triangles"] == 2400
        cooked = (project / ".engine/blobs" / asset["digest"]).read_bytes()
        assert cooked.startswith(b"VMD1") and len(cooked) == asset["bytes"]
        print(key, source.stat().st_size, len(cooked), asset["digest"], flush=True)
        return cooked

    def reject(key):
        before = (project / "game.json").read_bytes()
        try:
            cook(key)
        except RuntimeError as exc:
            assert ("file_too_large" in str(exc) or "384 MiB" in str(exc)
                    or "asset limit" in str(exc)), str(exc)
        else:
            raise AssertionError(f"accepted {key}")
        assert before == (project / "game.json").read_bytes()
        assert not (assets / f"{key}.asset.json").exists()

    # File budget limits the stored result independently of conversion.
    source_glb(4 * mib)
    web("tiny-limit", 1024)
    reject("large-result")
    web("web-cap")
    expected = None
    for size in (57, 122, 140, 384):
        source_glb(size * mib)
        made = cook(f"local-{size}")
        if expected is None:
            expected = made
        assert made == expected
    with source.open("ab") as f:
        f.write(b"\0")
    reject("too-large")
    web("higher-limit", 385 * mib)
    source_glb(385 * mib)
    assert cook("larger-project") == expected
    web("restore-web")
    reject("over-project")
    print("Verified local source reads, identical model bytes and independent cooked limits.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--large", action="store_true", help="exercise 57 to 385 MiB local GLB imports")
    opts = parser.parse_args()
    with workplace(opts.out, "import-levels-") as directory:
        run(opts.engine.resolve(), directory)
        if opts.large:
            large_sources(opts.engine.resolve(), directory / "large")
