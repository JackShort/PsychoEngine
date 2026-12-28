"""Change to a level that is the first with cloth, hair, 2K maps, streamed 4K
maps and a camera screen, and measure how long the game stands still.

    python3 -B tests/e2e/first_use.py [--desktop]

The opening hall has none of them, so the shaders that know them compile behind
the running game. The change waits for them while the hall stays on screen. A
box in the hall has skin, so the streamed maps also move the notes for the
reflections of glossy surfaces to another attachment.

The sealed browser player runs in a hidden Chromium, and with --desktop the
desktop player (built by scripts/native.sh) opens a window. --out keeps the
results.
"""
import argparse
import json
from pathlib import Path
import struct
import subprocess

from virtual_texturing import build, root, walls
from author import Client, workplace

# The tick the hall hands over to the vault.
TRAVEL = 60
# The longest the picture may stand still from the hall on, in ms.
PAUSE = 1000
STEP = """@deterministic
pub fn step(state: str, input: str) -> Result<str, str> {
    let _ = state
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    if tick == %du64 {
        return .Ok("{\\"state\\":{\\"n\\":${tick}},\\"level\\":{\\"to\\":\\"vault\\"}}")
    }
    .Ok("{\\"state\\":{\\"n\\":${tick}}}")
}
""" % TRAVEL


def sheet(path, name, points, triangles):
    """A two-sided mesh of one material. Each point is a position and a UV."""
    data, views, accessors = bytearray(), [], []

    def put(rows, component, kind, code):
        raw = b"".join(struct.pack("<%d%s" % (len(row), code), *row) for row in rows)
        data.extend(bytes(-len(data) % 4))
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=len(raw)))
        data.extend(raw)
        accessors.append(dict(bufferView=len(views) - 1, componentType=component, count=len(rows), type=kind))
        if kind == "VEC3":
            accessors[-1].update(min=[min(c) for c in zip(*rows)], max=[max(c) for c in zip(*rows)])
        return len(accessors) - 1

    attributes = dict(POSITION=put([p for p, _ in points], 5126, "VEC3", "f"),
                      NORMAL=put([(0., 0., 1.)] * len(points), 5126, "VEC3", "f"),
                      TEXCOORD_0=put([uv for _, uv in points], 5126, "VEC2", "f"))
    indices = put([(i,) for triangle in triangles for i in triangle], 5123, "SCALAR", "H")
    data.extend(bytes(-len(data) % 4))
    model = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
                 meshes=[dict(primitives=[dict(material=0, indices=indices, attributes=attributes)])],
                 materials=[dict(name=name, doubleSided=True, pbrMetallicRoughness=dict(
                     metallicFactor=0, roughnessFactor=.9, baseColorFactor=[.7, .1, .1, 1]))],
                 bufferViews=views, accessors=accessors, buffers=[dict(byteLength=len(data))])
    blob = json.dumps(model, separators=(",", ":")).encode()
    blob += b" " * (-len(blob) % 4)
    path.write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28 + len(blob) + len(data), len(blob), b"JSON")
                     + blob + struct.pack("<I4s", len(data), b"BIN\0") + data)


def strip(first, across, down):
    """The triangles of a grid whose rows have `across` faces."""
    row = across + 1
    corners = [first + y * row + x for y in range(down) for x in range(across)]
    return [t for a in corners for t in ((a, a + row, a + 1), (a + 1, a + row, a + row + 1))]


def flag(path):
    n = 12
    points = [((x / n * 2 - 4, 3 - y / n * 2, 1.), (x / n, y / n)) for y in range(n + 1) for x in range(n + 1)]
    sheet(path, "flag", points, strip(0, n, n))


def hair(path):
    """Twelve hanging cards, with V from root to tip."""
    n, points, triangles = 6, [], []
    for card in range(12):
        triangles += strip(len(points), 1, n)
        points += [(((card + .1 + .8 * u) / 6 + 1, 3 - 1.6 * y / n, 1. + .1 * y / n), (u, y / n))
                   for y in range(n + 1) for u in (0, 1)]
    sheet(path, "hair", points, triangles)


def author(c, out):
    stage = out / "game"
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session, revision = opened["session"], opened["revision"]
    (stage / "assets").mkdir(exist_ok=True)
    strands = dict(shading=dict(family="hair", weight=.66, roughness=.47), groom=dict(strands=600, pixels=32))
    for name, write, settings in [("flag", flag, dict(liveCloth=True)), ("hair", hair, dict(materials=dict(hair=strands))),
                                  ("walls", walls, dict(textureEdge=2048)), ("tiles", walls, dict(textureEdge=4096))]:
        write(stage / "assets" / (name + ".glb"))
        revision = c("asset.import", base=revision, id=name, path="assets/" + name + ".glb", author="Engine test",
                     license="Original generated fixture", distribute=True, requestKey="import-" + name,
                     settings=dict(visual=True, **settings))["revision"]
    box = lambda color, size, **more: {"Visual": dict(kind="box", size=size, color=color, **more)}
    place = lambda id, at, components: dict(op="create", id=id, tags=["vault"], at=at, components=components)
    flat = dict(form="flat", water="dry", turf="#465566")
    ops = [
        dict(op="terrain.configure", value=flat),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=STEP),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 2, 7])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 2, 0], fov=50)),
        dict(op="create", id="marker", at=[-3, 1, -1], components=box("#b0563a", [1, 1, 1], shading=dict(family="skin"))),
        *[place(id, [0, 0, 0], {"Visual": dict(kind="model", asset=id)}) for id in ("flag", "hair", "walls")],
        place("tiles", [0, 0, -1], {"Visual": dict(kind="model", asset="tiles")}),
        place("cctv", [3, 3, 5], {"RenderTarget": dict(target=[0, 2, 0], fov=60, size=[512, 288], mode="monitor")}),
        place("monitor", [0, 1.2, 2.5], box("#202020", [1.6, .9, .06], renderTarget="cctv")),
        dict(op="level.configure", value=dict(version=1, initial="hall", shared=["camera", "marker"], scenes=dict(
            hall=dict(), vault=dict(tags=["vault"], terrain=flat)))),
    ]
    revision = c("scene.patch", base=revision, ops=ops, requestKey="scene")["revision"]
    state = build(c, stage, revision)
    # The hall must not have what the vault is the first with.
    app = Path(state["app"])
    vault, = app.glob("levels/*/scenery.json")
    def edges(path):
        return {(k, m[k]) for m in json.loads(path.read_text())["materials"] for k in ("detailEdge", "virtualEdge") if m.get(k)}
    assert not edges(app / "scenery.json") and {k for k, _ in edges(vault)} == {"detailEdge", "virtualEdge"}, edges(vault)
    return state


def moving(graphics):
    """Cloth and hair that the vault simulates."""
    return graphics["geometry"]["presentationSim"]


def desktop(c, state, out):
    exported = c("export.native", build=state["build"], path="dist/desktop", requestKey="native")
    work = out / "desktop"
    work.mkdir(exist_ok=True)
    steps = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"tap": "Enter"}, {"wait": {"phase": "playing"}},
             {"wait": {"tick": TRAVEL + 60}}, {"capture": "vault.png"}, {"inspect": "vault.json"}, {"exit": True}]
    (work / "script.json").write_text(json.dumps(steps))
    proc = subprocess.run([exported["executable"], "--size", "960x540", "--audio", "null", "--data", str(work / "data"),
                           "--script", str(work / "script.json")], capture_output=True, text=True, timeout=300, cwd=work)
    assert not proc.returncode, proc.stderr[-4000:]
    seen = json.loads((work / "vault.json").read_text())
    assert not seen["errors"], seen["errors"]
    assert seen["hud"]["play"]["level"]["id"] == "vault", seen["hud"]["play"]["level"]
    graphics, sim = seen["metrics"]["graphics"], moving(seen["metrics"]["graphics"])
    assert sim["activeCloth"] == 1 and sim["activeGrooms"] == 1, sim
    assert graphics["virtualTexture"]["feedback"], graphics["virtualTexture"]
    pause = max([f["ms"] for f in seen["metrics"]["frameTime"]["long"]], default=0)
    print("desktop", graphics["device"]["backend"], json.dumps(dict(pauseMs=round(pause), sim=sim)), flush=True)
    assert pause < PAUSE, "the picture stood still for %d ms" % pause


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--desktop", action="store_true")
    args = parser.parse_args()
    with workplace(args.out, "first-use-") as out:
        c = Client(args.engine.resolve(), out / "state")
        state = author(c, out)
        web = c("export.web", build=state["build"], path="dist/web", requestKey="web")
        subprocess.run(["node", "tests/e2e/first-use.mjs", web["path"], str(out), str(PAUSE)], cwd=root, check=True, timeout=300)
        if args.desktop:
            desktop(c, state, out)


if __name__ == "__main__":
    main()
