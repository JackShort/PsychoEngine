"""Modular characters through the public CLI and MCP, with fully local geometry."""
import json
import math
from pathlib import Path
import struct
import sys

from engine_fixture import ROOT, fixture

sys.path.insert(0, str(ROOT / "tests/e2e"))
from model_morphs import crown
from virtual_texturing import png


def block(size, at):
    return dict(kind="box", size=size, translation=at, bevel=.02)


def biped():
    parts = [block([.42, .68, .28], [0, 1.19, 0]), block([.32, .42, .29], [0, 1.68, 0])]
    for side in (-1, 1):
        parts.extend([block([.17, .95, .18], [side*.136, .475, 0]),
                      block([.78, .15, .17], [side*.55, 1.45, 0])])
    return dict(parts=parts)


PROFILE = dict(sockets=dict(grip=dict(role="hand.R", offset=[.05, -.125, 0], accepts=["lantern"])),
               actions=dict(greet="rig-check"), regions=dict(chest=[0], hat=[1]))
LAMP = dict(asset="lamp", socket="grip", kind="lantern")
CREDIT = dict(author="Test", license="Test fixture", distribute=True)


def model_header(p, digest):
    raw = (p.root / ".engine/blobs" / digest).read_bytes()
    magic, length, base, detail, maps = struct.unpack_from("<4s4I", raw)
    assert magic == b"VMD1" and 20 + length + base + detail + maps == len(raw)
    return json.loads(raw[20:20+length])


def face_module(path):
    # Turn the generated skinned crown into an independent rigid face with
    # two packed weight channels. Only weights may be copied to the body.
    crown(path)
    doc = json.loads(path.read_text())
    doc["meshes"][0]["extras"]["targetNames"] = [
        "mouthSmileLeft", "mouthSmileRight", "eyeBlinkLeft", "eyeBlinkRight", "jawOpen"]
    del doc["skins"]
    del doc["nodes"][0]["skin"]
    attrs = doc["meshes"][0]["primitives"][0]["attributes"]
    del attrs["JOINTS_0"], attrs["WEIGHTS_0"]
    for field in ("channels", "samplers"):
        doc["animations"][0][field].pop()
    path.write_text(json.dumps(doc, separators=(",", ":")))


def run(p):
    revision = p.call("session.attach")["revision"]

    def edit(command, name, **args):
        nonlocal revision
        result = p.call(command, id=name, base=revision, requestKey="make-"+name, **args)
        revision = result["revision"]
        return result["details"]

    def inspect(name="body", **args):
        return p.call("models.character", id=name, **args)

    def assemble(name, source="body", **args):
        return edit("models.assemble", name, source=source, **args)

    body = edit("models.prepare", "body", geometry=biped(), **CREDIT,
                settings=dict(rig="humanoid", coarseTriangles=96,
                              markers={"rig-check": [dict(name="wave", time=.5)]}))
    lamp = edit("models.prepare", "lamp", geometry=block([.17, .29, .21], [0, -.145, 0]),
                author="Prop artist", license="Project only", distribute=False, settings=dict(coarseTriangles=18))
    assert body["digest"] == "950f56684822c7b03526b1b318980df7b84b101963d52530a9902b736a256d27"
    assert lamp["digest"] == "ab765bc399e5d53156e0764b80f3b4c53ffc8d2b934d77c440ce9f34a49a7888"
    roles = inspect(profile=PROFILE, table="roles")
    assert roles["preview"] and roles["total"] == roles["summary"]["skeleton"]["nodes"] == 17
    measurements = roles["summary"]["measurements"]
    values = measurements["values"]
    assert abs(values["height"] - 1.89) < .001 and abs(values["waistWidth"] - .42) < .01
    assert values["waistCircumference"] > 1.2 and values["armLength.L"] > .5
    assert all(s["complete"] and s["hits"] == 48 for s in measurements["sections"])
    assert measurements["capsule"]["shape"]["type"] == "capsule"
    assert roles["summary"]["skeleton"]["reference"] == "09b102ad2cf55365955a9a561cd3ed870ffc36314d092b875dac6546ca4580e5"
    first = inspect(profile=PROFILE, table="roles", limit=2)
    rest = inspect(profile=dict(reversed(list(PROFILE.items()))), table="roles", cursor=first["cursor"], limit=100)
    assert first["rows"] + rest["rows"] == roles["rows"] and rest["cursor"] is None
    p.call("models.character", id="body", profile=PROFILE, cursor=first["cursor"], table="actions", reject="cursor_expired")
    p.call("models.character", id="body", action="greet", profile=PROFILE, clip="rig-check", reject="choose action or clip")
    p.call("models.character", id="body", profile={"odd": True}, reject="odd")

    for command in ("models.character", "models.assemble"):
        properties = p.call("describe", name=command)["inputSchema"]["properties"]
        limits = properties["parts"]
        assert limits["maxProperties"] == 256
        alternatives = limits["additionalProperties"]["oneOf"]
        option_lists = [case["properties"]["options"] for case in alternatives
                        if "options" in case.get("properties", {})]
        assert len(option_lists) == 1 and option_lists[0]["maxItems"] == 512
        expressions = properties["profile"]["properties"]["expressions"]
        assert expressions["additionalProperties"]["maxItems"] == 2048

    absent = dict(asset="absent")
    slots = {f"s{i}": dict(optional=True, options=[absent]) for i in range(256)}
    slots["s0"]["options"] = [absent] * 257
    preview = inspect(parts=slots)
    assert preview["compatible"] and len(preview["summary"]["choices"]) == 256
    slots["s0"]["options"].append(absent)
    inspect(parts=slots, reject="at most 256 slots and 512 candidates")
    slots["s0"]["options"] = [absent]
    slots["extra"] = absent
    inspect(parts=slots, reject="at most 256 slots and 512 candidates")
    print("Verified 256 slots and 512 candidates, refusing each limit plus one")

    dressed = assemble("dressed", profile=PROFILE, parts={"light": LAMP})
    assert dressed["digest"] == "31bacaaf5718fa7f78c815c0acc3c45692ce4fba6f2f2a90c9e2157d789c2137"
    assert dressed["report"]["clips"][0]["markers"] == [dict(name="wave", time=.5)]
    assert dressed["character"]["parts"]["light"]["pieces"] == [6]
    assert not dressed["distribute"] and len(dressed["inputs"]) == 2
    fit = inspect("dressed", action="greet", seconds=.75, table="fit")["rows"][0]
    assert fit["bodyTriangles"] == 1800 and fit["testedPartTriangles"] == 300
    assert fit["candidatePairs"] == 10367 and fit["complete"] and not fit["crossingPairs"], fit
    edit("models.prepare", "small", source="body", settings=dict(fitHeight=.945))
    assemble("little", source="small", profile=PROFILE, parts={"light": LAMP})
    widths = []
    for model in ("dressed", "little"):
        query = dict(action="greet", seconds=.75)
        sample = inspect(model, **query)
        assert not sample["preview"] and sample["pose"]["clip"] == "rig-check"
        grip = next(x for x in sample["rows"] if x["id"] == "grip")
        hand = next(x for x in inspect(model, table="roles", **query)["rows"] if x["id"] == "hand.R")
        assert abs(math.dist(hand["position"], grip["position"]) - math.hypot(.05, .125)) < 1e-6
        assert math.dist(grip["position"], grip["bindPosition"]) > .02
        assert abs(math.hypot(*grip["matrix"][:3]) - 1) < 1e-6
        piece = model_header(p, sample["digest"])["pieces"][-1]
        assert piece["node"] == grip["node"] and "skin" not in piece
        widths.append([hi-lo for lo, hi in zip(piece["min"], piece["max"])])
    assert widths[0] == widths[1]
    assert p.mcp("models.character", id="dressed", table="roles", **query) == inspect("dressed", table="roles", **query)
    print("Measured 17 roles and both levels, verified the same metric grip on two body sizes")

    parts = dict(prop=dict(options=[dict(asset="absent", socket="grip"), dict(LAMP, kind="book"),
                                   dict(LAMP, fit=dict(height=[.5, 1.1])),
                                   dict(LAMP, fit=dict(height=[1.5, 2.1]), hide=["hat"])]),
                 hat=dict(optional=True, options=[dict(asset="missing", socket="head")]))
    trial = inspect(profile=PROFILE, parts=parts)
    summary = trial["summary"]
    assert trial["compatible"] and summary["hiddenBodyPieces"] == [1]
    assert summary["choices"][0]["selected"] is None and len(summary["choices"][1]["rejected"]) == 3
    dry = p.call("models.assemble", source="body", id="equipped", profile=PROFILE, parts=parts,
                 base=revision, dryRun=True, requestKey="dry-equipment")
    assert dry["details"]["digest"] == summary["proposedDigest"] and not (p.root / "assets/equipped.asset.json").exists()
    assert p.call("session.attach")["revision"] == revision
    equipped = assemble("equipped", profile=PROFILE, parts=parts)
    assert equipped["digest"] == summary["proposedDigest"]
    assert equipped["character"]["choices"] == summary["choices"]
    assert "Project only" in equipped["license"] and not equipped["distribute"] and len(equipped["inputs"]) == 2
    restored = assemble("restored", source="equipped", parts=dict(prop=None))
    plain = assemble("plain", profile=PROFILE)
    assert restored["distribute"] and len(restored["inputs"]) == 1 and restored["digest"] == plain["digest"]
    needs = dict(actions=["greet"], roles=["head"], accepts=["lantern"], parts=["prop"], fit=dict(height=[1.5, 2.1]))
    cast = p.call("models.cast", requires=needs)
    assert cast["matching"] == 1 and cast["registered"] == 5
    assert cast["rows"][0]["matchingSockets"] == ["grip"] and cast["rows"][0]["id"] == "equipped"
    page = p.call("models.cast", requires=needs, includeRejected=True, limit=2)
    assert page["total"] == 5 and page["truncated"] and page["matching"] == 1
    p.call("models.cast", cursor=page["cursor"], requires=dict(distribute=True), reject="cursor_expired")
    assert p.call("models.cast", requires=dict(distribute=True))["matching"] == 2
    p.call("models.assemble", id="broken", source="body", parts=dict(bad=dict(asset="lamp", socket="unknown")),
           base=revision, requestKey="refused", reject="incompatible_character")
    assert not (p.root / "assets/broken.asset.json").exists() and p.call("session.attach")["revision"] == revision
    print("Verified ordered fallback, optional and required slots, dry run, detachment, grants and cast pagination")

    skin = dict(asset="body", pieces=[0], hide=["chest"], maxCrossingTriangles=5000)
    coat = assemble("coat", profile=PROFILE, parts=dict(torso=skin))
    torso = coat["character"]["parts"]["torso"]
    assert torso["alignment"]["mode"] == "skin"
    assert coat["report"]["joints"] == body["report"]["joints"] and coat["report"]["skins"] == 1
    for lod in ("coarse", "fine"):
        tested = inspect("coat", table="fit", lod=lod)["rows"][0]
        assert tested["complete"] and tested["testedPartTriangles"] > 0
        assert torso["alignment"]["bindFit"][lod]["crossingPairs"] == tested["crossingPairs"]
        def moved(name, piece):
            data = dict(id=name,table="vertices", clip="rig-check", seconds=.75, lod=lod, piece=piece, limit=250)
            rows = []
            while True:
                page = p.call("models.pose", **data)
                rows.extend(row["position"] for row in page["rows"])
                if not page["cursor"]:
                    return rows
                data["cursor"] = page["cursor"]
        a, b = moved("body", 0), moved("coat", torso["pieces"][0])
        assert len(a) == len(b) and max(map(math.dist, a, b)) < 1e-6
    for change, cause in ((dict(translation=[.3, 0, 0]), "landmark"), (dict(reference="wrong"), "skeleton")):
        miss = inspect(profile=PROFILE, parts=dict(torso=dict(skin, **change)))
        assert not miss["compatible"] and cause in miss["issues"][0]["rejected"][0]["reason"]
    pin = dict(asset="lamp", socket="chest", translation=[.03, .08, .125], maxCrossingTriangles=0)
    clear = dict(pin, translation=[0, .1, .5])
    crossing = inspect(profile=PROFILE, parts=dict(pin=dict(options=[pin, clear])), table="fit")
    assert crossing["compatible"] and not crossing["rows"][0]["crossingPairs"]
    assert "crossing part triangles" in crossing["summary"]["choices"][0]["rejected"][0]["reason"]
    for lod in ("coarse", "fine"):
        check = crossing["summary"]["parts"]["pin"]["alignment"]["bindFit"][lod]
        assert check["testedPartTriangles"] > 0 and not check["crossingPartTriangles"]
    assert inspect(profile=PROFILE, parts=dict(pin=dict(pin, hide=["chest"])))["compatible"]
    contact = inspect(profile=PROFILE, parts=dict(pin=dict(pin, maxCrossingTriangles=500)), table="fit")
    assert contact["rows"][0]["crossingPairs"] > 0 and len(contact["rows"][0]["examples"]) == 8
    print("Verified both LODs of the weighted coat, posed vertices, joint reuse and crossing limits")

    surface = p.root / "assets/green.png"
    surface.parent.mkdir(parents=True, exist_ok=True)
    surface.write_bytes(png([(0, bytes((60, 220, 80))*64)]*64, 64))
    edit("asset.import", "green", path="assets/green.png", author="Color contributor",
         license="Studio only", distribute=False, settings=dict(kind="surface", textureEdge=512))
    painted = dict(PROFILE, materials=dict(chest=dict(surface="green", color="#fff9dd", roughness=.625, repeat=4),
                                           hat=dict(metallic=.625)))
    prop = dict(asset="lamp", socket="head")
    options = [dict(prop, material=dict(surface="missing")), dict(prop, material=dict(surface="green", glow=[1, 2, 3]))]
    costume = assemble("costume", profile=painted, parts=dict(prop=dict(options=options)))
    assert len(costume["character"]["choices"][0]["rejected"]) == 1
    assert len(costume["inputs"]) == 3 and not costume["distribute"] and costume["report"]["textureLayers"] == 1
    regions = inspect("costume", table="regions")["rows"]
    chest, hat, lamp = [regions[i]["material"] for i in (0, 1, -1)]
    assert chest["texture"] is not None and chest["average"][1] > .55
    assert chest["roughness"] == .625 and chest["repeat"] == 4
    assert hat["texture"] is None and hat["metallic"] == .625
    assert lamp["texture"] == chest["texture"] and lamp["glow"] == [1, 2, 3]
    base = assemble("painted", "costume", parts=dict(prop=None))
    assert not base["distribute"] and len(base["inputs"]) == 2
    print("Verified shared coating bytes, source permissions and independent region materials")

    face_module(p.root / "assets/panel.gltf")
    edit("asset.import", "panel", path="assets/panel.gltf", **CREDIT,
         settings=dict(visual=True, triangles=6000, coarseTriangles=420, threshold=64))
    spec = dict(PROFILE, expressions=dict(grin=[dict(node="part.face.0", target="#0", weight=.87)]))
    face = dict(asset="panel", socket="head", scale=[.1, .2, .1], clips=dict(bloom="wink"))
    variants = [dict(face, clips=dict(bloom="rig-check")), dict(face, clips=dict(absent="wink")), face]
    guide = assemble("guide", profile=spec, parts=dict(face=dict(options=variants)))
    assert len(guide["character"]["choices"][0]["rejected"]) == 2
    assert guide["character"]["parts"]["face"]["ignoredClips"] == 0
    shot = inspect("guide", action="greet", seconds=.75, expressions=dict(smile=.75, jawOpen=.5), table="controls")
    assert shot["pose"]["clip"] == "rig-check" and shot["pose"]["seconds"] == .75
    assert shot["pose"]["layers"] == 2 and not shot["pose"]["missingClips"]
    smiles = [r for r in shot["rows"] if r["expression"] == "smile"]
    assert len(smiles) == 2 and all(r["name"] == "part.face.0" and r["sample"] == .75 for r in smiles)
    assert next(r["sample"] for r in shot["rows"] if r["expression"] == "jawOpen") == .5
    animated = inspect("guide", action="wink", seconds=1, table="controls")
    assert animated["pose"]["clip"] == "wink"
    assert all(r["sample"] == 1 for r in animated["rows"] if r["expression"] == "smile")
    face_index = guide["character"]["parts"]["face"]["pieces"][0]
    for lod in ("coarse", "fine"):
        def points(weight):
            anim = dict(layers=[dict(clip="expression.smile", weight=weight, additive=True)])
            data = p.call("models.pose", id="guide", table="vertices", lod=lod, piece=face_index, limit=200, animation=anim)
            return [row["position"] for row in data["rows"]]
        assert max(map(math.dist, points(0), points(1))) > 1e-4
    blank = assemble("blank", "guide", parts=dict(face=None))
    assert "grin" in blank["character"]["skeleton"]["inactiveExpressions"]
    assert "wink" not in blank["character"]["skeleton"]["actions"]
    assert p.call("models.cast", requires=dict(expressions=["smile"]))["matching"] == 1
    again = assemble("again", "blank", parts=dict(face=face))
    assert again["digest"] == guide["digest"]
    assert "grin" in again["character"]["skeleton"]["expressions"]
    print("Verified facial targets across two packed channels, additive mixing, clip remapping and reattachment")


if __name__ == "__main__":
    with fixture("character") as (project, _):
        run(project)
