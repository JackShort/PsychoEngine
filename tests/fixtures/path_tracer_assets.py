"""Write the small original assets that the path tracer's fixture imports:
bricks to see in a mirror, a skinned bar whose clip bends it, a tile with
square holes, and a pane of glass that has lost its edges, for tests/fixtures/path-tracer.assets. Output is deterministic,
so running this again leaves the committed files unchanged.

python3 -B tests/fixtures/path_tracer_assets.py
"""
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "e2e")]
from material_depth_assets import NOTICE, Gltf, png, quad, relief_tile  # noqa: E402
from skinned_bend import bend  # noqa: E402


def holes(n=128):
    """Opaque white squares and open ones, eight to a side."""
    g = Gltf()
    image = g.image(png(n, n, lambda x, y: (230, 230, 230, 255 if (x * 8 // n + y * 8 // n) % 2 else 0)))
    material = dict(name="holes", alphaMode="MASK", alphaCutoff=0.5, doubleSided=True,
                    pbrMetallicRoughness=dict(baseColorTexture=dict(index=image), metallicFactor=0, roughnessFactor=0.9))
    return g.glb(quad(2), material)


def shell(size=1.4, thick=.006):
    """The two faces of a pane whose edges a frame has swallowed, wall and window
    being one solid: outward normals, nothing between them."""
    g = Gltf()
    positions, normals, uvs, indices = quad(size)
    lower = [(-x, -thick, z) for x, _, z in positions]
    mesh = ([(x, 0, z) for x, _, z in positions] + lower, normals + [(0, -1, 0)] * 4, uvs * 2, indices + [i + 4 for i in indices])
    material = dict(name="shell", pbrMetallicRoughness=dict(baseColorFactor=[1, 1, 1, 1], metallicFactor=0, roughnessFactor=0),
                    extensions=dict(KHR_materials_transmission=dict(transmissionFactor=.72)))
    return g.glb(mesh, material, ["KHR_materials_transmission"])


def main():
    out = HERE / "path-tracer.assets"
    out.mkdir(exist_ok=True)
    (out / "bricks.glb").write_bytes(relief_tile())
    (out / "holes.glb").write_bytes(holes())
    (out / "shell.glb").write_bytes(shell())
    bend(out / "bar.glb", around=24, along=40)
    entries = [dict(id=name, file=name + ".glb", settings=settings, **NOTICE)
               for name, settings in (("bricks", dict(visual=True)), ("holes", dict(visual=True)), ("bar", dict(visual=True)),
                                    ("shell", dict(visual=True)))]
    (out / "assets.json").write_text(json.dumps(entries, indent=2) + "\n")


if __name__ == "__main__":
    main()
