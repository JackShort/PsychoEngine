"""Bake animated smoke and fire into a playable PEGAS001 clip on a real GPU.

Run with the authoring player installed. The saved project in --out includes
both a held, eased fireball and a looping plume, and can be used in Studio.
"""
import argparse
import json
from pathlib import Path
import struct
import time
import zlib

from fluid_studio import Client, POP, ROUND, await_build, refused, root, workplace


def whole(client, answer):
    until = time.monotonic() + 1000
    while "job" in answer and time.monotonic() < until:
        state = client("job.wait", job=answer["job"], timeoutMs=250000)
        if state["state"] not in ("queued", "running"):
            assert state["state"] == "succeeded", state
            return state["result"]
    assert "job" not in answer, answer
    return answer


def inspect_clip(out, folder, name, result, author="this project", license="MIT"):
    asset = json.loads((folder / "assets" / f"{name}.asset.json").read_text())
    assert asset["format"] == "volume" and asset["distribute"]
    assert (asset["author"], asset["license"]) == (author, license)
    provenance = asset["settings"]["provenance"]
    assert provenance["uid"] == "fluid.bake:" + result["id"]
    assert (provenance["seller"], provenance["license"]) == (author, license)
    report = result["volume"]
    assert asset["settings"]["volume"] == report, (asset, report)
    assert asset["source"] == f"assets/data/{asset['digest']}.volume"
    data = (folder / asset["source"]).read_bytes()
    assert data[:8] == b"PEGAS001" and len(data) == result["bytes"] == asset["bytes"]
    count, = struct.unpack_from("<I", data, 8)
    assert 0 < count <= 32768
    header = json.loads(data[12:12 + count])
    fields = report["info"]
    assert fields.keys() == header.keys()
    # A JSON object produced by the CLI may widen f32s to f64; the file
    # header encodes the shortest decimal spelling of each f32.
    for key, value in header.items():
        if isinstance(value, float):
            assert abs(fields[key] - value) <= 1e-6 * max(1, abs(value)), (key, value, fields[key])
        elif key in {"origin", "smoke", "heat"}:
            assert struct.pack(f"<{len(value)}f", *fields[key]) == struct.pack(f"<{len(value)}f", *value)
        else:
            assert fields[key] == value, (key, value, fields[key])
    voxels = zlib.decompress(data[12 + count:])
    n, frames = header["edge"], report["frames"]
    stride = n ** 3 * 4
    assert len(voxels) == result["voxelBytes"] == stride * len(frames)
    assert len(frames) == header["frames"]
    assert max(voxels[::4]) > 0 and max(voxels[1::4]) > 0 and max(voxels[2::4]) > 0
    parts = [voxels[i:i + stride] for i in range(0, len(voxels), stride)]
    for i, frame in enumerate(frames[1:], 1):
        if frame == frames[i - 1]:
            assert parts[i] == parts[i - 1]
    assert len(set(parts)) > 1
    for part in parts:
        for z in range(n):
            for y in range(n):
                lo = 4 * n * (y + z * n)
                row = part[lo:lo + n * 4]
                if y in (0, n - 1) or z in (0, n - 1):
                    assert not any(row)
                else:
                    assert row[:4] == row[-4:] == bytes(4)
    (out / f"{name}.volume").write_bytes(data)
    (out / f"{name}.json").write_text(json.dumps(result, indent=2, sort_keys=True))
    print(name, asset["digest"], frames, len(data), "packed", len(voxels), "voxel bytes", flush=True)
    return data


def run(engine, out):
    c = Client(engine, out / "state")
    folder = out / "project"
    c("project.create", template="blank", id="volumes", path=str(folder), requestKey="project")
    c.session = c("session.open", project=str(folder), branch="main", requestKey="open")["session"]

    def head():
        return c("session.attach")["revision"]

    def bake(key, **opts):
        return whole(c, c("fluid.bake", base=head(), requestKey=key, waitMs=240000, **opts))

    created = whole(c, c("fluid.build", id="flare", base=head(), source=POP, channels=[], views=[], requestKey="flare"))
    before = head()
    for i, (opts, reason) in enumerate([
        (dict(volumeEdge=17), "volumeEdge"),
        (dict(volumeEdge=32, light=False), "light"),
        (dict(volumeEdge=24, view="front"), "view"),
        (dict(volumeEdge=48, heatRange=[410, 410]), "heatRange"),
        (dict(volumeEdge=48, frames=76), "32 MiB"),
        (dict(holdFrom=1), "volumeEdge"),
        (dict(volumeEdge=24, author=" \t"), "author must be nonblank text"),
        (dict(volumeEdge=24, license={}), "bad_type"),
        (dict(volumeEdge=24, license=None), "bad_type"),
        (dict(volumeEdge=24, author="A\nB"), "author must be nonblank text"),
        (dict(volumeEdge=24, author="ø" * 129), "256 UTF-8 bytes"),
        (dict(volumeEdge=24, license="ø" * 2049), "4096 UTF-8 bytes"),
    ]):
        error = refused(lambda: bake(f"bad-{i}", id="flare", **opts), reason)
        if reason == "bad_type":
            assert "'field': 'license'" in error and "'expected': 'string'" in error, error
        assert head() == before
    options = dict(id="flare", volumeEdge=24, holdFrom=2, frames=16, heatRange=[500, 1400], ease=2)
    first = bake("first", entity="impact", position=[1, 0, -3], **options)
    assert first["asset"] == "flare-volume" and first["gas"]["asset"] == first["asset"]
    assert first["volume"]["digest"] == created["digest"]
    assert first["volume"]["info"]["heat"] == [500, 1400]
    assert first["volume"]["info"]["ease"] == 2 and not first["volume"]["info"]["looped"]
    assert first["volume"]["frames"][:2] == [2, 2] and first["place"] == [1, 0, -3]
    clip = inspect_clip(out, folder, "flare-volume", first)
    impact = c("scene.query", component="Gas", fields=["components"])["rows"][0]["components"]
    assert impact["Gas"]["asset"] == "flare-volume" and impact["Transform"]["translation"] == [1, 0, -3]
    again = bake("repeat", background=True, author="  冬 Studio ", license=" CC BY 4.0 ",
                 **options, **{"as": "same"})
    assert inspect_clip(out, folder, "same", again, "  冬 Studio ", " CC BY 4.0 ") == clip
    assert again["volume"] == first["volume"] and again["place"] is None

    # Reuse a cached simulation under the same asset name. Each unspecified
    # field follows the saved metadata even when the encoded clip is unchanged.
    terms = "LicenseRef-Studio-Only"
    for key, change, author, license in [
        ("terms", dict(license=terms), "  冬 Studio ", terms),
        ("artist", dict(author="J. Peña & Co."), "J. Peña & Co.", terms),
        ("inherited", {}, "J. Peña & Co.", terms),
    ]:
        rebaked = bake(key, **options, **change, **{"as": "same"})
        assert inspect_clip(out, folder, "same", rebaked, author, license) == clip

    before = head()
    refused(lambda: bake("collision", id="flare", **{"as": "flare-volume"}), "id_taken")
    assert head() == before
    updated = bake("replace", id="flare", entity="impact", volumeEdge=32, frames=6,
                   author=" Ember Team ", license="CC0-1.0")
    inspect_clip(out, folder, "flare-volume", updated, " Ember Team ", "CC0-1.0")
    assert updated["volume"]["info"]["edge"] == 32 and "heat" not in updated["volume"]["info"]
    impact = c("scene.query", component="Gas", fields=["components"])["rows"][0]["components"]
    assert impact["Transform"]["translation"] == [1, 0, -3]
    whole(c, c("fluid.build", base=head(), id="round", source=ROUND, channels=[], views=[], requestKey="loop"))
    before = head()
    refused(lambda: bake("hold-loop", id="round", volumeEdge=24, holdFrom=2), "holdFrom")
    assert head() == before
    loop = bake("loop-volume", id="round", entity="plume", position=[-1, 0, -3], volumeEdge=48, frames=6)
    assert loop["volume"]["info"]["edge"] == 48 and loop["volume"]["info"]["looped"]
    assert "crops" not in loop["volume"]["info"]
    inspect_clip(out, folder, "round-volume", loop)
    assert len(c("scene.query", component="Gas", fields=["components"])["rows"]) == 2
    assert not any((folder / ".engine" / "fluid-orders").glob("**/*.lattice"))
    built = await_build(c, c("build.create", revision=head(), requestKey="credits"), 1800)
    assert built["state"] == "succeeded", built
    build = folder / ".engine" / "builds" / built["result"]["build"]
    credits = next(build.rglob("credits.txt")).read_text()
    assert "Ember Team" in credits and "CC0-1.0" in credits, credits
    print("Verified volume baking, replay identity, revision safety, component placement and looping.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "fluid-volume-") as path:
        run(args.engine, path)
