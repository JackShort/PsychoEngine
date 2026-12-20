"""Measure how much of the frame each cutout material covers as the camera backs away.

A silhouette that holds its shape covers a quarter of the pixels at twice the
distance. This script counts pixels per material from the sight buffer at a
run of distances and reports each count against that rule. A ratio near one
at every distance is a stable silhouette. A ratio that climbs is a mask that
fills in at small mips; one that falls is a mask that dissolves.

python3 -B tests/character_coverage.py --engine ./pe --out target/coverage/after \
    --settings /path/to/engine_settings.py hero=/path/to/Hero.glb

With `--limit 0.25` the run fails when a cutout strays further than that
from its nearest count, at any distance where it still spans `--floor` pixels.

`--still 1.5` holds the camera at that distance and shrinks the frame by the
same factors instead. Geometry, level of detail and depth then stay as they
are and only the texture footprint changes, which tells a filtering fault
from one that comes with distance.
"""
import argparse
import collections
import importlib.util
import json
from pathlib import Path
import shutil
import struct
import sys
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import character_stage as stage  # noqa: E402

DISTANCES = [1.5, 2.25, 3.0, 4.5, 6.0, 9.0, 12.0, 18.0, 24.0]
# Sub-pixel shifts of the aim point. A strip thinner than a pixel is hit or
# missed by the raster grid, so one frame says little. Eight shifts settle it.
SHIFTS = [(0.0, 0.0), (0.5, 0.5), (0.25, 0.75), (0.75, 0.25), (0.125, 0.375), (0.625, 0.875), (0.375, 0.125), (0.875, 0.625)]


def count(engine, camera, size, key, folder):
    shot = engine.call("render.capture", camera=camera, tick=90, resolution=[size, size], warmup=4,
                       passes=["materialIds"], requestKey="shot-" + key)
    out = engine.call("render.export", manifest=shot["manifest"], path=folder, requestKey="export-" + key)
    data = zlib.decompress((Path(out["path"]) / "sight.bin").read_bytes())
    assert len(data) == size * size * 16, len(data)
    # Each pixel: object tag, material kind plus one, metres along the lens, device depth.
    kinds = collections.Counter(struct.unpack_from("<I", data, i * 16 + 4)[0] for i in range(size * size))
    shutil.rmtree(out["path"], ignore_errors=True)
    return kinds


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--engine", type=Path, required=True)
    parser.add_argument("--client", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--settings", type=Path, help="Python file with import_settings(gltf)")
    parser.add_argument("--size", type=int, default=720, help="square frame edge in pixels")
    parser.add_argument("--fov", type=float, default=24.0)
    parser.add_argument("--aim", type=float, default=0.93, help="height of the aim point as a share of the character")
    parser.add_argument("--limit", type=float, help="largest allowed drift of a cutout from the 1/d² rule")
    parser.add_argument("--floor", type=int, default=24, help="pixels below which a count is too small to judge")
    parser.add_argument("--still", type=float, help="hold the camera at this distance and shrink the frame instead")
    parser.add_argument("character", help="name=file.glb")
    args = parser.parse_args()

    out = args.out.resolve()
    marker = out / ".character-coverage"
    if out.exists() and any(out.iterdir()):
        if not marker.is_file():
            parser.error(f"{out} is not empty and was not written by this script")
        shutil.rmtree(out)
    out.mkdir(parents=True)
    marker.write_text("Written by tests/character_coverage.py. The next run replaces this folder.\n")

    engine = stage.Engine(args.engine, out / "state", args.client)
    project = out / "project"
    revision = engine.call("project.create", path=str(project), template="blank", requestKey="new")["revision"]
    engine.session = engine.call("session.open", project=str(project), requestKey="open")["session"]
    name, _, source = args.character.partition("=")
    gltf, _ = stage.read_gltf(source)
    (project / "assets").mkdir(exist_ok=True)
    shutil.copyfile(source, project / "assets" / (name + ".glb"))
    settings = dict(visual=True, pivot="floor")
    if args.settings:
        spec = importlib.util.spec_from_file_location("stage_settings", args.settings)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        settings = module.import_settings(gltf)
    imported = engine.call("asset.import", id=name, path=f"assets/{name}.glb", base=revision, requestKey="import",
                           author="Stage input", license="Local capture only. Not for release.",
                           distribute=True, settings=settings)
    pieces = engine.call("models.inspect", id=name, table="pieces", limit=128)["rows"]
    look = gltf.get("asset", {}).get("extras", {}).get("character", {})
    tall = look.get("height", 0) / 100 or imported["details"]["report"]["size"][1]
    rig = stage.RIGS["snow"]
    ops = [dict(op="game.set", field="environment", value=dict(vegetation=0, **rig["env"])),
           dict(op="create", id=name, at=[0, stage.LIFT, 0], components=dict(Visual=dict(kind="model", asset=name))),
           dict(op="create", id="ground", at=[0, stage.LIFT - 0.1, 0],
                components=dict(Visual=dict(kind="box", size=[30, 0.2, 30], color=rig["ground"], roughness=0.9)))]
    engine.call("scene.patch", base=imported["revision"], ops=ops, requestKey="scene")

    # One pixel at distance d spans this many metres at the aim point.
    import math
    span = 2 * math.tan(math.radians(args.fov) / 2) / args.size
    aim = stage.LIFT + tall * args.aim
    rows = []
    for d in DISTANCES:
        total = collections.Counter()
        # A still camera renders the frame a moving one would crop to.
        at = args.still or d
        size = round(args.size * at / d)
        if size < 64:
            # The smallest frame the engine captures.
            continue
        for n, (sx, sy) in enumerate(SHIFTS):
            dx, dy = sx * span * d, sy * span * d
            camera = dict(eye=[dx, aim + dy, at], target=[dx, aim + dy, 0], fov=args.fov)
            total += count(engine, camera, size, f"{d}-{n}", f"d{str(d).replace('.', '_')}-{n}")
        # Counts are per pixel of the full frame at this footprint.
        gain = (args.size * at / d / size) ** 2
        rows.append((d, {k: v * gain / len(SHIFTS) for k, v in total.items()}))
        print("footprint of" if args.still else "distance", d, "m", flush=True)
    engine.call("render.close")

    # A lone character's maps take the first model slots in piece order.
    names = {}
    for piece in pieces:
        material = piece["material"]
        if material.get("texture") is None:
            continue
        family = (material.get("shading") or {}).get("family", "standard")
        names.setdefault(64 + material["texture"] + 1, dict(texture=material["texture"], family=family,
                                                            cutoff=round(material.get("cutoff", 0), 4)))
    report = dict(engine=str(args.engine), size=args.size, fov=args.fov, distances=[d for d, _ in rows], still=args.still,
                  materials=[])
    worst = 0.0
    first = rows[0][1]
    for kind in sorted(k for k in first if k in names):
        info = names[kind]
        base = first[kind] * DISTANCES[0] ** 2
        series = []
        for d, counts in rows:
            pixels = counts.get(kind, 0.0)
            series.append(dict(distance=d, pixels=round(pixels, 2), ratio=round(pixels * d * d / base, 4)))
        judged = [abs(s["ratio"] - 1) for s in series if s["pixels"] >= args.floor]
        drift = max(judged) if judged else 0.0
        if info["cutoff"] > 0:
            worst = max(worst, drift)
        report["materials"].append(dict(kind=kind - 1, drift=round(drift, 4), series=series, **info))
        print(f"texture {info['texture']} {info['family']:9} cutoff {info['cutoff']:<6} drift {drift:.3f}  "
              + " ".join(f"{s['ratio']:.2f}" for s in series))
    report["worstCutoutDrift"] = round(worst, 4)
    (out / "coverage.json").write_text(json.dumps(report, indent=1) + "\n")
    print("wrote", out / "coverage.json", "worst cutout drift", round(worst, 3))
    if args.limit is not None and worst > args.limit:
        raise SystemExit(f"a cutout drifts {worst:.3f} from the 1/d² rule, over the limit of {args.limit}")


if __name__ == "__main__":
    main()
