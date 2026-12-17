"""VFX presentation for the public PsychoEngine GPU ABI 1."""

SLOTS = 2048
EMITTERS = 16
BIN_COUNT = 64
COUNTERS = (
    "tick", "frame", "live", "candidates", "centersInFrame", "centerDepthPassed",
    "alphaSprites", "additiveSprites", "zeroOpacity", "zeroSize", "outsideView",
    "subpixel", "estimatedQuadPixels", "sizeClamped", "softSprites", "unsupported",
)
EMITTER_COUNTERS = ("live", "candidates", "centerDepthPassed", "estimatedQuadPixels")


RENDER_COUNTERS = (
    "mesh", "coarseMesh", "ribbonNodes", "segments", "breaks", "decal", "light",
    "distortion", "selectedLights", "suppressedLights", "linksRejected", "flame",
    "leaf", "mist", "water", "missingAtlas",
)


def grants():
    """Only GPU grants. The guest declares channel.write separately."""
    return ["gpu.frame", "gpu.storage", "gpu.channels", "gpu.compute",
            "gpu.particles", "gpu.scene", "gpu.render"]


def decal_shader(root):
    # Keep the standalone shader independent of project products. This
    # variant is shared by the real draw and both diagnostic attachments.
    src = (root / "sheets.wgsl").read_text()
    flags = "result.flags = flags;"
    insert = "fn decal(f:Vertex) -> OESurface {"
    if src.count(flags) != 1 or src.count(insert) != 1:
        raise ValueError("Missing unique decal shader hooks")
    src = src.replace(flags, "result.flags = projectionFlags(flags,layer);")
    src = src.replace(insert, insert + """
    if (!receivesDecal(f.flags,vec2i(f.pos.xy))) {
        // Retain the submitted sample and report zero positive weight.
        var rejected:OESurface;
        return rejected;
    }""")
    return (root / "decal.wgsli").read_text() + "\n" + src


def build(layout, *, geometry=None, atlas=None, committed_rows=False, project_inputs=False):
    """Build the package GPU graph. Files are relative to the plugin root."""
    if not isinstance(layout, dict) or set(layout) != {"slots"}:
        raise ValueError("render layout requires exactly 'slots'")
    slots = layout["slots"]
    if type(slots) is not int or not 1 <= slots <= SLOTS:
        raise ValueError(f"render slots must be an integer in 1..{SLOTS}")

    def buffer(words, fmt="u32", **args):
        return dict(kind="buffer", format=fmt, bytes=words * 4, **args)

    from .assets import geometry_buffer, atlas_buffer
    shapes = geometry_buffer(geometry)
    tiles = atlas_buffer(atlas)
    if project_inputs:
        # Both LODs share a header and are padded to equal vertex counts.
        # vertexRows recovers the actually uploaded count before each draw.
        import base64, struct
        raw = base64.b64decode(shapes["resource"]["data"])
        n = shapes["vertices"]
        a = 16 + shapes["fine"] * 16
        payload = (raw[:16] + struct.pack("<4f",shapes["fine"],shapes["coarse"],n,0) +
                   raw[16:a].ljust(16*n,b"\0") + raw[a:].ljust(16*n,b"\0"))
        shapes["resource"].update(data=base64.b64encode(payload).decode(),
             bytes=32+32*768, product="geometry")
        tiles["resource"].update(bytes=32+4*512*512,product="sheet")
    count = len(RENDER_COUNTERS) + len(COUNTERS) + EMITTERS * len(EMITTER_COUNTERS)
    resources = {
        "source": buffer(16 * slots, "vec4f", channel="particles"),
        "extra": buffer(4 * slots, "vec4f", channel="extras"),
        "veils": buffer(16 * EMITTERS * 24, "vec4f", channel="veils"),
        "pose": buffer(4 * slots, "vec4f"),
        "particles": dict(kind="particles", capacity=slots),
        "projected": buffer(4 * slots, "vec4f"),
        "counters": buffer(count, "atomic"),
        "bins": buffer(2 * BIN_COUNT, "atomic"),
        "bits": buffer(2 * BIN_COUNT * BIN_COUNT, "atomic"),
        "ordered": buffer(2 * slots),
        "trails": buffer(SLOTS // 32 * 16, "atomic"),
        "links": buffer(2 * slots, "vec2u"),
        "lengths": buffer(2 * slots, "vec2u"),
        "scratch": buffer(2 * slots, "vec2u"),
        "forms": shapes["resource"],
        "atlas": tiles["resource"],
    }

    passes = []
    chunk = (slots + BIN_COUNT - 1) // BIN_COUNT

    def use(resource, name, write=False):
        return dict(resource=resource, name=name, access="readWrite" if write else "read")

    def kernel(name, groups, *bindings, stage="compute"):
        passes.append(dict(id=name, shader=name, stage=stage, bindings=list(bindings),
                           groups=[groups, 1, 1], workgroup=[BIN_COUNT, 1, 1],
                           params=[slots, EMITTERS, 0, 0]))

    bins = use("bins", "populations", True)
    bits = use("bits", "members", True)
    counters = use("counters", "stats", True)
    order = use("ordered", "indices", True)
    dots = use("particles", "dots")
    scene = use("@scene", "background")
    kernel("publish", chunk, use("source", "rows"), use("particles", "dots", True), use("atlas", "tiles"),
           stage="particle")
    if project_inputs:
        # Eight control words and 24 eight-word instructions per emitter.
        resources["looks"] = buffer(200 * EMITTERS + 4*208, product="presentation", data="AAAAAA==")
        resources["fields"] = buffer(4*16*66*4, "vec4f")
        resources["controls"] = buffer(17 * 16 * 4, "vec4f", channel="display")
        resources["endpoints"] = buffer(4 * slots, "vec4f")
        resources["sight"] = buffer(slots, channel="sight")
        # One marker word and up to eight exact positive IDs per emitter.
        # Omitted products use WebGPU's zero-initialized buffer.
        resources["surfaces"] = buffer(9 * EMITTERS, "vec4u", product="surfaces")
        passes[-1]["shader"] = "display"
        passes[-1]["bindings"].extend([use("looks","code"), use("controls","controls"),
                                       use("extra","prior"), use("endpoints","previousDisplay",True),
                                       use("fields","fieldTiles")])
        # Use the same, versioned interpreter for both kernels. Only these
        # package-owned sources enter the manifest. Authoring supplies data.
        from pathlib import Path
        root = Path(__file__).parent
        prefix, _ = (root / "display.wgsl").read_text().split("// Per-particle display")
        kernel("generate", 4*16, use("looks","code"), use("controls","controls"),
               use("fields","fieldTiles",True), stage="update")
        generate = passes.pop()
        del generate["shader"]
        generate["source"] = prefix + (root / "grid.wgsli").read_text()
        passes.insert(0, generate)
    trails = use("trails", "chainBits", True)
    pose = use("pose", "posed")
    footprints = use("projected", "footprints")
    indices = use("ordered", "indices")
    links = use("links", "neighbors")
    normals = use("@normals", "shade")
    kernel("reset", BIN_COUNT * 2, bins, bits, counters, order, trails)
    kernel("classify", chunk, dots, use("endpoints" if project_inputs else "extra", "prior"), use("pose", "posed", True),
           use("projected", "footprints", True), counters, bins, bits, scene, trails)
    passes[-1]["params"][2] = tiles["frames"]
    kernel("rank", BIN_COUNT * 2, bins, bits, order, counters)
    kernel("link", chunk, dots, pose, trails, counters,
           use("links", "neighbors", True), use("lengths", "steps", True))
    # Four pointer jumps of radix eight span 4096 predecessors.
    for step in range(4):
        src, dst = ("lengths", "scratch") if step % 2 == 0 else ("scratch", "lengths")
        kernel("prefix" + str(step), chunk, use(src, "spans"), use(dst, "sums", True))
        passes[-1]["shader"] = "accumulate"

    def draw(name, bindings, vertices=6, instances=slots, depth="test", blend="alpha",
             shader=None, extra=(0, 0)):
        passes.append(dict(id=name, shader=shader or name, stage="draw", bindings=bindings,
                           vertices=vertices, instances=instances, depth=depth, blend=blend,
                           params=[slots, EMITTERS, *extra]))
        if name in ("mesh","veil","sprite","glow") or shader in ("sheets","receiver"):
            passes[-1]["lighting"]=dict(version=1,directional=True,local=True)
        if committed_rows:
            passes[-1]["instanceRows"] = (dict(resource="veils", stride=96) if name=="veil"
                else dict(resource="source", stride=64, layers=3 if name=="sprite" else 1))
    # Lights consume opaque color and normals before plugin geometry.
    draw("light", [indices, dots, pose, footprints, scene, normals],
         instances=min(16, slots), depth="none", blend="add")
    draw("mesh", [indices, dots, pose, footprints, use("forms", "geometry")],
         vertices=768 if project_inputs else shapes["vertices"], depth="write", blend="replace",
         extra=(0,0) if project_inputs else (shapes["fine"], shapes["coarse"]))
    if project_inputs:passes[-1]["vertexRows"]=dict(resource="forms",stride=32,offset=32)
    water = use("veils", "lines")
    draw("veil", [water, scene], vertices=12 * 16 * 6, instances=16 * EMITTERS)
    sprite_bindings = [indices, dots, pose, footprints, scene, normals, use("atlas", "tiles"), water]
    # One immutable background for refraction, projected decals and soft alpha.
    # The second draw evaluates only additive sprites.
    meters = []
    def observe(name, shader, bindings, vertices, mode, layers=1):
        # Enabled only by the private observation cook. Reuse entry points
        # and authored shading. Additive zero leaves HDR and motion intact.
        if not project_inputs:
            return
        for suffix, depth in [("Hits","test"), ("Raw","none")]:
            draw(name+suffix, bindings, shader=shader, blend="add", vertices=vertices,
                 depth=depth, instances=slots*layers, extra=(mode,1))
            passes[-1]["instanceRows"] = dict(resource="sight",stride=4,layers=layers)
            meters.append(passes.pop())

    for name, mode, layers in [("sprite",0,3), ("glow",64,1)]:
        shader, bindings = "sheets", sprite_bindings
        if project_inputs and name == "sprite":
            shader = "receiver"
            bindings = [*bindings, use("surfaces","filterTable"), use("@materialIds","receiverIds")]
        observe(name,shader,[use("sight","indices"),*bindings[1:]],6,mode,layers)
        draw(name, bindings, shader=shader, blend="add" if mode else "alpha",
             instances=slots*layers, extra=(mode,0))
    for blend, mode in [("alpha", 0), ("add", 64)]:
        name = "trail" if not mode else "radiant"
        bindings = [dots, pose, links, use("lengths","spans")]
        observe(name,"trail",[*bindings,use("sight","sampleSlots")],18,mode)
        draw(name,[*bindings,use("ordered","sampleSlots")],
             shader="trail",vertices=18,blend=blend,extra=(mode,0))
    # Meters come last. None of the translucent draws write radial or Z depth.
    passes.extend(meters)

    sizes = [64 * slots if r["kind"] == "particles" else r["bytes"] for r in resources.values()]
    vertices = sum(p["vertices"] * p["instances"] for p in passes if p["stage"] == "draw")
    budget = dict(bytes=400 + 1200 + sum(sizes), vertices=vertices,
                  invocations=BIN_COUNT * sum(p["groups"][0] for p in passes if "groups" in p))
    files = {p["shader"]: "render/" + p["shader"] + ".wgsl" for p in passes if "shader" in p}
    graph = dict(abi=1, budget=budget, resources=resources, passes=passes, shaderFiles=files)
    if project_inputs:
        del files["receiver"]
        graph["shaders"] = {"receiver": decal_shader(root)}
        # The full graph remains the admission ceiling. A project with no
        # policy product can use sheets for the draw and both coverage meters.
        # Retain the table for explicit readback even when these bindings go.
        graph["productVariant"] = dict(version=1, product="surfaces", absent={
            p["id"]: dict(shader="sheets", omitBindings=["filterTable", "receiverIds"])
            for p in passes if p.get("shader") == "receiver"
        })
    return graph
