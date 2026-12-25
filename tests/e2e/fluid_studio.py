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
import gzip
import json
import os
from pathlib import Path
import shutil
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
SET_OFF = "return {step(f){const t = f.tick; return {actors: {pop: {emitter: {rate: t >= 30 && t < 100 || t >= 120 ? 0.0001 : 0}}}}}}"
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
        assert old["digest"] == first["digest"], "an old revision shows its own fire"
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

        def exported(asset, name):
            files = c("fluid.export", asset=asset, path=f"dist/{name}.png", requestKey=f"export-{name}")["files"]
            return [folder / f["path"] for f in files]

        png, about, *_ = exported("round-film", "round")
        assert json.loads(about.read_text())["sheet"] == sheet
        frames = pictures(png, sheet)
        steps = [apart(a, b) for a, b in zip(frames, frames[1:])]
        seam = apart(frames[-1], frames[0])
        print(f"steps between pictures {min(steps):.2f} to {max(steps):.2f}, from the last to the first {seam:.2f}")
        assert 0 < seam <= max(steps), "the loop jumps"

        # One that burns once has a lamp that follows it.
        whole(c("fluid.build", base=head(), id="pop", source=POP, channels=[], views=[], requestKey="pop"))
        pop = whole(c("fluid.bake", base=head(), id="pop", entity="pop", size=512, frames=16, requestKey="bake-pop", waitMs=250000))
        # Gas this fast shows twice between two pictures, so the film says where it goes.
        moves, blend = pop["emitter"]["simulation"]["sheet"].get("motion", 0), pop["blending"]
        print("between two pictures", blend, moves)
        assert blend["motion"] and moves > 0 and blend["moved"] < blend["faded"] * .8, blend
        files = exported("pop-film", "pop")
        assert [f.name for f in files] == ["pop.png", "pop.json", "pop-motion.png"], files
        assert json.loads(files[1].read_text())["motion"]["reach"] == moves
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
