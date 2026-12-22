"""Write the small original assets that the shading and lighting-depth
fixtures import: a relief tile (also streamed as virtual tiles and with a
second layer), a brushed metal sphere (also coarse), coarse spheres whose
normal map tilts every normal one way, an eye, a skin sample and skin with
wrinkle maps for
tests/fixtures/shading.assets, a decal surface with its glow for
tests/fixtures/lighting-depth.assets, and a surface whose normal map tilts
every normal one way for tests/fixtures/normal-frames.assets, and the grass,
rock, sand, snow and grass blades of tests/fixtures/highland.assets. Output is deterministic, so running
this again leaves the committed files unchanged.

python3 -B tests/fixtures/material_depth_assets.py
"""
import io
import json
import math
from pathlib import Path
import struct
import zipfile
import zlib

HERE = Path(__file__).resolve().parent
NOTICE = dict(license="Original engine test data", author="Engine fixtures", distribute=True)


def png(width, height, pixel):
    """RGBA PNG from pixel(x, y) -> 4 bytes, in rows from the top."""
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            rows.extend(bytes(max(0, min(255, round(c))) for c in pixel(x, y)))
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)
    head = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(bytes(rows), 9))
            + chunk(b"IEND", b""))


class Gltf:
    """One mesh, one node and its images, packed in a GLB."""
    def __init__(self):
        self.data = bytearray()
        self.views, self.accessors, self.images = [], [], []

    def view(self, raw):
        while len(self.data) % 4:
            self.data.append(0)
        self.views.append(dict(buffer=0, byteOffset=len(self.data), byteLength=len(raw)))
        self.data.extend(raw)
        return len(self.views) - 1

    def accessor(self, kind, rows, bounds=False):
        flat = [v for row in rows for v in row] if kind != "SCALAR" else list(rows)
        component, code = ("H", 5123) if kind == "SCALAR" else ("f", 5126)
        entry = dict(bufferView=self.view(struct.pack(f"<{len(flat)}{component}", *flat)),
                     componentType=code, count=len(rows), type=kind)
        if bounds:
            entry["min"] = [min(r[i] for r in rows) for i in range(3)]
            entry["max"] = [max(r[i] for r in rows) for i in range(3)]
        self.accessors.append(entry)
        return len(self.accessors) - 1

    def image(self, raw):
        self.images.append(dict(bufferView=self.view(raw), mimeType="image/png"))
        return len(self.images) - 1

    def glb(self, mesh, material, used=(), shapes=None):
        """`shapes` maps blend shape names to (rest weight, position offsets)."""
        positions, normals, uvs, indices = mesh
        attributes = dict(POSITION=self.accessor("VEC3", positions, True), NORMAL=self.accessor("VEC3", normals),
                          TEXCOORD_0=self.accessor("VEC2", uvs))
        primitive = dict(attributes=attributes, indices=self.accessor("SCALAR", indices), material=0)
        mesh_entry = dict(primitives=[primitive])
        if shapes:
            primitive["targets"] = [dict(POSITION=self.accessor("VEC3", offsets, True)) for _, offsets in shapes.values()]
            mesh_entry["weights"] = [weight for weight, _ in shapes.values()]
            mesh_entry["extras"] = dict(targetNames=list(shapes))
        doc = dict(asset=dict(version="2.0", generator="material_depth_assets.py"), scene=0,
                   scenes=[dict(nodes=[0])], nodes=[dict(mesh=0, name=material["name"])],
                   meshes=[mesh_entry], materials=[material],
                   buffers=[dict(byteLength=len(self.data))], bufferViews=self.views, accessors=self.accessors)
        if self.images:
            doc["images"] = self.images
            doc["textures"] = [dict(source=i) for i in range(len(self.images))]
        if used:
            doc["extensionsUsed"] = list(used)
        text = json.dumps(doc, separators=(",", ":")).encode()
        text += b" " * (-len(text) % 4)
        binary = bytes(self.data) + b"\0" * (-len(self.data) % 4)
        return (b"glTF" + struct.pack("<II", 2, 28 + len(text) + len(binary)) + struct.pack("<I", len(text))
                + b"JSON" + text + struct.pack("<I", len(binary)) + b"BIN\0" + binary)


def quad(size):
    """A square in the XZ plane facing +Y, the texture's top toward -Z."""
    h = size / 2
    positions = [(-h, 0, -h), (h, 0, -h), (-h, 0, h), (h, 0, h)]
    uvs = [(0, 0), (1, 0), (0, 1), (1, 1)]
    return positions, [(0, 1, 0)] * 4, uvs, [0, 2, 1, 1, 2, 3]


def sphere(radius, rings=24, spokes=48, planar=False):
    """A UV sphere. Its texture wraps once around Y, or with `planar` is
    projected along +Z onto the front half, centred on the texture."""
    positions, normals, uvs, indices = [], [], [], []
    for i in range(rings + 1):
        theta = math.pi * i / rings
        for j in range(spokes + 1):
            phi = 2 * math.pi * j / spokes
            n = (math.sin(theta) * math.sin(phi), math.cos(theta), math.sin(theta) * math.cos(phi))
            positions.append(tuple(radius * c for c in n))
            normals.append(n)
            if planar:
                # The back half reads the sclera at the texture's corner.
                uvs.append((0.5 + 0.5 * n[0], 0.5 - 0.5 * n[1]) if n[2] > -0.05 else (0.04, 0.5))
            else:
                uvs.append((j / spokes, i / rings))
    for i in range(rings):
        for j in range(spokes):
            a = i * (spokes + 1) + j
            b = a + spokes + 1
            indices += [a, b, a + 1, a + 1, b, b + 1]
    return positions, normals, uvs, indices


def bricks(n=256, grain=0.0):
    """Height, occlusion and colour of a running bond: four courses of four
    bricks, mortar joints and bevels in proportion to `n`. `grain` is a
    one-texel checker of that depth, detail a smaller copy averages away."""
    def at(x, y):
        course = y * 4 // n
        shift = (n // 8) if course % 2 else 0
        u = (x + shift) % (n // 4)
        v = y % (n // 4)
        joint = 5 * n // 256
        edge = min(u, n // 4 - 1 - u, v, n // 4 - 1 - v) - joint
        h = max(0.0, min(1.0, edge / (7 * n / 256)))
        brick = ((x + shift) // (n // 4)) % 4 + 4 * course
        return h, brick
    def color(x, y):
        h, brick = at(x, y)
        tone = 0.9 + 0.2 * ((brick * 37) % 11) / 10
        top = (152 * tone, 108 * tone, 88 * tone)
        mortar = (176, 170, 160)
        speck = 1 + grain * (1 if (x + y) % 2 else -1)
        return [(m + (t - m) * min(1, h * 3)) * speck for t, m in zip(top, mortar)] + [255]
    def height(x, y):
        h, _ = at(x, y)
        return (255 * h,) * 3 + (255,)
    def occlusion(x, y):
        h, _ = at(x, y)
        return (255 * (0.35 + 0.65 * h),) * 3 + (255,)
    return png(n, n, color), png(n, n, height), png(n, n, occlusion)


def relief_tile():
    g = Gltf()
    color, height, occlusion = bricks()
    c, h, o = g.image(color), g.image(height), g.image(occlusion)
    rough = g.image(png(4, 4, lambda x, y: (255, 210, 0, 255)))
    material = dict(name="bricks", pbrMetallicRoughness=dict(baseColorTexture=dict(index=c),
                    metallicRoughnessTexture=dict(index=rough), metallicFactor=0, roughnessFactor=1),
                    occlusionTexture=dict(index=o),
                    extras=dict(psychoengine=dict(version=1, height=dict(index=h), heightMm=24)))
    return g.glb(quad(1.6), material)


def relief_tile_virtual():
    """The same bricks with a 1024 colour map, imported to stream as virtual
    tiles. The relief map keeps the 256 height and occlusion."""
    g = Gltf()
    color, _, _ = bricks(1024, grain=0.3)
    _, height, occlusion = bricks()
    c, h, o = g.image(color), g.image(height), g.image(occlusion)
    rough = g.image(png(4, 4, lambda x, y: (255, 210, 0, 255)))
    material = dict(name="bricks-fine", pbrMetallicRoughness=dict(baseColorTexture=dict(index=c),
                    metallicRoughnessTexture=dict(index=rough), metallicFactor=0, roughnessFactor=1),
                    occlusionTexture=dict(index=o),
                    extras=dict(psychoengine=dict(version=1, height=dict(index=h), heightMm=24)))
    return g.glb(quad(1.6), material)


def blend_tile():
    """The bricks with a glossy green second layer the file carries. Its mask
    is clear on the left third, full on the right third and ramps between,
    where the layer reaches into the mortar joints before the brick tops."""
    g = Gltf()
    color, height, occlusion = bricks(grain=0.05)  # its own colour map: a bundle keys relief by colour
    c, h, o = g.image(color), g.image(height), g.image(occlusion)
    rough = g.image(png(4, 4, lambda x, y: (255, 210, 0, 255)))
    moss = g.image(png(64, 64, lambda x, y: (46 + 8 * ((x * 7 + y * 3) % 5), 128 + 10 * ((x + 2 * y) % 3), 52, 255)))
    ramp = lambda x, y: (255 * max(0.0, min(1.0, (x / 63 - 0.3) / 0.4)),) * 3 + (255,)
    mask = g.image(png(64, 64, ramp))
    layer = dict(color=dict(index=moss), mask=dict(index=mask), roughness=0.25, metallic=0, height=0.6, sharpness=0.75)
    material = dict(name="bricks-layered", pbrMetallicRoughness=dict(baseColorTexture=dict(index=c),
                    metallicRoughnessTexture=dict(index=rough), metallicFactor=0, roughnessFactor=1),
                    occlusionTexture=dict(index=o),
                    extras=dict(psychoengine=dict(version=1, height=dict(index=h), heightMm=24, layer=layer)))
    return g.glb(quad(1.6), material)


def skin_tile():
    """Skin carrying its own scattering and cavity maps: the left half
    scatters least and keeps its whole highlight, the right half scatters
    the family's full distance and keeps a quarter of it."""
    g = Gltf()
    c = g.image(png(4, 4, lambda x, y: (200, 150, 130, 255)))
    rough = g.image(png(4, 4, lambda x, y: (255, 115, 0, 255)))
    reach = g.image(png(64, 64, lambda x, y: (0 if x < 32 else 255,) * 3 + (255,)))
    cavity = g.image(png(64, 64, lambda x, y: (255 if x < 32 else 64,) * 3 + (255,)))
    skin = dict(family="skin", weight=1, roughness=0.45, ior=1.4)
    material = dict(name="skin-sample", pbrMetallicRoughness=dict(baseColorTexture=dict(index=c),
                    metallicRoughnessTexture=dict(index=rough), metallicFactor=0, roughnessFactor=1),
                    extras=dict(psychoengine=dict(version=1, shading=skin, scattering=dict(index=reach), cavity=dict(index=cavity))))
    return g.glb(quad(0.5), material)


def wrinkle_tile():
    """Skin with wrinkle maps: one region on the left half, one on the right.
    `raise`, at full weight, stretches the left, whose stretched map tilts
    along +U; `frown`, at half weight, compresses the right, whose
    compressed map tilts up the image. The skin's own normal map is flat."""
    g = Gltf()
    c = g.image(png(4, 4, lambda x, y: (200, 150, 130, 255)))
    stretched = g.image(png(4, 4, lambda x, y: (200, 128, 255, 255)))
    compressed = g.image(png(4, 4, lambda x, y: (128, 200, 255, 255)))
    regions = g.image(png(64, 64, lambda x, y: (255, 0, 0, 0) if x < 32 else (0, 255, 0, 0)))
    skin = dict(family="skin", weight=1, roughness=0.45, ior=1.4)
    wrinkles = dict(stretched=dict(index=stretched), compressed=dict(index=compressed), regions=dict(index=regions),
                    shapes={"raise": [1, 0], "frown": [0, -1]})
    material = dict(name="wrinkled-skin", pbrMetallicRoughness=dict(baseColorTexture=dict(index=c),
                    metallicFactor=0, roughnessFactor=0.45),
                    extras=dict(psychoengine=dict(version=1, shading=skin, wrinkles=wrinkles)))
    # The shapes barely move the tile, so it shades as it lies.
    lift = [(0, 0.0005, 0)] * 4
    return g.glb(quad(0.5), material, shapes={"raise": (1, lift), "frown": (0.5, lift)})


def brushed(rings=48, spokes=96):
    g = Gltf()
    material = dict(name="brushed", pbrMetallicRoughness=dict(baseColorFactor=[0.92, 0.92, 0.95, 1],
                    metallicFactor=1, roughnessFactor=0.3),
                    extensions=dict(KHR_materials_anisotropy=dict(anisotropyStrength=0.9, anisotropyRotation=0)))
    return g.glb(sphere(0.6, rings=rings, spokes=spokes), material, used=["KHR_materials_anisotropy"])


def tilted(x, y):
    """A coarse sphere whose normal map tilts every normal by x along the
    texture's +U and y along its green axis, so the frame it turns in shows
    across each face."""
    g = Gltf()
    z = math.sqrt(1 - x * x - y * y)
    normal = g.image(png(4, 4, lambda *_: (round(128 + 127 * x), round(128 + 127 * y), round(128 + 127 * z), 255)))
    white = g.image(png(4, 4, lambda *_: (255, 255, 255, 255)))
    material = dict(name="tilted", pbrMetallicRoughness=dict(baseColorTexture=dict(index=white), metallicFactor=0,
                    roughnessFactor=0.6), normalTexture=dict(index=normal))
    return g.glb(sphere(0.6, rings=8, spokes=16), material)


def eye(n=256, iris=0.16, pupil=0.06):
    def pixel(x, y):
        u, v = (x + 0.5) / n - 0.5, (y + 0.5) / n - 0.5
        r = math.hypot(u, v)
        if r < pupil:
            return (12, 10, 10, 255)
        if r < iris:
            # Radial fibres, darker toward the rim.
            a = math.atan2(v, u)
            fibre = 0.75 + 0.25 * math.cos(a * 36) * math.cos(a * 7 + r * 40)
            t = (r - pupil) / (iris - pupil)
            return (60 * fibre, (150 - 50 * t) * fibre, (130 - 30 * t) * fibre, 255)
        return (232, 226, 220, 255)
    g = Gltf()
    t = g.image(png(n, n, pixel))
    material = dict(name="eye", pbrMetallicRoughness=dict(baseColorTexture=dict(index=t), metallicFactor=0,
                    roughnessFactor=0.35))
    return g.glb(sphere(0.5, rings=32, spokes=64, planar=True), material)


def decal_sign(n=128):
    """Yellow and dark diagonal stripes inside a dark border, all within a
    rounded rectangle. Outside it the decal is clear."""
    def inside(x, y):
        u, v = abs((x + 0.5) / n - 0.5), abs((y + 0.5) / n - 0.5)
        corner = math.hypot(max(0, u - 0.36), max(0, v - 0.36))
        return corner < 0.1 and u < 0.46 and v < 0.46
    def border(x, y):
        u, v = abs((x + 0.5) / n - 0.5), abs((y + 0.5) / n - 0.5)
        return max(u, v) > 0.36
    def stripe(x, y):
        return ((x + y) // 16) % 2 == 0
    def color(x, y):
        if not inside(x, y):
            return (0, 0, 0, 0)
        if border(x, y):
            return (40, 40, 44, 255)
        return (250, 200, 20, 255) if stripe(x, y) else (30, 30, 30, 255)
    def normal(x, y):
        # Ridges along the stripe edges.
        d = (x + y) % 16
        s = math.sin(d / 16 * 2 * math.pi) * 0.5 if inside(x, y) and not border(x, y) else 0
        return (128 + 127 * s * 0.7071, 128 + 127 * s * 0.7071, 255, 255)
    def roughness(x, y):
        return (77, 77, 77, 255) if stripe(x, y) and not border(x, y) else (230, 230, 230, 255)
    def metallic(x, y):
        return (255, 255, 255, 255) if border(x, y) else (0, 0, 0, 255)
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
        for name, image in [("sign_basecolor.png", color), ("sign_normal.png", normal),
                            ("sign_roughness.png", roughness), ("sign_metallic.png", metallic)]:
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, png(n, n, image))
    return archive.getvalue()


def tilt_surface(x=0.3, y=0.15, n=8):
    """A grey surface whose normal map tilts every normal by x along the
    texture's +U and y up its image, as glTF reads one."""
    z = math.sqrt(1 - x * x - y * y)
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z_:
        for name, pixel in [("tilt_basecolor.png", lambda *_: (180, 180, 180, 255)),
                            ("tilt_normal.png", lambda *_: (round(128 + 127 * x), round(128 + 127 * y),
                                                            round(128 + 127 * z), 255)),
                            ("tilt_roughness.png", lambda *_: (200, 200, 200, 255))]:
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            z_.writestr(info, png(n, n, pixel))
    return archive.getvalue()


def ground_surface(seed, low, high, bump, rough, n=128):
    """A repeating ground tile: value noise in four octaves, coloured from
    `low` to `high`, with the same noise as its bumps."""
    def octave(cells, salt):
        def corner(x, y):
            h = zlib.crc32(struct.pack("<4i", x % cells, y % cells, salt, seed))
            return (h & 0xffff) / 65535
        def at(x, y):
            u, v = x * cells / n, y * cells / n
            i, j = math.floor(u), math.floor(v)
            a, b = u - i, v - j
            a, b = a * a * (3 - 2 * a), b * b * (3 - 2 * b)
            top = corner(i, j) * (1 - a) + corner(i + 1, j) * a
            low_ = corner(i, j + 1) * (1 - a) + corner(i + 1, j + 1) * a
            return top * (1 - b) + low_ * b
        return at
    octaves = [(octave(4 << k, k), 0.5 ** (k + 1)) for k in range(4)]
    heights = [[sum(f(x, y) * w for f, w in octaves) for x in range(n)] for y in range(n)]
    def color(x, y):
        t = min(1, max(0, (heights[y][x] - 0.22) / 0.5))
        return [a + (b - a) * t for a, b in zip(low, high)] + [255]
    def normal(x, y):
        # +U is right and +V up the image.
        dx = (heights[y][(x + 1) % n] - heights[y][x - 1]) * bump
        dy = (heights[y - 1][x] - heights[(y + 1) % n][x]) * bump
        l = math.sqrt(dx * dx + dy * dy + 1)
        return [128 - 127 * dx / l, 128 - 127 * dy / l, 128 + 127 / l, 255]
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
        for name, pixel in [("ground_basecolor.png", color), ("ground_normal.png", normal),
                            ("ground_roughness.png", lambda *_: (rough, rough, rough, 255))]:
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type, info.create_system = zipfile.ZIP_DEFLATED, 3
            z.writestr(info, png(n, n, pixel))
    return archive.getvalue()


def blades(n=128):
    """Eight tapered grass blades standing on the lower edge, cut out."""
    def pixel(x, y):
        up = (n - 1 - y) / (n - 1)
        for k in range(8):
            h = zlib.crc32(bytes([k, 7]))
            root, lean, tall = (k + 0.5) / 8, ((h & 255) / 255 - 0.5) * 0.12, 0.62 + (h >> 8 & 255) / 255 * 0.36
            if up < tall and abs(x / n - root - lean * up * up) < 0.034 * (1 - up / tall) + 0.004:
                shade = 0.72 + 0.28 * up
                return (142 * shade, 186 * shade, 66 * shade, 255)
        return (120, 158, 56, 0)
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as z:
        info = zipfile.ZipInfo("blades_basecolor.png", date_time=(2026, 1, 1, 0, 0, 0))
        info.compress_type, info.create_system = zipfile.ZIP_DEFLATED, 3
        z.writestr(info, png(n, n, pixel))
    return archive.getvalue()


def decal_glow(n=64):
    """A green ring on black."""
    def pixel(x, y):
        r = math.hypot((x + 0.5) / n - 0.5, (y + 0.5) / n - 0.5)
        return (40, 255, 90, 255) if 0.12 < r < 0.2 else (0, 0, 0, 255)
    return png(n, n, pixel)


def main():
    shading = HERE / "shading.assets"
    shading.mkdir(exist_ok=True)
    eye_shading = dict(family="eye", weight=1, roughness=0.5, ior=1.376, iris=0.16, depth=0.45)
    files = {
        "relief-tile.glb": (relief_tile(), dict(visual=True)),
        "relief-tile-virtual.glb": (relief_tile_virtual(), dict(visual=True, textureEdge=1024, virtual=True)),
        "blend-tile.glb": (blend_tile(), dict(visual=True)),
        "brushed.glb": (brushed(), dict(visual=True)),
        "brushed-coarse.glb": (brushed(8, 16), dict(visual=True)),
        "tilted-u.glb": (tilted(0.35, 0), dict(visual=True)),
        "tilted-v.glb": (tilted(0, 0.35), dict(visual=True)),
        "skin-tile.glb": (skin_tile(), dict(visual=True)),
        "wrinkle-tile.glb": (wrinkle_tile(), dict(visual=True)),
        "eye.glb": (eye(), dict(visual=True, materials=dict(eye=dict(shading=eye_shading)))),
    }
    entries = []
    for name, (data, settings) in files.items():
        (shading / name).write_bytes(data)
        entries.append(dict(id=Path(name).stem, file=name, settings=settings, **NOTICE))
    (shading / "assets.json").write_text(json.dumps(entries, indent=2) + "\n")

    depth = HERE / "lighting-depth.assets"
    depth.mkdir(exist_ok=True)
    (depth / "decal-sign.zip").write_bytes(decal_sign())
    (depth / "decal-glow.png").write_bytes(decal_glow())
    entries = [dict(id="decal-sign", file="decal-sign.zip", settings=dict(kind="surface"), **NOTICE),
               dict(id="decal-glow", file="decal-glow.png", settings=dict(kind="surface"), **NOTICE)]
    (depth / "assets.json").write_text(json.dumps(entries, indent=2) + "\n")

    frames = HERE / "normal-frames.assets"
    frames.mkdir(exist_ok=True)
    (frames / "tilt.zip").write_bytes(tilt_surface())
    # Read a quarter turned, as terrain's variation is laid, the second
    # leans the same way across the ground as the first.
    (frames / "tilt-turned.zip").write_bytes(tilt_surface(-0.15, 0.3))
    entries = [dict(id="tilt", file="tilt.zip", settings=dict(kind="surface", slot=2), **NOTICE),
               dict(id="tilt-turned", file="tilt-turned.zip", settings=dict(kind="surface", slot=12), **NOTICE)]
    (frames / "assets.json").write_text(json.dumps(entries, indent=2) + "\n")

    highland = HERE / "highland.assets"
    highland.mkdir(exist_ok=True)
    entries = []
    for seed, (name, low, high, bump, rough) in enumerate([
            ("grass", (48, 66, 26), (104, 128, 56), 5, 225), ("rock", (74, 70, 66), (150, 143, 134), 9, 205),
            ("sand", (150, 126, 88), (196, 172, 128), 3, 235), ("snow", (206, 214, 226), (246, 249, 252), 2, 150)]):
        (highland / f"{name}.zip").write_bytes(ground_surface(seed, low, high, bump, rough))
        entries.append(dict(id=name, file=f"{name}.zip", settings=dict(kind="surface"), **NOTICE))
    (highland / "blades.zip").write_bytes(blades())
    entries.append(dict(id="blades", file="blades.zip", settings=dict(kind="surface"), **NOTICE))
    (highland / "assets.json").write_text(json.dumps(entries, indent=2) + "\n", newline="\n")


if __name__ == "__main__":
    main()
