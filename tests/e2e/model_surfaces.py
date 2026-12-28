"""Verify model.mesh, levels, projection and comparison through the production CLI.

The two closed boxes have a known offset. The numerical oracles below are from
the same seeded protocol calls on the Rust engine. Use --native to include the
game and traced cameras and their image difference reports.
"""
import argparse
import json
import math
from pathlib import Path
import struct

from model_authoring import Client, picture, refused, root, workplace


def cube(a):
    return dict(
        positions=[[-a, -a, -a], [a, -a, -a], [a, a, -a], [-a, a, -a],
                   [-a, -a, a], [a, -a, a], [a, a, a], [-a, a, a]],
        triangles=[[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7],
                   [0, 1, 5], [0, 5, 4], [3, 7, 6], [3, 6, 2],
                   [1, 2, 6], [1, 6, 5], [0, 4, 7], [0, 7, 3]],
    )


def check_png(row, bits, color):
    assert row["artifact"].startswith("ev_")
    path = Path(row["file"])
    assert path.is_absolute() and path.suffix == ".png"
    data = path.read_bytes()
    assert data.startswith(b"\x89PNG\r\n\x1a\n") and data[12:16] == b"IHDR"
    assert struct.unpack_from(">IIBB", data, 16) == (512, 512, bits, color)
    if bits == 16:
        lo, hi = row["range"]
        assert lo < hi and math.isfinite(lo) and math.isfinite(hi), row


def check_projection(client, reply, folder, name):
    checked = client("asset.inspect", id=name, revision=reply["revision"], verify=True)
    asset = checked["asset"]
    assert asset["digest"] == reply["digest"]
    assert not asset["distribute"] and "L-only" in asset["license"] and "S-only" in asset["license"]
    source = folder / asset["source"]
    if not source.is_file():
        source = folder / ".engine/blobs" / asset["digest"]
    stream = source.read_bytes()
    assert stream[:4] == b"VMD1" and len(stream) == asset["bytes"]
    assert (b"MAT1" in stream) == ("maps" in reply)
    if name == "vertex":
        # Read the actual always-resident stream. Reports and triangle counts
        # alone cannot distinguish a fitted result from the receiver's paint.
        desc_len, visual_len = struct.unpack_from("<II", stream, 4)
        visual = stream[20 + desc_len:20 + desc_len + visual_len]
        magic, vertices, indices = struct.unpack_from("<4sII", visual)
        assert (magic, vertices, indices) == (b"VIZ3", 24, 36)
        for i in range(vertices):
            corner = visual[16 + i * 44:16 + (i + 1) * 44]
            assert tuple(corner[16:20]) == (103, 58, 31, 255), (i, corner.hex())
            assert corner[40:44] == bytes(4), (i, corner.hex())
        material = json.loads(stream[20:20 + desc_len])["pieces"][0]["material"]
        assert material["shading"]["conductor"] and material["texture"] is None, material
        assert abs(material["roughness"] - .4) < 1e-6 and abs(material["metallic"] - .2) < 1e-6
    assert reply["goodTo"] == 68
    rays = reply["rays"]
    for key in ("missed", "back", "steep", "beyond"):
        assert rays[key] == 0, rays
    assert rays["extrude"] == 0.05283 and rays["reach"] == 0.00346


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--native", action="store_true")
    args = parser.parse_args()
    with workplace(args.out, "model-surfaces-") as out:
        folder = out / "project"
        client = Client(args.engine.resolve(), out / "state")
        client("project.create", id="surfaces", template="blank", path=str(folder), requestKey="create")
        client.session = client("session.open", project=str(folder), branch="main", requestKey="open")["session"]

        def run(key, tool, **kw):
            if tool != "model.compare":
                kw.update(base=client("session.attach")["revision"], requestKey=key)
            result = client(tool, **kw)
            (out / f"{key}.json").write_text(json.dumps(result, indent=2))
            return result

        paint = dict(name="paint", color="#704020", roughness=0.4, metallic=0.2, emissive="#170d03")
        large = run("large", "model.mesh", id="large", mesh=cube(.5), materials=[paint],
                    author="L", license="L-only", distribute=False)
        run("small", "model.mesh", id="small", mesh=cube(.48), materials=[dict(paint, color="#b02040")],
            author="S", license="S-only")
        assert (large["triangles"], large["vertices"]) == (12, 24)
        result = run("levels", "model.levels", id="large", levels=[8], hull="convex")
        lvl = result["levels"][0]
        assert (lvl["triangles"], lvl["vertices"], lvl["bytes"]) == (8, 20, 976)
        assert lvl["error"] == 0.40825 and lvl["goodTo"] == 5 and lvl["way"] == "reduced"
        assert abs(result["hull"]["shapes"][0]["volume"] - 2 / 3) < 1e-6

        baseline = run("compare", "model.compare", high="large", low="small", samples=40000, pixels=100, views=[])
        assert not baseline["good"] and baseline["goodTo"] == 68
        surface = baseline["surface"]
        assert abs(surface["hausdorff"] - math.sqrt(3) * .02) < 1e-6
        assert abs(surface["chamfer"] - .0402466) < 1e-6
        assert abs(surface["visible"]["p99"] - .025203) < 1e-6
        assert abs(baseline["outline"]["gap"] - .0236768) < 1e-6
        assert abs(baseline["materials"]["off"] - .0170477) < 1e-6
        assert len(baseline["outline"]["views"]) == 7
        assert baseline["high"]["openEdges"] == 0 and baseline["high"]["bytes"] == 1200
        same = run("same", "model.compare", high="large", low={"revision": large["revision"]},
                   samples=1000, views=[])
        assert same["goodTo"] == 16384 and same["surface"]["hausdorff"] == 0
        refused(lambda: run("bad", "model.compare", high="large", low={"level": 2}), "no_such_level")
        print("raw corners, collision hull, historical and screen-space comparison passed", flush=True)

        quick = run("quick", "model.compare", high="large", low="small", samples=2000, views=["hero", "front"])
        n, rows = picture(quick, (1204, 802))
        assert quick["heat"]["to"] == 0.05 and quick["heat"]["unit"] == "m"
        assert len({tuple(row[x*n:x*n+3]) for row in rows[60:340:8] for x in range(820, 1180, 8)}) > 8
        level = run("specific", "model.compare", high="large", low={"level": 1}, samples=1000,
                    heatTo=.1, views=["right"])
        picture(level, (1444, 480))
        assert level["heat"]["to"] == .1 and level["low"]["triangles"] == 8
        if args.native:
            for look in ("game", "traced"):
                options = {"trace": {"samples": 2, "timeLimit": 30}} if look == "traced" else {}
                real = run(look, "model.compare", high="large", low="small", samples=1000,
                           views=["hero"], look=look, **options)
                picture(real, (1444, 480))
                assert real["look"] == look and "missing" not in real[look], real
                diff = real["differences"][0]
                assert diff["view"] == "hero" and -1 <= diff["ssim"] < 1
                assert 0 < diff["psnr"] < 100 and diff["p99"] > 0
                assert math.isfinite(diff["exposureStops"])
        print("three-column sheets and requested distance scales passed", flush=True)

        maps = {"normal": (8, 2), "objectNormal": (8, 2), "bentNormal": (8, 2), "ao": (8, 0),
                "curvature": (16, 0), "height": (16, 0), "thickness": (16, 0), "position": (16, 2),
                "cavity": (8, 0), "albedo": (8, 6), "emission": (8, 2), "roughness": (8, 0),
                "metallic": (8, 0), "occlusion": (8, 0)}
        bake = dict(high="large", low="small", views=[])
        texture = run("texture", "model.bake", id="texture", size=512, files=list(maps), rays=8, **bake)
        check_projection(client, texture, folder, "texture")
        for key, (bits, color) in maps.items():
            check_png(texture["files"][key], bits, color)
        assert texture["maps"] == dict(size=512, sheets=1, uv="new", filled=.56, texel=.00615, sharpTo=270)
        lo, hi = texture["files"]["curvature"]["range"]
        assert abs(hi - 1.131372) < .00001 and abs(lo + hi) < 1e-6
        vertex = run("vertex", "model.bake", id="vertex", to="vertices", **bake)
        check_projection(client, vertex, folder, "vertex")
        refused(lambda: run("bad_vertex", "model.bake", id="bad", to="vertices", maps=["normal"], **bake),
                "bake_target")
        trouble = run("gaps", "model.bake", id="gaps", size=512, extrude=.001, reach=.001, **bake)
        assert trouble["rays"]["missed"] == 1 and trouble["rays"]["beyond"] == 1
        assert {"missed", "beyond", "texels"} <= {row["code"] for row in trouble["advice"]}
        assert trouble["worst"] and trouble["worst"][0]["share"] == 1
        print("fourteen PNG channels, cage coverage, rights and fitted vertex colours passed", flush=True)

        for key, shell in (("mapped", False), ("shell", True)):
            settings = dict(triangles=8, maps=512, shell=shell)
            result = run(key, "model.levels", id="large", levels=[settings])
            row = result["levels"][0]
            assert row["way"] == ("shell" if shell else "reduced") and row["triangles"] == 8
            assert row["maps"]["texels"] == 512 and row["maps"]["filled"] > .3
            assert row["maps"]["missed"] < .02 and row["maps"]["back"] < .02
            compare = run(key + "_compare", "model.compare", high="large", low={"level": 1}, samples=1000, views=[])
            assert compare["low"]["triangles"] == row["triangles"]
            assert compare["low"]["openEdges"] == 0
        print("reduced and wrapped levels with their own material maps passed", flush=True)


if __name__ == "__main__":
    main()
