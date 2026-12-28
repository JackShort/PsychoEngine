"""Run ER-159 through a sealed game and the production WebGPU player.

Use --native for render.capture, or --native --browser --client <dir> for both.
The room, gas, camera path, tick sequence and two measurement points are the
reference room in crates/render/src/gas_tests.rs. No particle plugin, lights
or other emitters can contribute the fire colour.
"""
import json
from pathlib import Path
import struct
import sys
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import fixture, ROOT


def volume():
    info = dict(edge=8, frames=2, origin=[-2., 0., -2.], extent=4., seconds=2.,
                ease=1., looped=True, extinction=2., emission=6., smoke=[.24] * 3)
    header = json.dumps(info, separators=(",", ":")).encode()
    voxels = bytearray(8 * 8 * 8 * 4 * 2)
    for z in range(1, 7):
        for y in range(1, 7):
            for x in range(1, 7):
                at = (x + 8*y + 64*z) * 4
                voxels[at:at+4] = bytes([180, 0, 255, 0])
    return b"PEGAS001" + struct.pack("<I", len(header)) + header + zlib.compress(voxels, 6)


def room():
    pos, normals, indices = [], [], []
    for middle, half in [((-1, 2, 2.5), (1, 2, .12)), ((0, 2, -4), (12, 8, .1))]:
        for axis in range(3):
            for side in (-1, 1):
                first = len(pos)
                normal = [0., 0., 0.]
                normal[axis] = side
                for a, b in [(-1, -1), (1, -1), (1, 1), (-1, 1)]:
                    v = normal.copy()
                    v[(axis+1) % 3] = side*a
                    v[(axis+2) % 3] = b
                    pos.append([x + y*z for x, y, z in zip(middle, half, v)])
                    normals.append(normal)
                indices.extend(first + i for i in (0, 1, 2, 0, 2, 3))
    streams = [b"".join(struct.pack("<3f", *v) for v in vectors) for vectors in (pos, normals)]
    streams.append(struct.pack(f"<{len(indices)}H", *indices))
    raw = b"".join(streams)
    material = dict(pbrMetallicRoughness=dict(baseColorFactor=[.07, .07, .07, 1],
                                               roughnessFactor=.9, metallicFactor=0))
    info = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
                materials=[material], buffers=[dict(byteLength=len(raw))],
                meshes=[dict(primitives=[dict(attributes=dict(POSITION=0, NORMAL=1), material=0, indices=2)])],
                bufferViews=[dict(buffer=0, byteOffset=sum(map(len, streams[:i])), byteLength=len(stream))
                             for i, stream in enumerate(streams)],
                accessors=[dict(bufferView=0, componentType=5126, count=len(pos), type="VEC3",
                                min=list(map(min, zip(*pos))), max=list(map(max, zip(*pos)))),
                           dict(bufferView=1, componentType=5126, count=len(normals), type="VEC3"),
                           dict(bufferView=2, componentType=5123, count=len(indices), type="SCALAR")])
    meta = json.dumps(info, separators=(",", ":")).encode()
    meta += b" " * (-len(meta) % 4)
    return (struct.pack("<4sIII4s", b"glTF", 2, 28+len(meta)+len(raw), len(meta), b"JSON") +
            meta + struct.pack("<I4s", len(raw), b"BIN\0") + raw)


def native_views(p, revision):
    """Capture the same four poses through the real authoring player."""
    from output_switch import png

    views = []
    for i, z in enumerate([6, 0, -2.6, 6]):
        camera = dict(eye=[0, 2, z], target=[0, 2, -4], fov=48)
        shot = p.call("render.capture", revision=revision, backend="native", resolution=[256, 144],
                      camera=camera, tick=60 if i == 3 else 0, warmup=4, passes=["beauty", "depth"],
                      requestKey=f"gas-view-{i}")
        kept = p.call("render.export", manifest=shot["manifest"], path=f"gas-{i}", requestKey=f"view-{i}")
        width, height, stride, rows = png(Path(kept["path"]) / "beauty.png")
        assert (width, height) == (256, 144)
        row = rows[height // 2]
        left, right = (row[x * stride] - row[x * stride + 2] for x in (width // 2 - 26, width // 2 + 26))
        views.append([left, right])
        if i == 0:
            assert right > 24 and left < right // 2, ("scene clipping", views)
        elif i == 1:
            assert left > 24 and right > 24, ("inside", views)
        else:
            assert left < 24 and right < 24, ("outside", views)
    print("Native gas wall, interior, exterior and empty frame", views)


def setup(p):
    # A volume is a cooked asset. Seed that immutable file before opening this
    # project, as a checked-in game would, then import its ordinary GLB room.
    p.session = None
    p.root = p.temp / "volume"
    p.call("project.create", path=str(p.root), template="blank", requestKey="volume")
    raw = volume()
    digest = p.node("""
import {initSync,blake3Hex} from './web/player.mjs'
import {readFileSync} from 'node:fs'
initSync({module: new WebAssembly.Module(readFileSync(process.argv[1]+'/player_bg.wasm'))})
console.log(blake3Hex(Buffer.from(process.argv[2],'hex')))
""", p.client or ROOT/"target/client", raw.hex())
    assert len(digest) == 64
    source = f"assets/data/{digest}.volume"
    (p.root/source).parent.mkdir(parents=True, exist_ok=True)
    (p.root/source).write_bytes(raw)
    asset = dict(format="volume", digest=digest, source=source, bytes=len(raw),
                 license="CC0-1.0", distribute=True, author="Engine test")
    (p.root/"assets/smoke.asset.json").write_text(json.dumps(asset))
    (p.root/"assets/room.glb").write_bytes(room())
    opened = p.call("session.open", project=str(p.root), requestKey="smoke")
    p.session = opened["session"]
    asset = p.call("asset.import", base=opened["revision"], id="room", path="assets/room.glb",
                   license="CC0-1.0", author="Engine test", distribute=True, requestKey="room")
    mist = dict(kind="mist", id="low", radii=[20, 4, 20], center=[0, 2, 4],
                albedo=[.79, .83, .89], density=.026, scale=8., erosion=.56)
    opened = p.call("scene.patch", base=asset["revision"], requestKey="clip", ops=[
        dict(op="create", id="room", at=[0, 0, 0], components={
            "Visual": dict(kind="model", asset="room", size=[1, 1, 1])}),
        dict(op="create", id="plume", at=[0, 0, 0], components={"Gas": dict(asset="smoke")}),
        dict(op="terrain.configure", value=dict(form="flat", elevation=0, water="dry")),
        dict(op="game.set", field="environment", value=dict(fog=.29, atmosphere=dict(volumes=[mist]))),
    ])
    return opened["revision"], digest


def install(p, native=False):
    revision, digest = setup(p)
    raw = volume()
    app = p.export(revision)
    meta = json.loads((app/"scenery.json").read_text())
    assert meta["pages"][0]["gas"]["smoke"] == dict(bytes=len(raw), digest=digest)
    assert (app/"scenery/foundation.mesh").read_bytes().endswith(raw)
    if native:
        native_views(p, revision)
    return app


if __name__ == "__main__":
    native = "--native" in sys.argv
    if native:
        sys.argv.remove("--native")
    with fixture("gas-volume") as (p, browser):
        app = install(p, native)
        if browser or not native:
            print(p.node("../e2e/gas-volume.mjs", app))
