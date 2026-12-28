"""The smoke and fire studio over the real program: fluid.build, fluid.inspect,
fluid.bake and fluid.export.

A small fire is built, looked at in every channel, asked for its numbers,
changed by a parameter and by a mistake, and run in too little memory. A long
one becomes a job and is stopped. One that loops is baked twice, and exported in
a game that must hold nothing of the studio. The lamp of a small explosion has to
follow it in a running game.

Needs scripts/native.sh and the engine. Takes a minute or two. Look at the
pictures too, `--out` keeps them.
"""
import argparse
import base64
import gzip
import json
import os
from pathlib import Path
import shutil
import struct
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, await_build, root, workplace  # noqa: E402
from output_switch import png as read_png  # noqa: E402

FIRE = """const p = params({ fuel: 0.6 })
fluid({ cell: 0.04, seconds: 1 })
ground()
source("fire", sphere(0.2).at(0, 0.2, 0), { fuel: p.fuel, heat: 1300, smoke: 0.2 })
"""
# A box 60 cm wide with walls of 1 cm, and a window towards -Z.
HUT = """
pub fn model() needs { Recipe } {
    let board = material("board", .Plain, color: "#8a6a45")
    let w = 0.6
    let open = WINDOW
    let shell = box(w, w, w).center_at([0.0, w / 2.0, 0.0]).cut(box(w - 0.02, w - 0.02, w - 0.02).center_at([0.0, w / 2.0, 0.0]))
    let body = if open > 0.0 { shell.cut(box(open, open, 0.2).center_at([0.0, w * 0.55, -w / 2.0])) } else { shell }
    part("hut", body.paint(board))
}
"""
INSIDE = """
fluid({ cell: 0.03, seconds: 1 })
collider("hut", model("hut"))
source("smoke", sphere(0.1).at(0, 0.2, 0), { smoke: 1, heat: 300 })
"""
SWEPT = """
fluid({ cell: 0.05, seconds: 1 })
collider("gate", model("gate", { OPTIONS }))
source("smoke", box(1.4, 0.4, 0.4).at(0, 0.5, 0), { smoke: 1, heat: 0, stop: 0.05 })
"""


def gate():
    """A post, and a slab that a clip named `open` carries by it in a second."""
    corners = [(x, y, z) for x in (-.15, .15) for y in (0, .8) for z in (-.15, .15)]
    faces = [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)]
    order = [f[k] for f in faces for k in (0, 1, 2, 0, 2, 3)]
    parts = [struct.pack("<24f", *(x for p in corners for x in p)), struct.pack("<36H", *order),
             struct.pack("<2f", 0, 1), struct.pack("<6f", -.6, 0, 0, .3, 0, 0)]
    views, at = [], 0
    for part in parts:
        views.append(dict(buffer=0, byteOffset=at, byteLength=len(part)))
        at += len(part)
    data = b"".join(parts)
    return dict(
        asset=dict(version="2.0"), scene=0, scenes=[dict(nodes=[0, 1])],
        nodes=[dict(name="post", mesh=0, translation=[.6, 0, 0]), dict(name="slab", mesh=0, translation=[-.6, 0, 0])],
        meshes=[dict(primitives=[dict(attributes=dict(POSITION=0), indices=1)])],
        accessors=[dict(bufferView=0, componentType=5126, count=8, type="VEC3", min=[-.15, 0, -.15], max=[.15, .8, .15]),
                   dict(bufferView=1, componentType=5123, count=36, type="SCALAR"),
                   dict(bufferView=2, componentType=5126, count=2, type="SCALAR", min=[0], max=[1]),
                   dict(bufferView=3, componentType=5126, count=2, type="VEC3")],
        animations=[dict(name="open", samplers=[dict(input=2, output=3)],
                         channels=[dict(sampler=0, target=dict(node=1, path="translation"))])],
        bufferViews=views,
        buffers=[dict(byteLength=len(data), uri="data:application/octet-stream;base64," + base64.b64encode(data).decode())])


LONG = """fluid({ cell: 0.02, seconds: 20 })
source("smoke", sphere(0.3), { smoke: 1, heat: 300 })
"""
ROUND = """fluid({ cell: 0.04, seconds: 1, warm: 1 })
ground()
source("fire", sphere(0.15).at(0, 0.15, 0), { fuel: 0.6, heat: 1300, smoke: 0.3 })
repeat({ seconds: 1, blend: 0.4 })
detail({ size: 0.2 })
"""
SKIN = FIRE.replace("fuel: 0.6 }", "fuel: 0.6, deep: 0.5 }") + "detail({ size: 0.2, depth: p.deep })\n"
POP = """fluid({ cell: 0.05, seconds: 0.8 })
ground()
burst("pop", sphere(0.2).at(0, 0.25, 0), { fuel: 3, heat: 1500, smoke: 0.2, spread: 2 })
burning({ rate: 5, expand: 2 })
"""
# A game that sets the effect off at tick 30 and again at tick 120.
SET_OFF = """@deterministic
pub fn step(_state: str, input: str) -> Result<str, str> {
    let ci = std.json.Cursor.new(input)
    let t = ci.i64_or("tick", 0)
    if (t >= 30 && t < 100) || t >= 120 {
        return .Ok("{\\"actors\\":{\\"pop\\":{\\"emitter\\":{\\"rate\\":0.0001}}}}")
    }
    return .Ok("{\\"actors\\":{\\"pop\\":{\\"emitter\\":{\\"rate\\":0}}}}")
}
"""
# Words that only the simulator, its commands and its recipes have. The first two
# are in the authoring player, so the search would find it.
STUDIO = [b"the second simulation came out", b"the memory is full before the first picture", b"fluid.build", b"fluid.bake", b"fluid-studio", b"fluid_studio", b"warm: 1"]
CHANNELS = ["beauty", "density", "temperature", "fuel", "velocity", "vorticity", "slice", "gas"]


def spread(path):
    """How far the darkest and the brightest pixel of a picture are apart."""
    pixels = b"".join(read_png(Path(path))[-1])
    return max(pixels) - min(pixels)


def opened(path):
    """What a file of a game holds, unpacked if it is packed."""
    data = path.read_bytes()
    return gzip.decompress(data) if path.suffix == ".gz" else data


def without_studio(game):
    """An exported game holds the effect and nothing that made it."""
    files = [f for f in game.rglob("*") if f.is_file()]
    found = {str(f.relative_to(game)): word for f in files for word in STUDIO if word in opened(f)}
    assert not found, found
    player = os.environ.get("PSYCHOENGINE_PLAYER_BIN")
    assert not player or all(word in Path(player).read_bytes() for word in STUDIO[:2]), "the search looks for words that nobody uses"
    print("a game with the effect", len(files), "files", sum(f.stat().st_size for f in files), "bytes, nothing of the studio in them")


def pictures(path, sheet):
    """The frames of an exported film, each as the bytes of its pixels."""
    width, height, n, rows = read_png(Path(path))
    w, h, columns = width // sheet["columns"], height // sheet["rows"], sheet["columns"]
    return [b"".join(rows[i // columns * h + y][i % columns * w * n:(i % columns + 1) * w * n] for y in range(h)) for i in range(sheet["frames"])]


def apart(a, b):
    """Mean difference in steps of 255. Transparent pixels count by their alpha."""
    total = 0
    for i in range(0, len(a), 4):
        for k in (0, 1, 2):
            total += abs(a[i + k] * a[i + 3] - b[i + k] * b[i + 3])
    return total / 255 / (len(a) / 4 * 3)


def refused(call, code):
    try:
        call()
    except Exception as error:
        assert code in str(error), error
        return str(error)
    raise AssertionError(f"{code} was accepted")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "fluid-studio-") as out:
        c = Client(args.engine, out / "state")
        folder = out / "project"
        c("project.create", template="blank", id="fluids", path=str(folder), requestKey="project")
        c.session = c("session.open", project=str(folder), branch="main", requestKey="open")["session"]

        def head():
            return c("session.attach")["revision"]

        def whole(answer):
            # On a busy computer a bake can take longer than one wait.
            until = time.monotonic() + 1000
            while "job" in answer and time.monotonic() < until:
                state = c("job.wait", job=answer["job"], timeoutMs=250000)
                if state["state"] not in ("queued", "running"):
                    assert state["state"] == "succeeded", state
                    return state["result"]
            assert "job" not in answer, answer
            return answer

        first = whole(c("fluid.build", base=head(), id="fire", source=FIRE, requestKey="fire"))
        assert first["revision"] == head(), "a worker must return a revision from the project history"
        print("built", {k: first[k] for k in ("digest", "bricks", "divergence", "hottest", "took", "card")})
        assert first["hottest"] > 1000 and first["divergence"]["share"] < .05 and len(first["previews"]) == 2, first
        assert all(spread(p) > 60 for p in first["previews"])

        began = time.time()
        every = whole(c("fluid.inspect", id="fire", channels=CHANNELS, moments=[1]))
        print(f"every channel in {time.time() - began:.1f} s", every["previews"])
        assert every["digest"] == first["digest"] and spread(every["previews"][0]) > 60

        rows = whole(c("fluid.inspect", id="fire", what="numbers", limit=100))["rows"]
        assert len(rows) == 25 and rows[-1]["visible"][1][1] > rows[4]["visible"][1][1], rows[-1]

        more = whole(c("fluid.build", base=head(), id="fire", params=dict(fuel=1.2), channels=["temperature"], requestKey="more"))
        assert more["digest"] != first["digest"]
        old = whole(c("fluid.inspect", id="fire", revision=first["revision"], channels=["temperature"]))
        assert old["revision"] == first["revision"] and old["digest"] == first["digest"], "an old revision shows its own fire"
        assert c("fluid.inspect", id="fire", what="recipe")["params"] == dict(fuel=1.2)

        # Bumps finer than a cell. How deep they are is a matter of drawing.
        skin = whole(c("fluid.build", base=head(), id="skin", source=SKIN, requestKey="skin"))
        runs = {p.name for p in (folder / ".engine/fluid").iterdir()}
        deep = whole(c("fluid.build", base=head(), id="skin", params=dict(deep=1.5), requestKey="deep"))
        assert deep["digest"] == skin["digest"] and runs == {p.name for p in (folder / ".engine/fluid").iterdir()}, "deeper creases need no new simulation"
        looks = [Path(p["previews"][0]).read_bytes() for p in (first, skin, deep)]
        assert len(set(looks)) == 3, "the bumps cannot be seen"

        # A film that plays once may give its start more pictures.
        print(refused(lambda: c("fluid.bake", base=head(), id="fire", ease=.5, requestKey="slow"), "bad_ease"))
        once = whole(c("fluid.bake", base=head(), id="fire", ease=2, size=512, frames=16, waitMs=250000, requestKey="once"))
        print("eased", once["sheet"], once["emitter"]["simulation"]["lifetime"], once["notices"])
        assert once["emitter"]["simulation"]["sheet"]["ease"] == 2 and once["sheet"]["seconds"] > 1 and spread(once["previews"][0]) > 60, once

        # A small export still keeps the full 2048-pixel, six-channel HDR
        # source. A new name, placement or light never redraws these frames.
        def kept():
            stamps = {}
            for path in (folder / ".engine/fluid").glob("*/*.film"):
                with path.open("rb") as f:
                    film, ground = json.loads(f.readline())
                    size = path.stat().st_size - f.tell()
                count = len(film["frames"])
                assert count == len(ground["moments"])
                assert size == count * (2048 // film["columns"]) * (2048 // film["rows"]) * 12
                stamps[path] = path.stat().st_mtime_ns
            return stamps

        one = kept()
        assert len(one) == 1
        # A fire that loops becomes an effect for a game.
        loop = whole(c("fluid.build", base=head(), id="round", source=ROUND, requestKey="round"))
        assert loop["seam"]["difference"] < loop["seam"]["betweenFrames"], loop["seam"]
        bake = dict(id="round", size=512, frames=16, waitMs=250000)
        film = whole(c("fluid.bake", base=head(), entity="camp", position=[1, 0, 2], requestKey="bake", **bake))
        print("baked", {k: film[k] for k in ("bytes", "size", "sheet", "sharpFrom", "place", "light")})
        sheet, emitter = film["sheet"], film["emitter"]["simulation"]["sheet"]
        assert (sheet["edge"], sheet["frames"], sheet["loop"], emitter["loop"], emitter["gas"]) == (512, 16, True, True, True), film
        assert abs(sheet["seconds"] - 1) < 1e-3 and film["bytes"] < 1 << 20 and emitter["fire"] > 0, film
        assert film["light"]["Light"]["lumens"] > 0 and spread(film["previews"][0]) > 60
        camp = c("scene.query", component="Emitter", fields=["components"])["rows"][0]["components"]
        assert camp["Emitter"]["simulation"]["sheet"]["surface"] == "round-film", camp

        # Whoever has put a lamp there gets no second one.
        saved = kept()
        assert len(saved) == len(one) + 1

        def entities():
            return {e["id"] for e in c("scene.query", component="Light", limit=100)["rows"]}

        assert film["light"]["entity"] == "camp-light" and entities() == {"camp-light"}
        by_hand = [5 + film["light"]["place"][0], film["light"]["place"][1], 2 + film["light"]["place"][2]]
        c("scene.patch", base=head(), requestKey="hand", ops=[
            dict(op="create", id="hand", components=dict(Transform=dict(translation=by_hand), Light=film["light"]["Light"]))])
        for light in (True, False):
            more = {**bake, "as": "hearth"}
            hearth = whole(c("fluid.bake", base=head(), entity="hearth", position=[5, 0, 2], light=light, requestKey=f"hearth-{light}", **more))
            assert entities() == {"camp-light", "hand"} and "entity" not in hearth["light"], hearth["light"]
            assert (hearth["light"].get("stands") == "hand") == light == any("`hand`" in n for n in hearth["notices"]), hearth
        print("a lamp by hand", next(n for n in whole(c("fluid.bake", base=head(), entity="hearth", requestKey="hearth-3", **more))["notices"] if "`hand`" in n))

        assert kept() == saved, "changing the name or placement redrew the fire"

        def exported(asset, name):
            files = c("fluid.export", asset=asset, path=f"dist/{name}.png", requestKey=f"export-{name}")["files"]
            return [folder / f["path"] for f in files]

        png, about, *_ = exported("round-film", "round")
        assert json.loads(about.read_text())["sheet"] == sheet
        assert json.loads(about.read_text())["author"] == "this project"
        assert json.loads(about.read_text())["license"] == "MIT"
        frames = pictures(png, sheet)
        steps = [apart(a, b) for a, b in zip(frames, frames[1:])]
        seam = apart(frames[-1], frames[0])
        print(f"steps between pictures {min(steps):.2f} to {max(steps):.2f}, from the last to the first {seam:.2f}")
        assert 0 < seam <= max(steps), "the loop jumps"

        # Another look is another film of the same run, and its lamp follows it.
        runs = {p.name for p in (folder / ".engine/fluid").iterdir()}
        whole(c("fluid.build", base=head(), id="glowing", source=ROUND + "\nlook({ glow: 3 })", channels=[], views=[], requestKey="glowing"))
        glowing = whole(c("fluid.bake", base=head(), requestKey="bake-glowing", background=True, **{**bake, "id": "glowing"}))
        more = [glowing["light"]["Light"]["lumens"] / film["light"]["Light"]["lumens"], glowing["emitter"]["simulation"]["sheet"]["fire"] / emitter["fire"]]
        print("three times the glow", more)
        assert all(abs(m - 3) < 0.1 for m in more), more
        assert runs == {p.name for p in (folder / ".engine/fluid").iterdir()}, "another look needs no new simulation"

        assert len(kept()) == len(saved) + 1, "a new look needs a new film"

        # One that burns once has a lamp that follows it.
        whole(c("fluid.build", base=head(), id="pop", source=POP, channels=[], views=[], requestKey="pop"))
        before = head()
        for key in ("author", "license"):
            refused(lambda: c("fluid.bake", base=before, id="pop", requestKey="bad-" + key,
                              **{key: "  "}), key + " must be nonblank text")
            assert before == head()
        pop = whole(c("fluid.bake", base=head(), id="pop", entity="pop", size=512, frames=16,
                      author="冬 Studio", license="CC BY 4.0", requestKey="bake-pop", waitMs=250000))
        asset = json.loads((folder / "assets" / "pop-film.asset.json").read_text())
        assert asset["author"] == "冬 Studio" and asset["license"] == "CC BY 4.0"
        provenance = asset["settings"]["provenance"]
        assert provenance["seller"] == "冬 Studio" and provenance["license"] == "CC BY 4.0"
        # Gas this fast shows twice between two pictures, so the film says where it goes.
        moves, blend = pop["emitter"]["simulation"]["sheet"].get("motion", 0), pop["blending"]
        print("between two pictures", blend, moves)
        assert blend["motion"] and moves > 0 and blend["moved"] < blend["faded"] * .8, blend
        files = exported("pop-film", "pop")
        assert [f.name for f in files] == ["pop.png", "pop.json", "pop-motion.png", "pop-fire.png"], files
        assert json.loads(files[1].read_text())["author"] == "冬 Studio"
        assert json.loads(files[1].read_text())["license"] == "CC BY 4.0"
        whole(c("fluid.bake", base=head(), id="pop", entity="pop", size=512, frames=16,
                requestKey="recredit-pop", waitMs=250000, license="LicenseRef-Studio-Only"))
        again_meta = json.loads(exported("pop-film", "pop-rebaked")[1].read_text())
        assert again_meta["author"] == "冬 Studio"
        assert again_meta["license"] == "LicenseRef-Studio-Only"
        assert json.loads(files[1].read_text())["motion"]["reach"] == moves
        assert json.loads(files[1].read_text())["fire"]["full"] > 0 and spread(files[3]) > 40
        assert pop["emitter"]["simulation"]["sheet"]["fireMap"]
        light = pop["light"]
        keys, peak = light["keys"], light["Light"]["lumens"]
        print("a lamp", {k: light[k] for k in ("entity", "place")}, [(k["at"], k["lumens"]) for k in keys])
        assert light["entity"] == "pop-light" and peak > 0 and max(k["lumens"] for k in keys) == peak and keys[-1]["lumens"] == 0, light

        def lamp(ticks, key):
            """How bright the lamp is in a running game, tick by tick."""
            run, out = c("run.start", revision=head(), seat=0, requestKey=key)["run"], {}
            for now, then in zip([0, *ticks], ticks):
                c("run.step", run=run, expectedTick=now, ticks=then - now, requestKey=f"{key}-{then}")
                out[then] = c("play.actors", run=run, id="pop-light", fields=["light"])["rows"][0]["light"]["lumens"]
            return out

        def planned(seconds):
            after = next((i for i, k in enumerate(keys) if k["at"] > seconds), None)
            if after is None:
                return 0
            a, b = keys[max(0, after - 1)], keys[after]
            return a["lumens"] + (b["lumens"] - a["lumens"]) * max(0, seconds - a["at"]) / (b["at"] - a["at"])

        seen = lamp([1, 4, 8, 15, 30, 70], "once")
        off = {t: abs(v - planned((t - 1) / 60)) / peak for t, v in seen.items()}
        print("lumens", seen)
        assert all(x < .01 for x in off.values()) and max(seen.values()) > peak * .3 and seen[70] == 0, off
        c("scene.patch", base=head(), requestKey="set-off", ops=[
            dict(op="component.set", entity="pop", component="Emitter", value={**pop["emitter"], "rate": 0}),
            dict(op="script.set", id="game", source=SET_OFF)])
        late = lamp([10, 29, 38, 100, 119, 128], "late")
        print("set off by the game", late)
        assert late[10] == late[29] == late[100] == late[119] == 0 and late[38] > peak * .1 and abs(late[128] - late[38]) < peak * .01, late

        # Smoke leaves a hut by its window, and follows the model when it changes.
        def hut(window, key):
            val = window if "." in window else f"{window}.0"
            return c("model.build", base=head(), id="hut", source=HUT.replace("WINDOW", val), views=[], requestKey=key)

        inside = dict(id="hut-smoke", source=INSIDE, channels=["beauty"], views=["front"], moments=[1], waitMs=250000)
        print(refused(lambda: c("fluid.build", base=head(), requestKey="no-hut", **inside), "unknown_model"))
        hut("0", "shut")
        refused(lambda: c("fluid.build", base=head(), requestKey="hat", **{**inside, "source": INSIDE.replace("model(\"hut\")", "model(\"hat\")")}), "hut")
        shut = whole(c("fluid.build", base=head(), requestKey="shut-smoke", **inside))
        assert any("thinner" in n or "one cell thick" in n for n in shut["notices"]), shut["notices"]
        assert all(abs(x) <= .62 for x in shut["size"]), f"smoke got out of a closed hut: {shut['size']}"
        hut("0.35", "open")
        out = whole(c("fluid.inspect", revision=head(), requestKey="open-smoke", **{k: v for k, v in inside.items() if k != "source"}))
        assert out["digest"] != shut["digest"], out
        same = whole(c("fluid.build", base=head(), requestKey="same-smoke", **inside))
        assert same["digest"] == out["digest"], "another simulation the second time"
        blown = whole(c("fluid.build", base=head(), requestKey="blown", **{
            **inside, "source": INSIDE.replace("heat: 300", "heat: 300, pressure: 40")}))
        print("a hut shut and open", shut["size"], blown["size"], shut["notices"])
        assert blown["size"][2] > .8, blown
        # What the hut hides stays out of the film, which stands before the hut
        # and has its light where the sun of the game is.
        puff = whole(c("fluid.bake", base=head(), id="hut-smoke", size=512, frames=8, hide=True, requestKey="puff"))
        sheet = puff["emitter"]["simulation"]["sheet"]
        print("a film of what comes out of the window", puff["place"], sheet)
        assert sheet["oneSided"] and sheet["sunRight"] and sheet["soft"] < .1 and puff["place"][2] < -.32, puff

        # An imported model with two parts, one of which a clip moves.
        path = folder / "assets/gate.gltf"
        path.parent.mkdir(exist_ok=True)
        path.write_text(json.dumps(gate()))
        whole(c("asset.import", id="gate", path="assets/gate.gltf", author="Test", license="Original generated geometry",
                distribute=False, settings=dict(visual=True), base=head(), requestKey="gate"))

        def swept(options, key):
            source = SWEPT.replace("OPTIONS", options)
            return c("fluid.build", base=head(), id="swept", source=source, channels=["beauty"], views=["front"],
                     moments=[1], waitMs=250000, requestKey=key)

        print(refused(lambda: swept('clip: "shut"', "clip"), "open"), refused(lambda: swept('parts: ["door"]', "part"), "slab"))
        ways = [whole(swept(options, f"swept-{i}")) for i, options in enumerate(['', 'clip: "open"', 'clip: "open", parts: ["post"]', 'parts: ["post"]'])]
        still, moving, *post = [w["digest"] for w in ways]
        assert still != moving and still not in post, "the clip or the parts change nothing"
        assert moving not in post

        shutil.rmtree(folder / ".engine/fluid")
        again = whole(c("fluid.bake", base=head(), requestKey="again", **{**bake, "as": "again"}))
        assert exported("again", "again")[0].read_bytes() == png.read_bytes() and again["bytes"] == film["bytes"], "another film the second time"
        whole(c("fluid.bake", base=head(), id="pop", size=512, frames=16, requestKey="pop-again", waitMs=250000, **{"as": "pop-again"}))
        assert [f.read_bytes() for f in exported("pop-again", "pop-again")[::2]] == [f.read_bytes() for f in files[::2]], "another motion the second time"
        print(refused(lambda: c("fluid.export", asset="nothing", path="dist/no.png", requestKey="no"), "unknown_film"))

        built = await_build(c, c("build.create", revision=head(), requestKey="game"), 1800)
        assert built["state"] == "succeeded", built
        game = Path(c("export.web", build=built["result"]["build"], path="dist/game", requestKey="web")["path"])
        without_studio(game)
        credits = next(game.rglob("credits.txt")).read_text()
        assert "冬 Studio" in credits and "LicenseRef-Studio-Only" in credits, credits

        before = head()
        print(refused(lambda: c("fluid.build", base=before, id="bad", source=FIRE.replace("fuel: p", "feul: p"), requestKey="bad"), "feul"))
        assert head() == before, "a mistake saves nothing"

        tight = LONG.replace("seconds: 20", "seconds: 3, memory: 128")
        full = whole(c("fluid.build", base=head(), id="tight", source=tight, requestKey="tight"))
        print("limited", full["limited"], full["notices"])
        assert full["limited"]["needsMiB"] > 128 and "memory" in full["notices"][0]

        long = c("fluid.build", base=head(), id="long", source=LONG, waitMs=3000, requestKey="long")
        assert long["state"] == "running", long
        end = time.time() + 120
        while not (now := c("job.wait", job=long["job"], timeoutMs=500)).get("progress") and time.time() < end:
            pass
        print("a job", now["progress"])
        c("job.cancel", job=long["job"], requestKey="stop")
        ended = c("job.wait", job=long["job"], timeoutMs=60000)
        assert ended["state"] == "cancelled", ended
    print("ok")


if __name__ == "__main__":
    main()
