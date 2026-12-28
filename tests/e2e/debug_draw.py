"""End-to-end check of debug draw and of the interface in captures, through public operations.

Needs the web player (scripts/wasm.sh web) and a WebGPU browser for render.capture.
"""
import argparse
import json
from pathlib import Path
import struct
import sys
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, await_build, root, workplace

# Every primitive kind, in saturated colours no part of the fixture scene uses.
SCRIPT = r"""@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let tick = ci.u64_or("tick", 0u64) catch { _ => 0u64 }
    .Ok("{\"state\":{\"n\":${tick}},\"debug\":{\"lines\":[{\"from\":[-2,1,0],\"to\":[2,1,0],\"color\":\"#ff00ff\",\"width\":6,\"xray\":true}],\"boxes\":[{\"center\":[0,1,0],\"size\":[1.5,1.5,1.5],\"rotation\":[0,0.3827,0,0.9239],\"color\":\"#00ffff\",\"width\":4,\"xray\":true}],\"spheres\":[{\"center\":[0,1,0],\"radius\":1.4,\"color\":[1,1,0],\"width\":3,\"xray\":true}],\"points\":[{\"at\":[0,2.9,0],\"size\":24,\"color\":\"#ff00ff\",\"xray\":true},{\"at\":[0,0.6,-9],\"size\":32,\"color\":\"#00ff00\"},{\"at\":[3,0.6,-9],\"size\":32,\"color\":\"#0000ff\",\"xray\":true},{\"at\":[-3,0.6,2],\"size\":32,\"color\":\"#0000ff\"}],\"labels\":[{\"at\":[0,3.2,0],\"text\":\"debug 42\",\"size\":4,\"color\":\"#ffffff\",\"xray\":true}],\"notes\":[{\"ignored\":true}]}}")
}
"""
# The bar fades in from the first tick on, so tick 12 shows it part of the way.
INTERFACE = dict(
    jsx="""function handle(){}
function view(u){
  const n=u.game.state.n
  return <screen><text id="tick">{"Tick "+n}</text><panel id="bar" class={n>0?"on":"off"}/></screen>
}""",
    css="""text{color:#ffffff;font-size:28px}
#bar{position:absolute;left:0;bottom:0;width:100%;height:60px;background:#ff8000;opacity:0;transition:opacity 400ms linear}
#bar.on{opacity:1}""")


def decode(path, channels=3):
    """Read an RGB or RGBA PNG into rows of pixel tuples, from 0 to 255 at any depth."""
    data = Path(path).read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", path
    at, parts, head = 8, [], None
    while at < len(data):
        size, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + size]
        if kind == b"IHDR":
            head = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            parts.append(body)
        at += size + 12
    width, height, depth, colour, _, _, interlace = head
    assert depth in (8, 16) and colour in (2, 6) and interlace == 0, head
    samples = 4 if colour == 6 else 3
    n = samples * depth // 8
    raw = zlib.decompress(b"".join(parts))
    stride = width * n
    rows, last = [], bytearray(stride)
    for y in range(height):
        kind = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - n] if i >= n else 0
            b, c = last[i], last[i - n] if i >= n else 0
            if kind == 1:
                line[i] = (line[i] + a) & 255
            elif kind == 2:
                line[i] = (line[i] + b) & 255
            elif kind == 3:
                line[i] = (line[i] + (a + b) // 2) & 255
            elif kind == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        values = line if depth == 8 else [v / 257 for v in struct.unpack(f">{stride // 2}H", line)]
        rows.append([tuple(values[x:x + channels]) for x in range(0, width * samples, samples)])
        last = line
    return rows


def count(rows, test):
    return sum(1 for row in rows for pixel in row if test(*pixel))


MAGENTA = lambda r, g, b: r > 230 and g < 40 and b > 230
CYAN = lambda r, g, b: r < 40 and g > 230 and b > 230
YELLOW = lambda r, g, b: r > 230 and g > 230 and b < 40
GREEN = lambda r, g, b: r < 40 and g > 230 and b < 40
BLUE = lambda r, g, b: r < 40 and g < 40 and b > 230
WHITE = lambda r, g, b: r > 250 and g > 250 and b > 250


def check(opt, out):
    client = Client(opt.engine.resolve(), out / "state")
    client.env.pop("ENGINE_SOCKET", None)

    fixture = out / "project"
    client("project.create", path=str(fixture), template="blank", requestKey="create")
    opened = client("session.open", project=str(fixture), requestKey="open")
    client.session = opened["session"]
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#48556a")),
        dict(op="game.set", field="play", value=dict(state=dict(n=0))),
        dict(op="script.set", id="game", source=SCRIPT),
        dict(op="ui.set", source=INTERFACE),
        dict(op="component.set", entity="camera", component="Transform", value=dict(translation=[0, 2, 9])),
        dict(op="component.set", entity="camera", component="Camera", value=dict(target=[0, 1.4, 0], fov=50)),
        # A wall between the camera's far point and the lens hides the one mark that is not x-ray.
        dict(op="create", id="wall", at=[0, 1.5, -4], components={
            "Visual": dict(kind="box", size=[8, 3, .3], color="#475975", roughness=.8)}),
    ]
    revision = client("scene.patch", base=opened["revision"], ops=ops, requestKey="scene")["revision"]
    job = await_build(client, client("build.create", revision=revision, requestKey="build"))
    assert job["state"] == "succeeded", job
    build = job["result"]["build"]

    shot = dict(build=build, tick=12, resolution=[640, 360], jitter=False)
    plain = client("render.capture", **shot, requestKey="plain")
    marked = client("render.capture", **shot, debugDraw=True, requestKey="marked")
    again = client("render.capture", **shot, requestKey="plain-again")
    (out / "captures.json").write_text(json.dumps(dict(plain=plain, marked=marked, again=again), indent=2))
    assert marked.get("debugDraw") is True and "debugDraw" not in plain and "debugDraw" not in again
    assert plain["digest"] == marked["digest"] == again["digest"], "debug draw changed the simulation"

    clean, drawn, after = (decode(c["previews"][0]) for c in (plain, marked, again))
    tally = lambda rows: dict(magenta=count(rows, MAGENTA), cyan=count(rows, CYAN), yellow=count(rows, YELLOW),
                              green=count(rows, GREEN), blue=count(rows, BLUE), white=count(rows, WHITE))
    before, with_marks, later = tally(clean), tally(drawn), tally(after)
    print("clean", before, "marked", with_marks, "clean again", later, flush=True)
    # Off by default, and off again after a request that asked for it.
    assert not any(before[k] for k in ("magenta", "cyan", "yellow", "green", "blue")), before
    assert not any(later[k] for k in ("magenta", "cyan", "yellow", "green", "blue")), later
    # Lines, the point, the box, the sphere and the label all reached the image.
    assert with_marks["magenta"] > 800, with_marks
    assert with_marks["cyan"] > 400 and with_marks["yellow"] > 400, with_marks
    assert with_marks["white"] > before["white"] + 100, (before, with_marks)
    # The green point sits behind the wall and is not x-ray, so the wall hides it.
    # Blue shows twice: once behind the same wall with x-ray, once in the open without.
    assert with_marks["green"] == 0, with_marks
    assert with_marks["blue"] > 200, with_marks
    left = count([row[:320] for row in drawn], BLUE)
    assert 50 < left < with_marks["blue"] - 50, (left, with_marks)

    # The interface: laid over the plain picture, its layer is the composite. Both
    # preview workers draw the same one, and the next plain picture has none.
    workers = dict.fromkeys(["browser", plain["backend"]])
    layers = {}
    for name in workers:
        both = {mode: client("render.capture", **shot, interface=mode, backend=name, requestKey=f"{mode}-{name}")
                for mode in ("layer", "composite")}
        assert all(c["backend"] == name and c["digest"] == plain["digest"] for c in both.values()), both
        layer = layers[name] = decode(both["layer"]["interfaceLayers"][0]["path"], 4)
        scene, composite = decode(both["layer"]["previews"][0]), decode(both["composite"]["previews"][0])
        most = max(abs(c * a / 255 + s * (1 - a / 255) - o) for line, under, over in zip(layer, scene, composite)
                   for (*colour, a), below, result in zip(line, under, over) for c, s, o in zip(colour, below, result))
        assert most <= 3, (name, most)
        fade = layer[-10][20]
        assert fade[0] > 250 and 60 < fade[3] < 200, (name, fade)
        assert count([row[:200] for row in layer[:60]], lambda r, g, b, a: a > 200) > 100, "the text is missing"
    gap = lambda one, two: max(abs(a - b) for row, other in zip(one, two) for p, q in zip(row, other) for a, b in zip(p, q))
    apart = gap(layers["browser"], layers[plain["backend"]])
    assert apart <= 1, ("the workers draw different interfaces", apart)
    after = client("render.capture", **shot, requestKey="plain-after-interface")
    # Two plain pictures differ by up to 3 steps here, an interface left behind by far more.
    assert gap(clean, decode(after["previews"][0])) <= 8, "a later plain picture changed"
    print("interface", list(workers), "most between them", apart, "fade", fade, flush=True)

    # Exports leave the pass off unless asked.
    off = client("export.web", build=build, path="dist/plain", requestKey="export-plain")
    on = client("export.web", build=build, path="dist/marked", debugDraw=True, requestKey="export-marked")
    assert "debugDraw" not in off and on["debugDraw"] is True and on["build"] == off["build"] == build
    manifests = {name: json.loads((fixture / "dist" / name / "manifest.json").read_text()) for name in ("plain", "marked")}
    assert "debugDraw" not in manifests["plain"] and manifests["marked"].pop("debugDraw") is True
    assert manifests["marked"] == manifests["plain"], "only the flag may differ"
    assert "manifest.debugDraw===true" in (fixture / "dist/marked" / ("app-" + build) / "runtime.mjs").read_text()
    client("session.close", requestKey="close")
    client.session = None
    for name in ("plain", "marked"):
        proof = client("verify", path=str(fixture / "dist" / name))
        assert proof["build"] == build, proof
    (out / "proof.json").write_text(json.dumps(dict(build=build, digest=plain["digest"], clean=before,
                                                    marked=with_marks, cleanAgain=later), indent=2))
    print("Debug draw check passed", out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    opt = parser.parse_args()
    with workplace(opt.out, "debug-draw-") as out:
        check(opt, out)


if __name__ == "__main__":
    main()
