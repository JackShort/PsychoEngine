"""Move a stripped, indexed action through public character sweeps and replay."""
import argparse
import json
import math
import tempfile
from pathlib import Path

from model_locomotion import Client, binary, robot, root


SCRIPT = """
function step(f) {
  const s=f.state, actors={}
  for (const id of ["clear","blocked"]) {
    const pose=f.actors[id], row=s[id]
    const displacement=pose.rootDelta||[0,0,0]
    const move={type:"moveAndSlide",value:{displacement,stepHeight:0}}
    row.x+=displacement[0]
    row.z+=displacement[2]
    if (pose.markers) for (const name of pose.markers) row.cues.push({name,tick:f.tick})
    if (pose.movement&&pose.movement.blocked) row.stops++
    if (pose.clipEnded&&pose.clip==="walk") row.ended=f.tick
    const locomotion=row.ended?{velocity:[0,0,0],fade:.1}:{action:"walk",fade:0}
    actors[id]={actions:[move],animation:{locomotion}}
    if (f.pressed.restart) actors[id].seconds=0
  }
  return {state:s,actors}
}
return {step}
"""


def generate(c, out):
    project = out / "project"
    c("project.create", path=str(project), template="blank", requestKey="create")
    session = c("session.open", project=str(project), requestKey="open")
    c.session = session["session"]
    data = robot()
    settings = data["settings"]
    walk = next(v for v in settings["animations"] if v["name"] == "walk")
    walk["channels"].append(dict(node="hip", path="translation", times=[0, 1.1],
                                 values=[[0, .78, 0], [0, .78, 2.4]]))
    settings["rootMotion"] = dict(node="hip", axes=[True, False, True], strip=True, fps=60, clips=["walk"])
    settings["locomotion"]["clips"] = dict(idle={}, walk=dict(kind="action"))
    model = c("models.prepare", base=session["revision"], requestKey="index", **data)
    report = model["details"]["report"]["locomotion"]
    track = next(t for t in report["tracks"] if t["clip"] == "walk")
    assert track["pathSource"] == "root" and not track["looping"]
    assert math.dist(track["displacement"], [0, 2.4, 0]) < .0001, track
    actors = {"clear": [-2.8, .75, .5], "blocked": [.75, .75, -2.]}
    initial = {id: dict(x=0, z=0, cues=[], stops=0) for id in actors}
    ops = [
        dict(op="terrain.configure", value=dict(form="flat", water="dry", turf="#415570")),
        dict(op="game.set", field="play", value=dict(state=initial)),
        dict(op="script.set", id="game", source=SCRIPT),
        dict(op="create", id="wall", at=[.75, .31, -.6], components={
            "Body": dict(kind="static", shape=dict(type="box", halfExtents=[.65, .31, .1])),
            "Visual": dict(kind="box", size=[1.3, .62, .2], bevel=.06, color="#a33927")}),
    ]
    for id, xyz in actors.items():
        ops.append(dict(op="create", id=id, at=xyz, components={
            "Body": dict(kind="kinematic", ccd=True, shape=dict(type="capsule", radius=.25, halfHeight=.5)),
            "Visual": dict(kind="model", asset="walker", clip="idle", translation=[0, -.75, 0])}))
    v = math.sqrt(.5)
    ops.append(dict(op="component.set", entity="clear", component="Transform",
                    value=dict(translation=actors["clear"], rotation=[0, v, 0, v])))
    revision = c("scene.patch", base=model["revision"], ops=ops, requestKey="scene")["revision"]
    job = c("build.create", revision=revision, requestKey="build")["id"]
    build = c("job.wait", job=job, timeoutMs=90000)
    assert build["state"] == "succeeded", build
    return dict(build=build["result"]["build"], session=c.session, track=track, initial=actors)


def verify(c, proof, out):
    run = c("run.start", build=proof["build"], requestKey="start")["run"]
    proof.update(run=run, frames={})
    t = 0
    for goal in (18, 46, 90):
        step = c("run.step", run=run, expectedTick=t, ticks=goal-t, requestKey=f"step-{goal}")
        t = goal
        inspected = c("play.inspect", run=run)
        rows = {}
        for id in proof["initial"]:
            row = c("play.actors", run=run, id=id)["rows"][0]
            rows[id] = {k: row[k] for k in ("translation", "rotation", "clip", "seconds", "movement", "grounded") if k in row}
        proof["frames"][str(t)] = dict(state=inspected["state"], rows=rows, digest=step["digest"])
        (out / "motion.json").write_text(json.dumps(proof, indent=2))
        if t == 46:
            save = c("run.snapshot", run=run, expectedTick=t, requestKey="save")
    current = proof["frames"]["90"]
    a, b = (current["state"][id] for id in ("clear", "blocked"))
    assert abs(a["x"] - 2.4) < .0001 and abs(a["z"]) < .0001 and a["stops"] == 0, a
    assert abs(b["z"] - 2.4) < .0001 and abs(b["x"]) < .0001 and b["stops"] > 30, b
    assert a["cues"] == b["cues"] and [v["name"] for v in a["cues"]] == ["left", "right"]
    assert 66 <= a["ended"] == b["ended"] <= 70
    assert all(v["clip"] == "idle" and v["grounded"] for v in current["rows"].values())
    assert math.dist(current["rows"]["clear"]["translation"], [-.4, .75, .5]) < .005
    assert math.dist(current["rows"]["blocked"]["translation"], [.75, .75, -.95]) < .005
    held = proof["frames"]["46"]
    assert held["rows"]["blocked"]["movement"]["blocked"]
    assert all(v["clip"] == "walk" for v in held["rows"].values())
    rewind = c("run.restore", run=run, expectedTick=90, snapshot=save["snapshot"], requestKey="restore")
    assert rewind["digest"] == held["digest"]
    repeated = c("run.step", run=run, expectedTick=46, ticks=44, requestKey="repeat")
    assert repeated["digest"] == current["digest"]
    assert c("play.inspect", run=run)["state"] == current["state"]
    proof.update(restore=rewind["digest"], replay=repeated["digest"])
    branch = c("run.fork", run=run, tick=46, expectedTick=90, requestKey="branch")["run"]
    c("run.input", run=branch, command=dict(id="restart", action="input", input={"restart": 1}),
      expectedTick=46, requestKey="restart")
    restarted = c("run.step", run=branch, expectedTick=46, ticks=74, requestKey="repeat-action")
    again = c("play.inspect", run=branch)["state"]
    proof.update(restart=again, branch=branch, restartedDigest=restarted["digest"])
    (out / "motion.json").write_text(json.dumps(proof, indent=2))
    requested = 2.4 * (1 + held["rows"]["clear"]["seconds"] / 1.1)
    for id, axis in (("clear", "x"), ("blocked", "z")):
        # A restarted action skips the intervening samples. It cannot
        # generate backwards travel or replay the skipped contact cues.
        assert abs(again[id][axis] - requested) < .0001, (again[id], requested)
        assert [m["name"] for m in again[id]["cues"]] == ["left", "right"] * 2
    assert c("play.inspect", run=run)["state"] == current["state"]
    new_position = c("play.actors", run=branch, id="clear")["rows"][0]["translation"]
    assert abs(new_position[0] - (proof["initial"]["clear"][0] + requested)) < .001
    print("Sweeps and replay", current["state"], flush=True)


def capture(c, proof, out):
    before = c("run.inspect", run=proof["run"])
    frame = proof["frames"]["46"]
    shot = c("view.diagnose", run=proof["run"], build=proof["build"], tick=46, entity="blocked",
             width=640, height=400, passes=["color", "ids", "velocity"], overlays=["skeleton", "colliders"],
             camera=dict(eye=[2.7, 2.6, 4.55], target=[-.15, .84, 0], fov=36,
                         sun=[.68, 1, .72], fog=.002, strength=4.15, exposure=1.13), requestKey="sweep")
    assert shot["verdict"] == "pass" and all(shot["unchanged"].values())
    assert shot["frameStamp"]["digest"] == frame["digest"]
    evidence = shot["evidence"]
    records = {}
    for id, native in frame["rows"].items():
        row = c("view.records", evidence=evidence, table="visuals", query=id)["rows"][0]
        assert row["id"] == id and row["locomotion"]["decision"]["clip"] == native["clip"]
        assert math.dist(row["world"][12:15], native["translation"]) < .0001, row
        records[id] = row
    proof.update(readback=records, stamp=shot["frameStamp"])
    (out / "motion.json").write_text(json.dumps(proof, indent=2))
    for layer in ("presented", "context-colliders", "context-skeleton"):
        (out / f"{layer}.png").write_bytes(binary(c, shot["captures"][layer]))
    event = c("view.diagnose", run=proof["branch"], build=proof["build"], tick=120, entity="clear",
              width=512, height=320, passes=["color", "ids"],
              camera=dict(eye=[3.25, 2.4, 4.55], target=[1, .85, 0], fov=37), requestKey="branch-seek")
    assert event["verdict"] == "pass" and all(event["unchanged"].values())
    assert event["frameStamp"]["digest"] == proof["restartedDigest"]
    clear = c("view.records", evidence=event["evidence"], table="visuals", query="clear")["rows"][0]
    predicted = proof["initial"]["clear"][0] + proof["restart"]["clear"]["x"]
    assert abs(clear["world"][12] - predicted) < .001
    proof.update(branchStamp=event["frameStamp"], branchPosition=clear["world"][12:15])
    (out / "motion.json").write_text(json.dumps(proof, indent=2))
    assert c("run.inspect", run=proof["run"]) == before


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--native-only", action="store_true")
    parser.add_argument("--capture-only", action="store_true")
    args = parser.parse_args()
    out = args.out.resolve() if args.out else Path(tempfile.mkdtemp(dir=root / "target", prefix="action-"))
    out.mkdir(exist_ok=True, parents=True)
    c = Client(args.engine.resolve(), out / "state")
    c.env.pop("ENGINE_SOCKET", None)
    if args.capture_only:
        proof = json.loads((out / "motion.json").read_text())
        c.session = proof["session"]
    else:
        proof = generate(c, out)
        verify(c, proof, out)
    if not args.native_only:
        capture(c, proof, out)
    print("Root action verified", proof["build"], out)


if __name__ == "__main__":
    main()
