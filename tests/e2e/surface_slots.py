"""ER-165. High, sparse PBR surface slots survive ZIP import and reimport.

Verify both the asset metadata and each cooked MAT1 level. Bad slot numbers
and collisions must leave the session head and the previous assets untouched.
"""
import argparse
import json
from pathlib import Path
import struct
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
sys.path.insert(0, str(ROOT / "tests/fixtures"))
from author import Client, root, workplace  # noqa: E402
from material_depth_assets import tilt_surface  # noqa: E402


def run(engine, out):
    folder = out / "project"
    client = Client(engine, out / "state")
    client("project.create", id="sparse", template="blank", path=str(folder), requestKey="new")
    client.session = client("session.open", project=str(folder), branch="main", requestKey="open")["session"]
    inputs = folder / "assets/in"
    inputs.mkdir(exist_ok=True, parents=True)
    (inputs / "brick.zip").write_bytes(tilt_surface())
    (inputs / "roof.zip").write_bytes(tilt_surface(-0.1, 0.25))

    def head():
        return client("session.attach")["revision"]

    def surface(key, name, slot, source="brick"):
        settings = {"kind": "surface"}
        if slot is not None:
            settings["slot"] = slot
        return client("asset.import", base=head(), id=name, path=f"assets/in/{source}.zip",
                      author="Fixture", license="CC0-1.0", distribute=True,
                      settings=settings, requestKey=key)

    def verify(name, slot):
        record = json.loads((folder / "assets" / f"{name}.asset.json").read_text())
        assert record["settings"]["slot"] == slot and record["format"] == "surface", record
        data = (folder / record["source"]).read_bytes()
        offset = 0
        levels = []
        while offset < len(data):
            magic, index, width, _, color, normal, extra = struct.unpack_from("<4s6I", data, offset)
            assert magic == b"MAT1" and index == slot, (magic, index, slot)
            assert color and normal and width
            levels.append(width)
            offset += 28 + color + normal + extra
        assert offset == len(data) and levels
        print(name, slot, levels, record["digest"], flush=True)
        return record["digest"]

    surface("first", "wall", 158)
    high = verify("wall", 158)
    surface("last", "tower", 2015, "roof")
    last = verify("tower", 2015)
    surface("update", "wall", None, "roof")
    update = verify("wall", 158)
    assert high != update
    surface("next", "ground", None)
    verify("ground", 0)
    before = head()
    for n, slot in enumerate([2016, 158, 2015, (1 << 32) + 158, -1, 2.5, "158"]):
        try:
            surface(f"bad-{n}", "invalid", slot)
        except RuntimeError as exc:
            assert "slot" in str(exc).lower(), exc
        else:
            raise AssertionError(f"accepted invalid or occupied slot {slot!r}")
        assert head() == before
        assert not (folder / "assets/invalid.asset.json").exists()
    assert verify("wall", 158) == update and verify("tower", 2015) == last
    print("Verified sparse high slots, MAT1 packets, collision and numeric validation.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "surface-slots-") as path:
        run(args.engine, path)
