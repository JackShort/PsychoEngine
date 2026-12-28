"""Author a scene with two 4096-texel materials and test virtual texturing in WebGPU.

The grid material has one-texel lines every 16 texels and a hue per 64-texel
cell, so it carries detail the 512 array cannot hold and a misplaced tile
shows as a wrong hue. The smooth material is a periodic gradient with a
gently rolling normal map and no edges at all, so any seam at a tile border
stands out against the array.
A second model holds 2048-texel materials that stream with companions: a
brick panel with a 20 mm height map, whose relief tiles and parallax shift
the forward pass reads, and a cutout leaf card with an emissive map.
No external assets, downloads or authoring service are needed.

A third project streams 4096 surface imports: the grid as the terrain's
ground layer and the smooth gradient on a fixed plane.

--levels authors a two-level game whose opening hall has no virtual
material and whose vault holds the 4096 walls, so the renderer first meets
tiles at the level change. It plays the sealed build in Chromium and, with
--desktop, in the desktop player, and writes levels.json.

--swap builds one project twice, the walls at 512 and then re-imported at
4096, and replaces the models in a running game (models.swap) so the
renderer first meets tiles at the replacement; then it rolls back and swaps
again. A second project does the same for a plane's surface, which
runtime.apply replaces as a material swap. It writes swap.json.

--film renders a flag of live cloth with a 4096 texture. A frame that is
rendered alone matches the same frame of a longer film, the cloth hangs as it
does with a 512 texture, and it has moved between the frames. The native
authoring player (scripts/native.sh) then traces the same frame: the cloth hangs
in the same place and has its tiles.

--desktop exports the same build natively and plays it in the desktop player
(built by scripts/native.sh), then writes what its renderer reports about
tiles to desktop.json beside a screenshot.
"""
import argparse
import json
from math import sin, cos, pi
from pathlib import Path
import struct
import subprocess
import sys
import time
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, workplace  # noqa: E402

EDGE = 4096
# The tick the hall hands over to the vault.
TRAVEL = 60
# The longest a running game may stand still while pipelines compile, in ms.
PAUSE = 5000
TICK_STEP = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    .Ok("{\"state\":{\"n\":${tick}}}")
}
"""


def chunk(key, raw):
    return struct.pack(">I", len(raw)) + key + raw + struct.pack(">I", zlib.crc32(key + raw))


def png(rows, edge=EDGE, alpha=False):
    """RGB or RGBA PNG from (filter, bytes) rows."""
    head = struct.pack(">IIBBBBB", edge, edge, 8, 6 if alpha else 2, 0, 0, 0)
    raw = b"".join(bytes([f]) + r for f, r in rows)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")


def grid():
    """Lines every 16 texels over a hue per 64-texel cell."""
    def cell(cx, cy):
        return (60 + cx * 37 % 160, 60 + cy * 53 % 160, 60 + (cx + cy) * 29 % 160)
    dark = bytes([18, 18, 18]) * EDGE
    rows = []
    for cy in range(EDGE // 64):
        line = bytearray(EDGE * 3)
        for x in range(EDGE):
            line[3 * x:3 * x + 3] = (18, 18, 18) if x % 16 == 0 else cell(x // 64, cy)
        line = bytes(line)
        for y in range(64):
            rows.append((0, dark if y % 16 == 0 else line))
    return png(rows)


def smooth():
    """Periodic gradients: red and blue follow x, green follows y."""
    level = lambda amp, k, t, f=sin: round(128 + amp * f(2 * pi * k * t / EDGE))
    first = bytearray(EDGE * 3)
    for x in range(EDGE):
        first[3 * x:3 * x + 3] = (level(100, 3, x), level(100, 2, 0), level(60, 5, x, cos))
    rows = [(0, bytes(first))]
    for y in range(1, EDGE):
        # The Up filter leaves only green's change along each row.
        step = (level(100, 2, y) - level(100, 2, y - 1)) & 255
        rows.append((2, bytes([0, step, 0]) * EDGE))
    return png(rows)


def bumps():
    """Tangent normals of four by four rolling bumps, periodic like the colour."""
    k = 2 * pi * 4 / EDGE
    cosx = [cos(k * x) for x in range(EDGE)]
    sinx = [sin(k * x) for x in range(EDGE)]
    blue = bytes([255]) * EDGE
    rows = []
    for y in range(EDGE):
        sy, cy = sin(k * y), cos(k * y)
        line = bytearray(EDGE * 3)
        line[0::3] = bytes(round(128 - 63 * c * sy) for c in cosx)
        line[1::3] = bytes(round(128 - 63 * s * cy) for s in sinx)
        line[2::3] = blue
        rows.append((0, bytes(line)))
    return png(rows)


PANEL = 2048


def bricks():
    """Colour and height of bricks 256 by 128 texels with 16-texel mortar,
    every other course offset by half a brick, each brick its own hue."""
    def mortar_x(x, course):
        return (x + (course % 2) * 128) % 256 < 16
    colour, height = [], []
    for y in range(PANEL):
        course, v = y // 128, y % 128
        c = bytearray(PANEL * 3)
        h = bytearray(PANEL)
        dy = min(v - 16, 127 - v)
        for x in range(PANEL):
            bx = (x + (course % 2) * 128) // 256
            if v < 16 or mortar_x(x, course):
                c[3 * x:3 * x + 3] = (70, 68, 64)
                continue
            u = (x + (course % 2) * 128) % 256
            dx = min(u - 16, 255 - u)
            c[3 * x:3 * x + 3] = (120 + bx * 41 % 90, 50 + course * 23 % 50, 40 + (bx + course) * 17 % 40)
            h[x] = 20 + round(230 * min(1, min(dx, dy) / 8))
        colour.append((0, bytes(c)))
        height.append((0, bytes(px for g in h for px in (g, g, g))))
    return png(colour, PANEL), png(height, PANEL)


def leaves():
    """A cutout card of discs with stalks, magenta so cover reads from colour
    alone, and an emissive map of small cyan dots."""
    period = []
    glow = []
    for y in range(256):
        row = bytearray(PANEL * 4)
        lit = bytearray(PANEL * 3)
        cy = y - 128
        for x in range(PANEL):
            cx = x % 256 - 128
            disc = max(0., min(6., 90. - (cx * cx + cy * cy) ** .5)) / 6.
            stalk = 1. if abs(cx) < 1.5 and cy > 0 else 0.
            row[4 * x:4 * x + 4] = (200, 30, 190, round(max(disc, stalk) * 255))
            if (x % 32 - 16) ** 2 + (y % 32 - 16) ** 2 < 25:
                lit[3 * x:3 * x + 3] = (40, 255, 240)
        period.append(bytes(row))
        glow.append(bytes(lit))
    return (png([(0, period[y % 256]) for y in range(PANEL)], PANEL, alpha=True),
            png([(0, glow[y % 256]) for y in range(PANEL)], PANEL))


def walls(path):
    data = bytearray()
    views, accessors, prims = [], [], []

    def view(raw):
        data.extend(bytes((-len(data)) % 4))
        views.append(dict(buffer=0, byteOffset=len(data), byteLength=len(raw)))
        data.extend(raw)
        return len(views) - 1

    def attribute(rows, code="f"):
        count = len(rows[0])
        pack = struct.Struct("<" + str(count) + code).pack
        idx = view(b"".join(pack(*row) for row in rows))
        meta = dict(bufferView=idx, componentType=5126 if code == "f" else 5123,
                    count=len(rows), type={1: "SCALAR", 2: "VEC2", 3: "VEC3"}[count])
        if count == 3 and code == "f":
            meta.update(min=list(map(min, zip(*rows))), max=list(map(max, zip(*rows))))
        accessors.append(meta)
        return len(accessors) - 1

    def quad(corners, normal, material):
        uv = [(0, 1), (1, 1), (1, 0), (0, 0)]
        prims.append(dict(material=material, indices=attribute([(0,), (1,), (2,), (2,), (3,), (0,)], "H"),
                          attributes=dict(POSITION=attribute(corners), NORMAL=attribute([normal] * 4),
                                          TEXCOORD_0=attribute(uv))))

    if path.name == "flag.glb":
        # 12 x 8 squares that hang from their upper edge.
        columns, rows = 13, 9
        spots = [(x / (columns - 1), y / (rows - 1)) for y in range(rows) for x in range(columns)]
        corners = [y * columns + x for y in range(rows - 1) for x in range(columns - 1)]
        order = [(at + step,) for at in corners for step in (0, columns, columns + 1, columns + 1, 1, 0)]
        prims.append(dict(material=0, indices=attribute(order, "H"), attributes=dict(
            POSITION=attribute([(3 * u - 1.5, 3 - 2 * v, 0) for u, v in spots]),
            NORMAL=attribute([(0, 0, 1)] * len(spots)), TEXCOORD_0=attribute(spots))))
        images = [view(grid())]
        materials = [dict(name="flag", doubleSided=True, pbrMetallicRoughness=dict(
            metallicFactor=0, roughnessFactor=.9, baseColorTexture=dict(index=0)))]
    elif path.name == "panels.glb":
        # A brick panel and a leaf card beside the walls, facing +z.
        quad([(5.2, 0, 0), (9.2, 0, 0), (9.2, 4, 0), (5.2, 4, 0)], (0, 0, 1), 0)
        quad([(9.6, 0, 0), (13.6, 0, 0), (13.6, 4, 0), (9.6, 4, 0)], (0, 0, 1), 1)
        colour, height = bricks()
        card, glow = leaves()
        images = [view(colour), view(height), view(card), view(glow)]
        materials = [
            dict(name="bricks", pbrMetallicRoughness=dict(metallicFactor=0, roughnessFactor=.85, baseColorTexture=dict(index=0)),
                 extras=dict(psychoengine=dict(version=1, height=dict(index=1), heightMm=20))),
            dict(name="leaves", alphaMode="MASK", alphaCutoff=.5, emissiveFactor=[1, 1, 1], emissiveTexture=dict(index=3),
                 pbrMetallicRoughness=dict(metallicFactor=0, roughnessFactor=.7, baseColorTexture=dict(index=2))),
        ]
    else:
        # Two 4 m walls facing +z and a floor in front of the grid wall. The
        # floor sits just above the flat terrain, which would flicker through it.
        quad([(-4.2, 0, 0), (-.2, 0, 0), (-.2, 4, 0), (-4.2, 4, 0)], (0, 0, 1), 0)
        quad([(.2, 0, 0), (4.2, 0, 0), (4.2, 4, 0), (.2, 4, 0)], (0, 0, 1), 1)
        quad([(-4.2, .02, 4.2), (-.2, .02, 4.2), (-.2, .02, .2), (-4.2, .02, .2)], (0, 1, 0), 0)
        images = [view(grid()), view(smooth()), view(bumps())]
        materials = [dict(name=name, pbrMetallicRoughness=dict(metallicFactor=0, roughnessFactor=.8,
                                                               baseColorTexture=dict(index=i)))
                     for i, name in enumerate(["grid", "smooth"])]
        materials[1]["normalTexture"] = dict(index=2)
    model = dict(asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0])], nodes=[dict(mesh=0)],
                 meshes=[dict(primitives=prims)], materials=materials,
                 textures=[dict(source=i) for i in range(len(images))],
                 images=[dict(mimeType="image/png", bufferView=i) for i in images],
                 bufferViews=views, accessors=accessors, buffers=[dict(byteLength=len(data))])
    blob = json.dumps(model, separators=(",", ":")).encode()
    blob += b" " * ((-len(blob)) % 4)
    data.extend(bytes((-len(data)) % 4))
    path.write_bytes(struct.pack("<4sIII4s", b"glTF", 2, 28 + len(blob) + len(data), len(blob), b"JSON")
                     + blob + struct.pack("<I4s", len(data), b"BIN\0") + data)


def build(c, stage, revision):
    job = c("build.create", revision=revision, requestKey="build")["id"]
    result = c("job.wait", job=job, timeoutMs=300000)
    assert result["state"] == "succeeded", result
    key = result["result"]["build"]
    return dict(build=key, session=c.session, app=str(stage / ".engine" / "builds" / key / ("app-" + key)))


def author(c, out, edge=EDGE, name="project"):
    stage = out / name
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    source = stage / "assets/walls.glb"
    source.parent.mkdir(exist_ok=True)
    walls(source)
    begin = time.monotonic()
    imported = c("asset.import", base=opened["revision"], id="walls", path="assets/walls.glb",
                 author="Engine test", license="Original generated fixture", distribute=True, requestKey="import",
                 settings=dict(visual=True, textureEdge=edge))
    seconds = time.monotonic() - begin
    panels = stage / "assets/panels.glb"
    walls(panels)
    begin = time.monotonic()
    second = c("asset.import", base=imported["revision"], id="panels", path="assets/panels.glb",
               author="Engine test", license="Original generated fixture", distribute=True, requestKey="panels",
               settings=dict(visual=True, textureEdge=min(edge, PANEL), virtual=edge > 512))
    panel_seconds = time.monotonic() - begin
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=TICK_STEP),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 2, 6])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 2, 0], fov=50)),
        dict(op="create", id="walls", at=[0, 0, 0], components={"Visual": dict(kind="model", asset="walls")}),
        dict(op="create", id="panels", at=[0, 0, 0], components={"Visual": dict(kind="model", asset="panels")}),
    ]
    revision = c("scene.patch", base=second["revision"], ops=ops, requestKey="scene")["revision"]
    state = build(c, stage, revision)
    report = imported["details"]["report"]
    state.update(source=dict(virtualTexture=report.get("virtualTexture"), textureDetail=report.get("textureDetail"),
                             glbBytes=source.stat().st_size, importSeconds=round(seconds, 2)))
    report = second["details"]["report"]
    state.update(panelSource=dict(virtualTexture=report.get("virtualTexture"), relief=report.get("relief"),
                                  glbBytes=panels.stat().st_size, importSeconds=round(panel_seconds, 2)))
    return state


def ground(c, out):
    """Terrain and a fixed surface whose named surfaces stream tiles."""
    stage = out / "ground"
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    revision = opened["revision"]
    for id, image in [("grid", grid()), ("smooth", smooth())]:
        source = stage / "assets" / (id + ".png")
        source.parent.mkdir(exist_ok=True)
        source.write_bytes(image)
        revision = c("asset.import", base=revision, id=id, path="assets/" + id + ".png", author="Engine test",
                     license="Original generated fixture", distribute=True, requestKey="import-" + id,
                     settings=dict(kind="surface", textureEdge=EDGE))["revision"]
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566",
                                                surfaces=dict(ground=dict(material="grid", meters=4)))),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=TICK_STEP),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 2, 6])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 0, 0], fov=50)),
        dict(op="create", id="plate", at=[8, .02, 0],
             components={"Visual": dict(kind="plane", size=[4, 1, 4], uvMeters=[4, 4], material="smooth")}),
    ]
    revision = c("scene.patch", base=revision, ops=ops, requestKey="scene")["revision"]
    return build(c, stage, revision)


def levels(c, out):
    """An opening hall without tiles, then a vault whose walls stream 4096 tiles."""
    stage = out / "levels"
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    source = stage / "assets/walls.glb"
    source.parent.mkdir(exist_ok=True)
    walls(source)
    imported = c("asset.import", base=opened["revision"], id="walls", path="assets/walls.glb",
                 author="Engine test", license="Original generated fixture", distribute=True, requestKey="import",
                 settings=dict(visual=True, textureEdge=EDGE))
    step = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    let lvl = ci.field("level") catch { _ => std.json.Cursor.new("{}") }
    let lid = lvl.str_or("id", "") catch { _ => "" }
    let pend = std.text.from_utf8_lossy(lvl.field("pending").raw() catch { _ => "null" })
    if (pend == "null" || pend == "false" || pend == "") && lid == "hall" && tick >= TRAVELu64 {
        return .Ok("{\"state\":{\"n\":${tick}},\"level\":{\"to\":\"vault\"}}")
    }
    .Ok("{\"state\":{\"n\":${tick}}}")
}
""".replace("TRAVEL", str(TRAVEL))
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=step),
        dict(op="ui.set", source=dict(version=1, css="", jsx="""
function view(u){return u.game.phase==="playing"?<screen><button id="pause" style={{position:"absolute",right:0,bottom:0}} onPress="pause">II</button></screen>:<screen><button id="begin" autofocus onPress="begin">Start</button>
  <button id="save" onPress="save">Save</button><button id="load" onPress="load">Load</button></screen>}
function handle(e){if(e.action)command(e.action==="begin"?"start":e.action,{slot:"local"})}""")),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 2, 6])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 2, 0], fov=50)),
        dict(op="create", id="marker", at=[0, 1, 0], components={"Visual": dict(kind="box", size=[2, 2, 2], color="#b0563a")}),
        dict(op="create", id="walls", tags=["vault"], at=[0, 0, 0], components={"Visual": dict(kind="model", asset="walls")}),
        dict(op="level.configure", value=dict(version=1, initial="hall", shared=["camera"],
                                              scenes=dict(hall=dict(), vault=dict(tags=["vault"])))),
    ]
    revision = c("scene.patch", base=imported["revision"], ops=ops, requestKey="scene")["revision"]
    state = build(c, stage, revision)
    app = Path(state["app"])
    opening = json.loads((app / "scenery.json").read_text())["materials"]
    assert not any(m.get("virtualEdge") for m in opening), opening
    vault = [json.loads(p.read_text()) for p in app.glob("levels/*/scenery.json")]
    assert len(vault) == 1, list(app.glob("levels/*"))
    streamed = [m for m in vault[0]["materials"] if m.get("virtualEdge") == EDGE]
    assert len(streamed) == 2, vault[0]["materials"]
    pages = list(app.glob("levels/*/materials/*-v*-*-*.mat"))
    assert len(pages) == 2 * 84, len(pages)
    state["vaultSlots"] = [m["slot"] for m in streamed]
    return state


def play_levels(c, state, out, native):
    """The level change in Chromium and, with `native`, in the desktop player."""
    result = dict(build=state["build"], vaultSlots=state["vaultSlots"])
    web = c("export.web", build=state["build"], path="dist/web", requestKey="web")
    subprocess.run(["node", "tests/e2e/virtual-levels.mjs", web["path"], str(out / "levels-browser.json")],
                   cwd=root, check=True, timeout=600)
    result["browser"] = json.loads((out / "levels-browser.json").read_text())
    # A capture that crosses into the vault waits for its tiles.
    run = c("run.start", revision=c("session.attach")["revision"], requestKey="travel")["run"]
    c("run.step", run=run, expectedTick=0, ticks=TRAVEL + 20, requestKey="travelled")
    recording = c("run.recording", run=run)["recording"]
    for backend in ["browser", "native"][:1 + native]:
        shot = c("render.capture", build=state["build"], recording=recording, tick=TRAVEL + 10, profile="standard",
                 resolution=[960, 540], backend=backend, requestKey="vault-" + backend)
        tiles, = shot["virtualTiles"]
        assert tiles["settled"] and tiles["residentTiles"] > 0 and tiles["missingTiles"] == 0, (backend, tiles)
        print(backend, "capture", json.dumps(tiles), flush=True)
        # A clip starts with the tiles of its first view alone, whatever its
        # worker showed before. This view needs few.
        clip = c("render.capture", build=state["build"], recording=recording, tick=TRAVEL + 10, profile="standard",
                 resolution=[960, 540], backend=backend, frames=2, fps=30, requestKey="clip-" + backend,
                 views=[dict(eye=[0, 60, .1], target=[0, 0, 0], fov=50)])
        few, = clip["virtualTiles"]
        assert few["settled"] and few["residentTiles"] < tiles["residentTiles"], (backend, tiles, few)
    if native:
        exported = c("export.native", build=state["build"], path="dist/desktop", requestKey="native")
        work = out / "levels-desktop"
        work.mkdir(exist_ok=True)
        # A busy machine draws few frames per tick and lowers the automatic
        # resolution, where the 512 array is enough and no tile is wanted.
        full = {"command": {"kind": "platform", "name": "resolution", "data": {"scale": 1}}}
        steps = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, full, {"tap": "Enter"}, {"wait": {"phase": "playing"}},
                 {"wait": {"tick": TRAVEL // 3}}, {"inspect": "hall.json"}, {"wait": {"frames": 700}},
                 {"capture": "vault.png"}, {"inspect": "vault.json"}, {"press": "pause"}, {"wait": {"node": "save"}},
                 {"press": "save"}, {"wait": {"frames": 10}}, {"exit": True}]
        # The first picture after a cold restore has its tiles.
        again = [{"wait": {"node": "load"}}, {"wait": {"frames": 10}}, full, {"press": "load"},
                 {"wait": {"phase": "playing"}}, {"wait": {"frames": 1}}, {"capture": "restored.png"},
                 {"inspect": "restored.json"}, {"exit": True}]
        for name, script in ("script.json", steps), ("again.json", again):
            (work / name).write_text(json.dumps(script))
            proc = subprocess.run([exported["executable"], "--size", "960x540", "--audio", "null", "--data", str(work / "data"),
                                   "--script", str(work / name)], capture_output=True, text=True, timeout=600, cwd=work)
            assert not proc.returncode, proc.stderr[-4000:]
        read = lambda name: json.loads((work / name).read_text())
        hall, vault, restored = read("hall.json"), read("vault.json"), read("restored.json")
        tiles = restored["metrics"]["graphics"]["virtualTexture"]
        print("desktop restore", json.dumps({k: tiles.get(k) for k in ("restored", "residentTiles", "missingTiles")}), flush=True)
        assert not restored["errors"] and restored["hud"]["play"]["level"]["id"] == "vault", restored["errors"]
        # A busy machine may still be compiling after the two seconds the player gives it.
        assert tiles["restored"]["ms"] > 2000 or tiles["restored"]["found"] and tiles["residentTiles"] > 0, tiles
        assert not vault["errors"], vault["errors"]
        before, after = hall["metrics"]["graphics"], vault["metrics"]["graphics"]
        assert hall["hud"]["play"]["level"]["id"] == "hall" and vault["hud"]["play"]["level"]["id"] == "vault"
        assert not (before.get("virtualTexture") or {}).get("enabled"), before.get("virtualTexture")
        vt = after["virtualTexture"]
        assert vt["enabled"] and vt["feedback"] and vt["residentTiles"] > 0, vt
        assert vt["missingTiles"] <= vt["requestedTiles"] // 10, vt
        pause = max([f["ms"] for f in vault["metrics"]["frameTime"]["long"]], default=0)
        assert pause < PAUSE, "the game stood still for %d ms at the level change" % pause
        result["desktop"] = dict(hall=before.get("virtualTexture"), vault={k: vt.get(k) for k in (
            "format", "slots", "feedback", "requestedTiles", "residentTiles", "missingTiles", "cacheBytes", "pagesReceived", "uploads")},
            level=vault["hud"]["play"]["level"]["id"], memory=after["memory"], device=after["device"]["name"])
        print("desktop levels", json.dumps(result["desktop"]["vault"]), flush=True)
    (out / "levels.json").write_text(json.dumps(result, indent=2))
    return result


def swap_builds(c, out, kind):
    """One project, two builds: the walls model (or, for "surface", a plane's
    surface) at 512 with no tiles, then re-imported at 4096."""
    stage = out / ("swap-" + kind)
    c("project.create", path=str(stage), template="blank", requestKey="create")
    opened = c("session.open", project=str(stage), requestKey="open")
    c.session = opened["session"]
    meta = dict(author="Engine test", license="Original generated fixture", distribute=True)
    if kind == "model":
        source = stage / "assets/walls.glb"
        source.parent.mkdir(exist_ok=True)
        walls(source)
        load = lambda base, edge, key: c("asset.import", base=base, id="walls", path="assets/walls.glb", requestKey=key,
                                         settings=dict(visual=True, textureEdge=edge), **meta)["revision"]
        thing = dict(op="create", id="walls", at=[0, 0, 0], components={"Visual": dict(kind="model", asset="walls")})
    else:
        source = stage / "assets/grid.png"
        source.parent.mkdir(exist_ok=True)
        source.write_bytes(grid())
        load = lambda base, edge, key: c("asset.import", base=base, id="grid", path="assets/grid.png", requestKey=key,
                                         settings=dict(kind="surface", textureEdge=edge), **meta)["revision"]
        # As in ground(): a fixed plate under a camera that looks down at it.
        thing = dict(op="create", id="plate", at=[0, .02, 0], components={"Visual": dict(
            kind="plane", size=[4, 1, 4], uvMeters=[4, 4], material="grid")})
    first = load(opened["revision"], 512, "import-512")
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=TICK_STEP),
        # A busy machine lowers the automatic resolution, where the 512 array
        # is enough and no tile is wanted.
        dict(op="ui.set", source=dict(version=1, css="", jsx="""
function view(u){return u.game.phase==="playing"?<screen/>:<screen><button id="begin" autofocus onPress="begin">Start</button></screen>}
function handle(e){if(e.action==="begin"){command("resolution",{scale:1});command("start")}}""")),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 2, 6])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 2 if kind == "model" else 0, 0], fov=50)),
        thing,
    ]
    small = c("scene.patch", base=first, ops=ops, requestKey="scene")["revision"]
    large = load(small, EDGE, "import-4096")
    builds = {}
    for name, revision in (("small", small), ("large", large)):
        job = c("build.create", revision=revision, requestKey="build-" + name)["id"]
        result = c("job.wait", job=job, timeoutMs=300000)
        assert result["state"] == "succeeded", result
        builds[name] = result["result"]["build"]
    scenery = json.loads((stage / ".engine/builds" / builds["large"] / ("app-" + builds["large"]) / "scenery.json").read_text())
    edges = [m["virtualEdge"] for m in scenery["materials"] if m.get("virtualEdge")]
    assert edges == ([EDGE, EDGE] if kind == "model" else [EDGE]), scenery["materials"]
    return dict(kind=kind, session=c.session, small=builds["small"], large=builds["large"])


def live_swap(c, state, out):
    """A running game whose model replacement brings in its first tiles."""
    nonce = str(time.time_ns())
    call = lambda op, key, **params: c(op, requestKey=nonce + "-" + key, **params)
    plan = dict(fromBuild=state["small"], build=state["large"])
    model = state["kind"] == "model"
    if model:
        preflight = c("models.preflight", **plan)
        assert preflight["compatible"] and [x["id"] for x in preflight["changed"]] == ["walls"], preflight
    else:
        preflight = c("runtime.preflight", **plan)
        assert preflight["compatible"], preflight

    def swap(key, control, **target):
        target.pop("attachment", None)
        if model:
            return call("models.swap", key, attachment=control, **target)
        # The planner picks a material swap when only surfaces change.
        applied = call("runtime.apply", key, attachment=control, **target)
        kinds = [a.get("kind") for a in applied["applied"]]
        assert kinds == ["materialSwap"], applied
        return dict(applied["applied"][0], rollback=applied["rollback"], tick=applied["applied"][0].get("tick"))
    instance = call("runtime.open", "open", build=state["small"], controls=True, width=960, height=540)["instance"]
    rows = []
    try:
        read = call("runtime.attach", "read", instance=instance)["attachment"]
        control = call("runtime.attach", "control", instance=instance, access="control")["attachment"]

        def sample(label, build, done, seconds=40):
            deadline = time.monotonic() + seconds
            pause = 0
            while True:
                # An answer needs a new frame, so it takes as long as the game
                # stands still. New pipelines must compile behind it.
                asked = time.monotonic()
                q = c("runtime.query", attachment=read, parts=["renderer", "memory"])
                pause = max(pause, round((time.monotonic() - asked) * 1000))
                assert pause < PAUSE, "%s: the game stood still for %d ms" % (label, pause)
                vt = q["renderer"].get("virtualTexture") or {}
                assert q["memory"]["streaming"]["errors"] == [], q["memory"]["streaming"]
                if q["modelBuild"] == build and done(vt):
                    break
                assert time.monotonic() < deadline, (label, q["modelBuild"], vt)
                time.sleep(0.1)
            row = dict(label=label, pauseMs=pause, modelBuild=q["modelBuild"], generation=q["renderer"]["geometry"]["modelGeneration"],
                       **{k: vt.get(k) for k in ("enabled", "feedback", "slots", "requestedTiles", "residentTiles",
                                                 "missingTiles", "pagesReceived", "uploads", "cacheBytes")})
            rows.append(row)
            print("swap", state["kind"], json.dumps(row), flush=True)
            return row

        call("runtime.input", "play", attachment=control, actions=[dict(type="press", key="Enter"), dict(type="wait", ms=520)])
        before = sample("512", state["small"], lambda vt: True, 12)
        assert not before["enabled"], before
        settled = lambda vt: vt.get("enabled") and vt.get("feedback") and vt.get("residentTiles", 0) > 0 and \
            vt.get("missingTiles", 1) <= vt.get("requestedTiles", 0) // 10
        forward = swap("forward", control, **plan)
        tiles = sample("4096", state["large"], settled)
        back = swap("back", control, **forward["rollback"])
        sample("512 again", state["small"], lambda vt: not vt.get("residentTiles"))
        again = swap("again", control, **plan)
        tiles_again = sample("4096 again", state["large"], settled)
        result = dict(state, preflight=dict(changed=preflight.get("changed")), swaps=[forward.get("tick"), back.get("tick"), again.get("tick")],
                      rows=rows)
        assert tiles["generation"] < tiles_again["generation"]
        return result
    finally:
        call("runtime.close", "close", instance=instance)


def flag_frames(engine, out, jobs, **render):
    """Cloth goes through every tick before an exposure, and the exposure loads its own tiles."""
    shots = {}
    for edge in (EDGE, 512):
        c, stage = Client(engine, out / f"state-film-{edge}"), out / f"film-{edge}"
        c("project.create", path=str(stage), template="blank", requestKey="create")
        opened = c("session.open", project=str(stage), requestKey="open")
        c.session = opened["session"]
        source = stage / "assets/flag.glb"
        source.parent.mkdir(exist_ok=True)
        walls(source)
        base = c("asset.import", base=opened["revision"], id="flag", path="assets/flag.glb", author="Engine test",
                 license="Original generated fixture", distribute=True, requestKey="flag",
                 settings=dict(visual=True, textureEdge=edge, liveCloth=dict(wind=[1, 0, -1.5])))["revision"]
        ops = [dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#465566")),
               dict(op="game.set", field="environment", value=dict(sun=[.3, .6, .7])),
               dict(op="create", id="flag", at=[0, 0, 0], components={"Visual": dict(kind="model", asset="flag")})]
        build_ = build(c, stage, c("scene.patch", base=base, ops=ops, requestKey="scene")["revision"])["build"]
        run = c("run.start", requestKey="run")["run"]
        c("run.step", run=run, expectedTick=0, ticks=120, requestKey="step")
        shot = dict(id="flag", range=[0, 90], tracks=dict(eye=[0, 2.4, .9], target=[0, 2.7, 0], focalMm=30))
        source = dict(build=build_, recording=c("run.recording", run=run)["recording"], width=640, height=360, preset="review",
                      temporal=2, spatial=1, warmup=1, outputs=["png"], passes=["objectId"],
                      sequence=dict(version=1, title="Flag", sensorMm=36, aspect=[16, 9], fps=[60, 1], shots=[shot]))
        for key, frames in jobs:
            trace = dict(pathTrace=dict(samples=16, bounces=2, denoise=True)) if key == "traced" else {}
            plan = c("film.plan", **source, **trace, frames=frames, requestKey="plan-" + key)["id"]
            job = c("film.render", plan=plan, **render, requestKey="render-" + key)["id"]
            result = c("job.wait", job=job, timeoutMs=300000)
            assert result["state"] == "succeeded", str(result)[:1300]
            assert c("film.verify", plan=plan)["valid"]
            for frame in frames:
                folder, name = stage / ".engine/films" / plan, f"{frame:06}"
                shots[edge, key, frame] = dict(
                    png=(folder / "png" / (name + ".png")).read_bytes(),
                    shape=(folder / "passes/objectId" / (name + ".exr")).read_bytes(),
                    report=json.loads((folder / "frames" / (name + ".json")).read_text())["reports"]["beauty"])
    return shots


def check_flag(shots, out):
    for edge in (EDGE, 512):
        assert shots[edge, "both", 80]["png"] == shots[edge, "alone", 80]["png"], ("alone", edge)
        assert shots[edge, "both", 20]["shape"] != shots[edge, "both", 80]["shape"], ("the cloth hangs still", edge)
    for frame in (20, 80):
        large, small = shots[EDGE, "both", frame], shots[512, "both", frame]
        assert large["shape"] == small["shape"], ("tiles changed the cloth", frame)
        assert large["png"] != small["png"], ("the picture shows no tiles", frame)
        assert all(t["settled"] and t["tiles"] and not t["blurredLayers"] for t in large["report"]["virtualTiles"]), large["report"]
        assert large["report"]["simulation"]["ticks"] and "virtualTiles" not in small["report"]
    result = {str(k): dict(tiles=v["report"].get("virtualTiles"), simulation=v["report"]["simulation"]) for k, v in shots.items()}
    (out / "film.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result))


def film(engine, out):
    shots = flag_frames(engine, out, [("both", [20, 80]), ("alone", [80]), ("traced", [80])])
    for edge in (EDGE, 512):
        traced = shots[edge, "traced", 80]
        assert traced["shape"] == shots[edge, "both", 80]["shape"], ("the traced cloth hangs elsewhere", edge)
        assert traced["report"]["simulation"]["ticks"], traced["report"]
    tiles = shots[EDGE, "traced", 80]["report"]["virtualTiles"]
    assert all(t["settled"] and t["tiles"] and not t["blurredLayers"] for t in tiles), tiles
    check_flag(shots, out)


def browser_film(engine, out):
    shots = flag_frames(engine, out, [("both", [20, 80]), ("alone", [80])], backend="browser")
    for edge in (EDGE, 512):
        for name, frame, count in [("both", 20, 21), ("both", 80, 60), ("alone", 80, 81)]:
            report = shots[edge, name, frame]["report"]
            assert report["simulation"]["ticks"] == count, (edge, name, frame, report)
    check_flag(shots, out)


def desktop(c, state, out):
    """The scene in the desktop player: its tile report after streaming."""
    native = c("export.native", build=state["build"], path="dist/desktop", requestKey="native")
    names = json.loads((Path(native["path"]) / "content/manifest.json").read_text())["files"]
    pages = [n for n in names if n.startswith("materials/") and "-v" in n and n.endswith(".mat")]
    assert len(pages) == 2 * 84 + 4 * 20, len(pages)
    work = out / "desktop"
    work.mkdir(exist_ok=True)
    steps = [{"wait": {"phase": "menu"}}, {"wait": {"frames": 10}}, {"tap": "Enter"}, {"wait": {"phase": "playing"}},
             {"wait": {"frames": 40}}, {"inspect": "early.json"}, {"wait": {"frames": 600}},
             {"capture": "desktop.png"}, {"inspect": "settled.json"}, {"exit": True}]
    (work / "script.json").write_text(json.dumps(steps))
    begin = time.monotonic()
    proc = subprocess.run([native["executable"], "--size", "960x540", "--audio", "null", "--data", str(work / "data"),
                           "--script", str(work / "script.json")], capture_output=True, text=True, timeout=600, cwd=work)
    assert not proc.returncode, proc.stderr[-4000:]
    read = lambda name: json.loads((work / name).read_text())
    early, settled = read("early.json"), read("settled.json")
    assert not settled["errors"], settled["errors"]
    graphics = settled["metrics"]["graphics"]
    vt = graphics["virtualTexture"]
    summary = dict(seconds=round(time.monotonic() - begin, 1), device=graphics["device"], profile=graphics["profile"],
                   internal=graphics["internal"], frameMs=settled["metrics"]["frameMs"], memory=graphics["memory"],
                   early={k: early["metrics"]["graphics"]["virtualTexture"].get(k) for k in
                          ("requestedTiles", "residentTiles", "missingTiles", "uploads", "pagesReceived")},
                   settled=vt)
    (out / "desktop.json").write_text(json.dumps(summary, indent=2))
    print("desktop", json.dumps({k: summary[k] for k in ("device", "profile", "internal", "frameMs", "early")}), flush=True)
    print("desktop tiles", json.dumps({k: vt.get(k) for k in ("format", "slots", "feedback", "requestedTiles",
                                                               "residentTiles", "missingTiles", "cacheBytes", "timing")}))
    assert vt["enabled"] and vt["feedback"] and vt["residentTiles"] > 0, vt
    assert vt["missingTiles"] <= vt["requestedTiles"] // 10, vt


def check(args, out):
    c = Client(args.engine.resolve(), out / "state")
    if args.browser_film:
        return browser_film(args.engine.resolve(), out)
    if args.film:
        return film(args.engine.resolve(), out)
    if args.swap:
        results = {}
        for kind in ("model", "surface"):
            trip = out / ("swap-" + kind + "-state.json")
            client = Client(args.engine.resolve(), out / ("state-swap-" + kind))
            if trip.exists():
                state = json.loads(trip.read_text())
                client.session = state["session"]
            else:
                state = swap_builds(client, out, kind)
                trip.write_text(json.dumps(state, indent=2))
            results[kind] = live_swap(client, state, out)
        (out / "swap.json").write_text(json.dumps(results, indent=2))
        return results
    if args.levels:
        trip = out / "levels-state.json"
        client = Client(args.engine.resolve(), out / "state-levels")
        if trip.exists():
            state = json.loads(trip.read_text())
            client.session = state["session"]
        else:
            state = levels(client, out)
            trip.write_text(json.dumps(state, indent=2))
        return play_levels(client, state, out, args.desktop)
    state_path = out / "state.json"
    if state_path.exists():
        state = json.loads(state_path.read_text())
        c.session = state["session"]
        if "ground" not in state:
            state["ground"] = ground(Client(args.engine.resolve(), out / "state-ground"), out)
    else:
        state = author(c, out)
        # The same walls cooked at 512, the conventional path, for comparison.
        state["baseline"] = author(Client(args.engine.resolve(), out / "state-baseline"), out, 512, "baseline")
        state["ground"] = ground(Client(args.engine.resolve(), out / "state-ground"), out)
        state_path.write_text(json.dumps(state, indent=2))
    meta = json.loads((Path(state["app"]) / "scenery.json").read_text())
    layers = [m for m in meta["materials"] if m.get("virtualEdge")]
    print("Prepared", state["build"], "virtual layers", [(m["slot"], m["id"], m["virtualEdge"]) for m in layers], "at", out, flush=True)
    walls_ = [m for m in layers if m["id"].startswith("walls/")]
    panels_ = [m for m in layers if m["id"].startswith("panels/")]
    assert len(walls_) == 2 and all(m["virtualEdge"] == EDGE for m in walls_), meta["materials"]
    # Bricks colour and relief, leaves colour and emissive.
    assert len(panels_) == 4 and all(m["virtualEdge"] == PANEL for m in panels_), meta["materials"]
    bricks_ = next(m for m in panels_ if m.get("reliefMap") is not None)
    leaves_ = next(m for m in panels_ if m["flags"] & 64)
    state["panelSlots"] = dict(bricks=bricks_["slot"], relief=bricks_["reliefMap"], leaves=leaves_["slot"],
                               glow=next(m["slot"] for m in panels_ if m["slot"] not in
                                         (bricks_["slot"], bricks_["reliefMap"], leaves_["slot"])))
    terrain = json.loads((Path(state["ground"]["app"]) / "scenery.json").read_text())["materials"]
    streamed = {m["id"]: m["slot"] for m in terrain if m.get("virtualEdge") == EDGE}
    assert len(streamed) == 2, terrain
    state["groundSlots"] = streamed
    state["wallSlots"] = dict(grid=next(m["slot"] for m in walls_ if m["id"] == "walls/0"),
                              smooth=next(m["slot"] for m in walls_ if m["id"] == "walls/1"))
    state_path.write_text(json.dumps(state, indent=2))
    pages = sorted(p.name for p in (Path(state["app"]) / "materials").glob("*-v*-*-*.mat"))
    assert len(pages) == 2 * 84 + 4 * 20, len(pages)
    if args.desktop:
        return desktop(c, state, out)
    if args.prepare:
        return
    subprocess.run(["node", "tests/e2e/virtual-texturing.mjs", str(out)], cwd=root, check=True, timeout=900)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--prepare", action="store_true")
    parser.add_argument("--desktop", action="store_true")
    parser.add_argument("--levels", action="store_true")
    parser.add_argument("--swap", action="store_true")
    parser.add_argument("--film", action="store_true")
    parser.add_argument("--browser-film", action="store_true", help="Verify real WebGPU cloth, tile and shutter history")
    args = parser.parse_args()
    with workplace(args.out, "virtual-check-", keep=args.prepare) as out:
        check(args, out)


if __name__ == "__main__":
    main()
