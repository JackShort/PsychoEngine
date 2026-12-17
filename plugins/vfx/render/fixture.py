"""Public SDK render-only test. Deterministic fixture rows replace the CPU channel."""
import argparse
import base64
import json
import random
from pathlib import Path
import struct
import subprocess
import sys

here = Path(__file__).resolve().parent
sys.path.insert(0, str(here.parent))
import render


def synthetic(flow=2.):
    rng = random.Random(41)
    row = bytearray()
    def append(pos, age, vel, life, tint, size, stretch, flags):
        birth = (1 << 23) | rng.randrange(1 << 23)
        row.extend(struct.pack("<14fII", *pos, age, *vel, life, *tint, size, stretch, flags, birth))
    for i in range(round(80 * flow * .68)):
        t = (i + .5) / (80 * flow)
        y = 3 - t - 4.905 * t * t
        append([rng.uniform(-1, 1), y, 0], t, [0, -1 - 9.81 * t, 0], 1.5,
               [.44, .78, .95, .78], .14, 7.5, 0x1101)
    for i in range(round(80 * flow * .6)):
        x = rng.uniform(-1, 1)
        t = (i + .5) / (80 * flow)
        for _ in range(3):
            velocity = [rng.uniform(-1, 1), rng.uniform(.8, 1.6), rng.uniform(-1, 1)]
            px, y, z = (v * t for v in velocity)
            append([px + x, y, z], t, velocity, .6, [.70, .87, 1, .8 * (1 - t / .6)],
                   .30, 1, 0x11201)
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sdk", type=Path)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--flow", type=float, choices=[0., .5, 1., 2.], default=2.)
    parser.add_argument("--portal", action="store_true")
    parser.add_argument("--control", action="store_true", help="Keep the stage and upload no rows")
    parser.add_argument("--geometry", type=Path, help="Prepared geometry.json from project_fixture.py")
    args = parser.parse_args()
    sdk = args.sdk.resolve()
    folder = args.folder.resolve()
    folder.mkdir(exist_ok=False, parents=True)
    rows = synthetic(args.flow)
    atlas = None
    metadata = {}
    if args.portal:
        from render.chambers import portal, book
        rows, prior, metadata = portal()
        atlas = book()
    if args.control:
        rows = b""
        metadata["control"] = True
    geometry = json.loads(args.geometry.read_text()) if args.geometry else None
    graph = render.build({"slots": render.SLOTS}, atlas=atlas, geometry=geometry)
    if geometry:
        metadata["geometry"] = render.geometry_buffer(geometry)
        del metadata["geometry"]["resource"]
    if atlas:
        metadata["atlas"] = render.atlas_buffer(atlas)
        del metadata["atlas"]["resource"]
    source = graph["resources"]["source"]
    extra = graph["resources"]["extra"]
    del source["channel"]
    del extra["channel"]
    if "veils" in graph["resources"]:
        veils = graph["resources"]["veils"]
        del veils["channel"]
        if rows and not args.portal:
            drops = round(args.flow * 80 * .68)
            veil = [-1.,3.,0.,args.flow*80., 1.,3.,0.,3., 0.,-1.,0.,1.5, 0.,-9.81,0.,0.,
                    .44,.78,.95,.78, drops,0.,.672,.14]
            veils["data"] = base64.b64encode(struct.pack("<24f",*veil)).decode()
    if rows:
        source["data"] = base64.b64encode(rows).decode()
        previous = bytearray()
        for pos in range(0, len(rows), 64):
            p = struct.unpack_from("<8f", rows, pos)
            previous.extend(struct.pack("<4f", *(p[k] - p[k+4] * min(p[3], 1/60)
                                                   for k in range(3)), 0.))
        extra["data"] = base64.b64encode(prior if args.portal else previous).decode()
    grants = [g for g in render.grants() if g != "gpu.channels"]
    graph["shaders"] = {alias: (here.parent / p).read_text()
                        for alias, p in graph.pop("shaderFiles").items()}
    manifest = dict(abi=2, version="1.0.0", profile="simulation-v2", targets=["headless", "web"],
                    imports=[], capabilities=grants, gpu=graph,
                    limits=dict(fuel=0, memoryPages=0, hostCalls=0, outputs=0))
    (folder / "falls.data.json").write_text(json.dumps(manifest))
    template = "chambers.psy" if args.portal else "fixture.psy"
    (folder / "falls.psy").write_text((here / template).read_text())
    (folder / "falls.game.psy").write_text("function step(f){f.state.ticks=f.tick;return {}} return {step}")
    (folder / "inputs.json").write_text(json.dumps(dict(flow=args.flow, count=len(rows)//64,
                                                        counters=render.COUNTERS, **metadata)))
    subprocess.run([sys.executable, str(sdk / "scripts/author.py"), str(folder / "falls.psy"),
                    "--preview", "--engine", str(sdk / "engine"), "--out", str(folder)],
                   check=True)


if __name__ == "__main__":
    main()
