"""Sealed split foundations with a gas clip. Exercise complete, missing and corrupt browser reads."""
import json
from pathlib import Path
from clustered_geometry import relief
from gas_volume import setup, volume
from engine_fixture import fixture


def build(p):
    revision, digest = setup(p)
    ops = []
    for name, x, width in [("east", 4, 5.0), ("west", -4, 4.0)]:
        path = f"assets/{name}.glb"
        relief(p.root/path)
        options = dict(visual=True, triangles=40000, coarseTriangles=16000 if name == "east" else 18000, fitWidth=width)
        result = p.call("asset.import", base=revision, id=name, path=path, settings=options,
                        author="Engine test", license="CC0-1.0", distribute=True, requestKey=name)
        revision = result["revision"]
        ops.append(dict(op="create", id=name, at=[x, 1, 0], components={
            "Visual": dict(kind="model", asset=name, size=[1, 1, 1])}))
    changed = p.call("scene.patch", base=revision, requestKey="visuals", ops=ops)
    app = p.export(changed["revision"])
    pages = json.loads((app/"scenery.json").read_text())["pages"]
    assert pages[0]["gas"]["smoke"] == dict(digest=digest, bytes=len(volume()))
    assert len(pages[0]["parts"]) == 2 and len(pages) >= 3, pages[0]
    return app


if __name__ == "__main__":
    with fixture("web-foundation") as (p, _):
        print(p.node("../e2e/web-foundation.mjs", build(p)))
