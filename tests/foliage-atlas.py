"""Exercise local, artist-defined cutout sheets with only public tools.

python3 -B tests/foliage-atlas.py --engine target/release/engine --client target/client
"""
import hashlib
import json
import struct
import zlib

from engine_fixture import fixture


def sheet(rectangles):
    """A small RGBA image with hard-edged foliage cards, no licensed data."""
    rows = [bytearray(129) for _ in range(128)]
    for left, top, right, bottom in rectangles:
        for y in range(top, bottom):
            rows[y][1 + left:1 + right] = bytes([255]) * (right - left)

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    pixels = b"".join(b"\0" + b"".join(bytes((48, 159, 85, a)) for a in row[1:]) for row in rows)
    header = struct.pack(">2I5B", 128, 128, 8, 6, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) +
            chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))


def page(bytes_):
    """Return the ordered per-quad UV choices and a fingerprint excluding these UVs."""
    count = struct.unpack_from("<I", bytes_, 8)[0]
    plain = bytearray(bytes_)
    uv = []
    for i in range(20, 20 + 32 * count, 32):
        if plain[i + 22] == 53:
            uv.append(struct.unpack_from("<HH", plain, i + 24))
            plain[i + 24:i + 28] = bytes(4)
    assert uv and len(uv) % 4 == 0
    rects = []
    for i in range(0, len(uv), 4):
        (l, b), (r, b2), (r2, t), (l2, t2) = uv[i:i + 4]
        assert (l, r, t, b) == (l2, r2, t2, b2) and l < r and t < b
        rects.append((l, t, r, b))
    return rects, hashlib.sha256(plain).hexdigest()


def run():
    regular = [(x, y, x + 24, y + 42) for y in (8, 72) for x in (9, 51, 92)]
    uneven = [(6, 8, 49, 53), (56, 8, 72, 53), (80, 8, 120, 53),
              (5, 70, 27, 125), (35, 70, 91, 125), (103, 70, 124, 125)]
    manual = [[n / 128 for n in rect] for rect in reversed(uneven)]
    with fixture("cutout-grid") as (p, _):
        assert p.client, "Supply a matching --client to verify web exports"
        revision = p.call("session.attach")["revision"]
        folder = p.root / "assets"
        folder.mkdir(exist_ok=True)
        for name, rectangles in [("regular", regular), ("uneven", uneven), ("touching", [(1, 1, 126, 126)])]:
            (folder / (name + ".png")).write_bytes(sheet(rectangles))

        def install(id_, slot, name, key, region=None):
            nonlocal revision
            settings = dict(kind="surface", slot=slot, flags=3 if slot != 18 else 0)
            if region is not None:
                settings["cardAtlas"] = region
            revision = p.call("asset.import", base=revision, id=id_, path="assets/" + name + ".png",
                              settings=settings, author="Engine tests", license="Original test data",
                              distribute=True, requestKey="asset-" + key)["revision"]
            item = p.call("asset.inspect", id=id_, verify=True)["asset"]
            assert item["settings"]["recipe"] == settings
            return item["digest"]

        install("pine-spray", 22, "regular", "pine")
        install("beech-bark", 18, "touching", "bark")
        hashes = {}
        comparisons = {}

        def check(key, name, region=None, reject=None):
            digest = install("spruce-tip", 21, name, key, region)
            assert hashes.setdefault(name, digest) == digest
            job = p.call("build.create", revision=revision, requestKey="build-" + key)
            ready = p.wait_job(job["id"])
            if reject:
                assert ready["state"] == "failed" and reject in json.dumps(ready), ready
                return
            assert ready["state"] == "succeeded", ready
            assert p.call("build.verify", build=ready["build"])["verified"] > 8
            dest = "dist/" + key
            p.call("export.web", build=ready["build"], path=dest, requestKey="export-" + key)
            app = next((p.root / dest).rglob("world.json")).parent
            pages = {}
            for level in ("foundation", "canopy"):
                raw = (app / "scenery" / (level + ".mesh")).read_bytes()
                rects, stripped = page(raw)
                assert comparisons.setdefault(level, stripped) == stripped
                pages[level] = rects
            return pages

        legacy = check("legacy", "uneven", False)
        assert check("regular", "regular") == legacy
        assert check("touching", "touching") == legacy
        forced = check("forced", "regular", True)
        auto = check("auto", "uneven")
        assert check("required", "uneven", True) == auto
        direct = check("manual", "uneven", manual)
        order = [tuple(int(v * 65535) for v in rect) for rect in manual]
        results = {}
        for level, cards in direct.items():
            assert len(set(auto[level])) == len(set(forced[level])) == 6
            assert len(set(legacy[level])) == 7
            assert set(cards) == set(order)
            # Six ordinary picks and the apex mapped to the first authored region.
            picks = []
            for l, t, r, b in legacy[level]:
                pick = 0 if l < 1100 else l * 3 // 65535 + 3 * (t * 2 // 65535)
                picks.append(order[pick])
            assert cards == picks
            results[level] = dict(cards=len(cards), unchangedExceptUV=comparisons[level])
        check("malformed", "regular", manual[:-1], "cardAtlas expects 6 rectangles")
        check("invalid", "regular", [[1, 0, 0, 1]] + manual[1:], "positive area")
        check("ambiguous", "touching", True, "cannot isolate 6 cutouts")
        print(json.dumps(results))


if __name__ == "__main__":
    run()
