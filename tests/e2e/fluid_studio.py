"""The smoke and fire studio over the real program: fluid.build and fluid.inspect.

A small fire is built, looked at in every channel, asked for its numbers,
changed by a parameter and by a mistake, and run in too little memory. A long
one becomes a job and is stopped.

Needs scripts/native.sh and the engine. Takes a minute or two. Look at the
pictures too, `--out` keeps them.
"""
import argparse
from pathlib import Path
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, workplace  # noqa: E402
from output_switch import png as read_png  # noqa: E402

FIRE = """const p = params({ fuel: 0.6 })
fluid({ cell: 0.04, seconds: 1 })
ground()
source("fire", sphere(0.2).at(0, 0.2, 0), { fuel: p.fuel, heat: 1300, smoke: 0.2 })
"""
LONG = """fluid({ cell: 0.02, seconds: 20 })
source("smoke", sphere(0.3), { smoke: 1, heat: 300 })
"""
CHANNELS = ["beauty", "density", "temperature", "fuel", "velocity", "vorticity", "slice", "gas"]


def spread(path):
    """How far the darkest and the brightest pixel of a picture are apart."""
    pixels = b"".join(read_png(Path(path))[-1])
    return max(pixels) - min(pixels)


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
            return c("job.wait", job=answer["job"], timeoutMs=250000)["result"] if "job" in answer else answer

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
