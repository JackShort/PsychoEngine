"""Run the documented character programs against measured model geometry."""
import math
from engine_fixture import ROOT, fixture
from model_character import biped, block, PROFILE, LAMP, CREDIT


def run(p):
    revision = p.call("session.attach")["revision"]
    revision = p.call("models.prepare", id="body", geometry=biped(), base=revision, requestKey="body",
                      settings=dict(rig="humanoid", coarseTriangles=96), **CREDIT)["revision"]
    revision = p.call("models.prepare", id="lamp", geometry=block([.17, .29, .21], [0, -.145, 0]),
                      settings=dict(coarseTriangles=18), base=revision, requestKey="lamp", **CREDIT)["revision"]
    programs = ROOT / "examples/programs"
    lib = (programs / "lib/characters.venom").read_text()
    dress = (programs / "dress-character.venom").read_text()

    def invoke(program, key, expected, **req):
        reply = p.call("script.run", source=program, input=req, requestKey=key)
        assert reply["callsExecuted"] == expected, (key, reply["callsExecuted"])
        return reply["result"]

    fit = invoke(lib, "landmarks", 1, op="calibrateSocket", id="body", role="hand.R",
                 anchors=["lowerarm_r"], accepts=["lantern"], pose=dict(clip="rig-check", seconds=.75))
    assert fit["fittedPose"] == dict(clip="rig-check", seconds=.75)
    socket = fit["socket"]
    assert socket["role"] == "hand.R" and socket["accepts"] == ["lantern"]
    trial = p.call("models.character", id="body", profile=dict(sockets=dict(test=socket)), **fit["fittedPose"])
    assert fit["reference"] == trial["summary"]["skeleton"]["reference"]
    measured = next(row["position"] for row in trial["rows"] if row["id"] == "test")
    assert math.dist(measured, fit["anchor"]) < 1e-6 and fit["landmarkDistance"] > .1
    print("Socket calibration reached the animated landmark")

    item = dict(asset="lamp", translation=[.03, .08, .125])
    pin = dict(item, socket="chest")
    request = dict(id="body", profile=PROFILE, parts=dict(pin=pin))
    poses = [{}, dict(action="greet", seconds=.75)]
    out = invoke(lib, "outfit", 4, op="sampleOutfit", request=request, poses=poses, limits=dict(pin=15))
    assert out["complete"] and not out["pass"] and out["maxima"]["pin"] == 40
    for row, (pose, lod) in zip(out["rows"], [(pose, lod) for pose in poses for lod in ("coarse", "fine")]):
        report = p.call("models.character", **request, **pose, lod=lod, table="fit")
        actual = report["rows"][0]
        assert row["clip"] == report["pose"]["clip"] and row["seconds"] == report["pose"]["seconds"]
        assert row["crossings"] == actual["crossingPartTriangles"] and row["tested"] == actual["testedPartTriangles"]
        assert row["sample"] == actual["examples"][0] and row["pass"] == (row["crossings"] <= 15)
    assert len(out["rows"]) == 4
    seat = dict(op="seatAttachment", id="body", socket=dict(role="chest"), item=item, axis=[0, 0, 1],
                reach=.5, steps=5, reserve=.001, levels=["coarse", "fine"])
    seated = invoke(lib, "contact", 16, **seat)
    lo, hi = seated["interval"]
    assert seated["initialCrossings"] == 40 and seated["precision"] == hi-lo == .5/32
    assert seated["outward"] == hi + .001
    def crossings(z):
        profile = dict(sockets=dict(mount=dict(role="chest", offset=[0, 0, z])))
        return max(p.call("models.character", id="body", profile=profile, parts=dict(trial=dict(item, socket="mount")),
                          table="fit", lod=lod)["rows"][0]["crossingPartTriangles"] for lod in seat["levels"])
    assert crossings(lo) > 0 and crossings(hi) == crossings(seated["outward"]) == 0
    assert p.call("session.attach")["revision"] == revision
    p.call("script.run", source=lib, requestKey="clear", input=dict(seat, item=dict(asset="lamp", translation=[0, 0, .6])),
           reject="Start inside the contact patch")
    print("Four fit samples and 16 contact scans bracketed measured clearance", seated["interval"])

    recipe = dict(source="body", id="guide", profile=PROFILE, requires=dict(accepts=["lantern"], parts=["light"]))
    failed = invoke(dress, "decline", 1, parts=dict(light=dict(LAMP, kind="book")), **recipe)
    assert failed["issues"] and not failed["compatible"] and failed["revision"] == revision
    assert p.call("session.attach")["revision"] == revision
    equipped = invoke(dress, "equip", 3, parts=dict(light=LAMP), **recipe)
    assert equipped["compatible"] and not equipped["issues"] and equipped["revision"] != revision
    assert equipped["cast"][0]["id"] == "guide" and equipped["cast"][0]["digest"] == equipped["digest"]
    assert p.mcp("models.character", id="guide", table="fit")["rows"] == equipped["fit"]
    print("Verified conditional assembly, project revision and cast through script.run and MCP")


if __name__ == "__main__":
    with fixture("character-scripts") as (project, _):
        run(project)
