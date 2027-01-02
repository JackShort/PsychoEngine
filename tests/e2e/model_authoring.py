"""Model authoring through the production CLI and native renderer.

Exercises a new recipe with parameters, subtraction, a hinge and materials.
The source is compiled by the project script host. Both native renderers
must show the actual asset. Run with scripts/with-env after scripts/native.sh.
"""
import argparse
import json
import math
from pathlib import Path
import shutil
import struct
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from author import Client, root, workplace  # noqa: E402
from output_switch import png  # noqa: E402

LOCKER = """pub fn model() needs { Recipe } {
    let width = param("width", 0.8, min: 0.5, max: 2.0)
    let oak = material("board", .Wood)
    let brass = material("button", .Brass)
    let wall = 0.02
    let body = box(width, 1.0, 0.4).shift([0.0, 0.5, 0.0])
        .cut(box(width - 2.0 * wall, 1.0 - 2.0 * wall, 0.4).shift([0.0, 0.5, -wall]), CutMore { label: "inside" })
    part("box", body.paint(oak))
    let door = box(width - 0.01, 0.98, 0.02).shift([0.0, 0.5, -0.212]).paint(oak)
    part("door", door, parent: "box", joint: hinge(UP, point([-width / 2.0, 0.5, -0.202]), limits: [0.0, 110.0]))
    part("button", sphere(0.04).shift([width / 2.0 - 0.06, 0.5, -0.254]).paint(brass), parent: "door")
    finish(FinishMore { atlas: 256u32 })
}"""


def refused(call, reason):
    try:
        call()
    except RuntimeError as error:
        assert reason in str(error), error
    else:
        raise AssertionError(f"accepted invalid {reason}")


def picture(reply, expected_size):
    assert len(reply["previews"]) == len(reply["thumbnails"]) == 1, reply
    path = Path(reply["previews"][0])
    assert path.is_absolute() and path.is_file(), path
    assert reply["thumbnails"][0].startswith("ev_"), reply
    w, h, n, rows = png(path)
    assert (w, h) == expected_size, (w, h)
    return n, rows


def normal_count(rows, n, start, width):
    # A forward wall has a -Z normal and no near-vertical Y component.
    return sum(1 for row in rows[20:-20] for i in range(start + 12, start + width - 12)
               if 75 <= row[i * n] <= 180 and 75 <= row[i * n + 1] <= 180 and row[i * n + 2] <= 60)


def check_binary(folder, built):
    asset = json.loads((folder / "assets/locker.asset.json").read_text())
    model = (folder / asset["source"]).read_bytes()
    assert len(model) == asset["bytes"] == built["bytes"] and model[:4] == b"VMD1"
    offset = model.index(b"MAT1")
    for edge in (64, 256, 512):
        magic, _, side, flags, color, response, extra = struct.unpack_from("<4s6I", model, offset)
        assert magic == b"MAT1" and side == edge and flags & 32, (magic, side, flags)
        assert color and response and extra
        offset += 28 + color + response + extra


def check_glb(folder, reply):
    data = (folder / reply["path"]).read_bytes()
    assert struct.unpack_from("<4sII", data) == (b"glTF", 2, len(data))
    length, kind = struct.unpack_from("<I4s", data, 12)
    assert kind == b"JSON"
    doc = json.loads(data[20:20 + length])
    assert {"box", "door", "button"} <= {n.get("name") for n in doc["nodes"]}
    assert doc["images"] and doc["textures"]
    assert reply["triangles"] == 400 and not reply["issues"]
    assert sum(doc["accessors"][p["indices"]]["count"] for m in doc["meshes"] for p in m["primitives"]) == 1200


def calibration_points(width=224, height=180):
    # Ground truth for a frontal camera, with a known box center named by
    # the recipe. Adding the rear points resolves focal length.
    def point(x, y, z, name=None):
        scale = height * 0.5 / math.tan(math.radians(18)) / (2 + z)
        return dict(at=name or [x, y, z], pixel=[width * 0.5 - scale * x, height * 0.5 - scale * (y - 0.5)])
    corners = [point(x, y, z) for x in (-0.4, 0.4) for y in (0, 1) for z in (-0.2, 0.2)]
    return corners + [point(0, 0.5, 0, "box")]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    with workplace(args.out, "model-authoring-") as out:
        folder = out / "project"
        client = Client(args.engine.resolve(), out / "state")
        client("project.create", template="blank", id="models", path=str(folder), requestKey="create")
        client.session = client("session.open", project=str(folder), branch="main", requestKey="open")["session"]

        def head():
            return client("session.attach")["revision"]

        def build(key, **kwargs):
            return client("model.build", id="locker", base=head(), requestKey=key, **kwargs)

        def inspect(**kwargs):
            return client("model.inspect", id="locker", **kwargs)

        front = dict(view="front", size=[224, 180])
        made = build("make", source=LOCKER, quality="draft", views=[front])
        assert made["triangles"] == 400 and made["partCount"] == 3
        assert made["size"] == [0.8, 1.0, 0.494] and made["texture"]["size"] == 256, made
        picture(made, (224, 180))
        check_binary(folder, made)
        original = made["revision"]
        page = inspect(what="parts", limit=1)
        assert page["total"] == 3 and page["truncated"] and page["rows"][0]["name"] == "box", page
        rest = inspect(what="parts", cursor=page["cursor"], limit=3)
        assert not rest["truncated"] and [p["name"] for p in rest["rows"]] == ["door", "button"], rest
        assert rest["rows"][0]["joint"] == "hinge 0..110°"
        assert inspect(part="box")["part"]["children"] == ["door"]
        surfaces = inspect(what="surfaces", part="box", limit=250)
        assert any("surface" in s for s in surfaces["rows"]) and any("edge" in s for s in surfaces["rows"])
        wall = inspect(what="walls", part="door", at=[0, 0.5, -0.222])["wall"]
        assert abs(wall["thickness"] - 0.02) < 0.0001, wall
        cut = inspect(what="section", part="door", section=dict(axis="y", at=0.5), views=[])
        assert len(cut["cut"]) == 1 and len(cut["cut"][0]["loops"]) == 1
        print("build, inspection, sections and surface selectors passed", flush=True)

        passes = ["beauty", "normals", "uvChecker"]
        sheet = inspect(views=[front, dict(azimuth=50, elevation=20, pose=dict(door=60))], passes=passes)
        n, rows = picture(sheet, (676, 362))
        assert normal_count(rows[:180], n, 226, 224) > 7000
        for look in ["game", "traced"]:
            settings = dict(trace=dict(samples=2)) if look == "traced" else {}
            rendered = inspect(views=[front], look=look, passes=["beauty", "normals"], **settings)
            assert rendered["look"] == look and "missing" not in rendered[look], rendered
            n, rows = picture(rendered, (450, 180))
            assert normal_count(rows, n, 226, 224) > 4000, rendered
            opened = inspect(views=[dict(**front, pose=dict(door=80))], look=look, **settings)
            assert opened["look"] == look and opened[look]["note"]
            channels, open_rows = picture(opened, (224, 180))
            assert channels == n
            assert sum(a != b for row, other in zip(rows[30:150], open_rows[30:150])
                       for a, b in zip(row[45*n:180*n], other[45*n:180*n])) > 5000
        print("quick, game, traced, posed and per-pass images passed", flush=True)

        solved = client("model.camera", id="locker", path=made["previews"][0], points=calibration_points())
        assert solved["settled"] and solved["off"] < 0.01 and abs(solved["camera"]["fov"] - 36) < 0.01, solved
        assert solved["points"][-1]["name"] == "box"
        picture(solved, (224, 180))
        artifact = client("model.camera", id="locker", artifact=made["thumbnails"][0], points=calibration_points())
        assert artifact["camera"] == solved["camera"]
        shutil.copyfile(root / "landing/bunker/media/room-0.webp", folder / "photo.webp")
        webp = client("model.camera", id="locker", path="photo.webp", points=calibration_points(1024, 576))
        assert webp["settled"] and webp["off"] < 0.01 and abs(webp["camera"]["fov"] - 36) < 0.01
        picture(webp, (1024, 576))
        refused(lambda: client("model.camera", id="locker", path=made["previews"][0], size=[300, 300],
                               points=calibration_points()), "bad_photo")
        score = inspect(reference=dict(path=made["previews"][0], view="front"))
        assert len(score["reference"]["widths"]["rows"]) == 5
        assert len(score["previews"]) == 1
        check_glb(folder, client("model.export", id="locker", path="dist/locker.glb", requestKey="export"))
        assert head() == original
        print("known and unknown camera positions, evidence and GLB passed", flush=True)

        dry = build("draft", params=dict(width=1.1), dryRun=True, views=[front])
        assert dry["dryRun"] and dry["size"][0] == 1.1 and head() == original
        picture(dry, (224, 180))
        selected = build("only", only=["door"], views=[])
        assert selected["partCount"] == 1 and head() == original
        refused(lambda: build("wrong", only=["pane"], views=[]), "unknown_part")
        assert head() == original
        wider = build("widen", params=dict(width=1.1), views=[])
        assert wider["size"][0] == 1.1 and head() != original
        refused(lambda: inspect(what="parts", cursor=page["cursor"]), "cursor_expired")
        assert inspect(what="recipe", revision=original)["params"]["width"]["value"] == 0.8
        assert inspect(what="recipe")["params"]["width"]["value"] == 1.1
        compared = inspect(what="compare", views=[front], **{"from": original})
        assert "box" in compared["changes"]["changed"]
        picture(compared, (456, 180))
        button = inspect(part="button", revision=original)["part"]
        alternate = LOCKER.replace("sphere(0.04)", "box(0.06, 0.04, 0.04)").replace("wall = 0.02", "wall = 0.03")
        replacement = build("replace", source=alternate, views=[])
        assert replacement["size"][0] == 0.8, "A fresh recipe resets unspecified parameters"
        restored = build("restore", restore=dict(part="button", revision=original), views=[])
        assert "button" in restored["changes"]["changed"]
        assert inspect(part="button")["part"]["volume"] == button["volume"]
        target = dict(at=[1, 0, 2], turn=30, **{"as": "locker1"})
        plan = inspect(what="place", place=target)
        assert len(plan["joints"]) == 1 and len(plan["bodies"]) == 2
        assert plan["code"] == ['place("locker1", built("locker"), [1.0, 0.0, 2.0], turn: 30.0)'], plan["code"]
        placed = build("place", place=target, views=[])
        assert placed["placed"]["joints"] == 1, placed
        records = json.loads((folder / "scenes/main.scene.json").read_text())
        visual = [e["components"] for e in records["entities"] if e["components"].get("Visual", {}).get("asset") == "locker"]
        assert len(visual) == 2
        assert all("Joint" not in e and "RigidBody" not in e for e in visual)
        assert [e["Body"]["kind"] for e in visual] == ["static", "dynamic"]
        assert [e["Visual"]["sectionMask"] for e in visual] == [1, 6]
        assert visual[0]["Body"]["shape"]["type"] == "mesh"
        assert visual[0]["Body"]["group"] == visual[1]["Body"]["group"] == 3777817416
        assert visual[1]["Body"]["mass"] > 0
        game = json.loads((folder / "game.json").read_text())
        assert game["environment"]["reflectionProbes"][0]["id"] == "locker1"
        joint, = game["play"]["physics"]["joints"]
        assert joint["id"] == joint["a"] == "locker1.door" and joint["b"] == "locker1"
        assert joint["kind"]["type"] == "hinge"
        assert abs(joint["kind"]["limits"][1] - math.radians(110)) < 1e-6
        assert joint["anchorB"] == [-0.4, 0.5, -0.202], joint
        run = client("run.start", revision=head(), seat=0, requestKey="physical-locker")["run"]
        step = client("run.step", run=run, expectedTick=0, ticks=15, requestKey="swing-locker")
        assert step["tick"] == 15 and not step.get("error"), step
        refused(lambda: build("collision", place={"as": "camera"}, views=[]), "name_taken")
        client("scene.patch", base=head(), requestKey="keep-mass",
               ops=[dict(op="set", entity="locker1.door", component="Body", field="mass", value=17)])
        build("replace-placement", place={"as": "locker1"}, views=[])
        scene = json.loads((folder / "scenes/main.scene.json").read_text())
        door = next(e for e in scene["entities"] if e["id"] == "locker1.door")
        assert door["components"]["Body"]["mass"] == 17
        assert len(json.loads((folder / "game.json").read_text())["play"]["physics"]["joints"]) == 1
        print("history, restoration, dry runs and scene placement passed", flush=True)


if __name__ == "__main__":
    main()
