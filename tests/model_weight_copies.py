"""Verify indexed weight copies through public authoring and immutable mesh reads."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def panel(count):
    """Disconnected, one-piece indexed patches. Triangle order starts at the far corner."""
    positions, indices, uv, groups = [], [], [], []
    for i in range(count):
        base = len(positions)
        x, z = (i % 43 - 21) * 4, (i // 43 - 10) * 4
        for j in range(9):
            positions.append([(x + j % 3) / 64, j // 3, z / 64])
            # An exact coordinate tag survives both cache layout and simplification.
            u = base + j
            uv.append([(u % 256) / 256, (u // 256) / 256])
        for n in (4, 3, 1, 0):
            indices.extend(base + k for k in (n + 4, n + 3, n, n + 4, n, n + 1))
        groups.append({"piece": 0, "from": base + 4,
                       "to": [base + k for k in range(9) if k != 4]})
    geometry = dict(kind="mesh", positions=positions, indices=indices, uv=uv)
    rig = dict(type="custom", smooth=3, softness=.38, testPose=False, joints=[
        dict(name="base", position=[0, 0, 0], radius=.38),
        dict(name="link", parent="base", position=[0, 1, 0], tip=[0, 2, 0], radius=.38)])
    motion = dict(name="slide", channels=[
        dict(node="link", path="translation", times=[0, 1], values=[[0, 1, 0], [.25, 1, 0]])])
    return dict(geometry=geometry, author="Engine test", license="Original geometry", distribute=False,
                settings=dict(rig=rig, animations=[motion], triangles=count * 8,
                              coarseTriangles=count * 4)), groups


def limit_case():
    """Maximum group and destination counts in one compact public CLI request."""
    count = 8192
    positions, groups = [], []
    for k in range(count):
        base = len(positions)
        for t in range(k * 3, k * 3 + 3):
            x, y = t % 128, t // 128
            positions.extend([[x, y, 0], [x + 1, y, 0], [x, y + 1, 0]])
        groups.append({"piece": 0, "from": base + 4,
                       "to": [base + j for j in range(9) if j != 4]})
    return dict(geometry=dict(kind="mesh", positions=positions, indices=list(range(len(positions)))),
                author="Engine test", license="Original geometry", distribute=False,
                settings=dict(triangles=count * 3, coarseTriangles=count * 3,
                              rig=dict(type="chain", segments=8, smooth=0, testPose=False,
                                       weightCopies=groups)))


def prove(engine, root, limits):
    session = {}
    env = dict(os.environ, ENGINE_STATE=str(root / "state"))

    def call(command, **args):
        payload = json.dumps({**session, **args}, separators=(",", ":"))
        reply = subprocess.run([engine, command, "--args", "-"], input=payload, text=True, cwd=ROOT,
                               capture_output=True, env=env, timeout=90)
        if reply.returncode:
            raise RuntimeError(f"{command}: {reply.stdout[:1600]} {reply.stderr[:400]}")
        return json.loads(reply.stdout)

    game = root / "fixture"
    call("project.create", path=str(game), template="blank", requestKey="create")
    start = call("session.open", project=str(game), requestKey="open")
    session["session"] = start["session"]
    args, groups = panel(1)
    first = call("models.prepare", **args, base=start["revision"], id="auto", requestKey="auto")
    revision = first["revision"]
    assert "weightCopies" not in first["details"]["report"]["preparation"]["rigging"]["weights"]
    args["settings"]["rig"]["weightCopies"] = groups
    corrected = call("models.prepare", **args, id="fixed", base=revision, requestKey="fix")
    assert first["details"]["digest"] != corrected["details"]["digest"]
    weights = corrected["details"]["report"]["preparation"]["rigging"]["weights"]
    assert weights["unweighted"] == 0 and weights["quantizedSum"] == 255
    assert weights["weightCopies"]["groups"] == 1
    assert weights["weightCopies"]["destinations"] == 8

    def tag(v):
        u, w = v["uv"]
        return round(256 * u) + 256 * round(256 * w)

    def vertices(name, lod):
        mesh = call("models.mesh", id=name, table="vertices", lod=lod, piece=0)
        assert mesh["total"] == len(mesh["rows"])
        return {tag(v): (v["joints"], v["weights"]) for v in mesh["rows"]}

    before = vertices("auto", "fine")
    expected = before[4]
    assert len(before) == 9 and 1 < sum(bool(w) for w in expected[1]) <= 4
    assert len(vertices("fixed", "fine")) == len(before)
    for lod in ("fine", "coarse"):
        rows = vertices("fixed", lod)
        assert rows and all(v == expected for v in rows.values())
    stats = weights["weightCopies"]
    assert stats["changed"] == sum(v != expected for v in before.values()) > 0
    assert stats["nonzeroBefore"] == sum(sum(bool(w) for w in before[v][1]) for v in groups[0]["to"])
    assert stats["nonzeroAfter"] == 8 * sum(bool(w) for w in expected[1])

    def drift(name):
        rows = call("models.pose", id=name, lod="fine", clip="slide", seconds=1, table="vertices")["rows"]
        displacement = {tag(v): v["position"][0] - v["bind"][0] for v in rows}
        assert len(displacement) == 9
        return max(abs(dx - displacement[4]) for dx in displacement.values())

    pre, post = drift("auto"), drift("fixed")
    assert pre > .04 and post < 1e-6, (pre, post)

    job = """
      const record = await call("models.prepare",
        {...ctx.input, base:ctx.revision, requestKey:"publish-"+ctx.input.id})
      return {digest:record.details.digest, revision:record.revision,
        weights:record.details.report.preparation.rigging.weights}
    """
    replay = dict(source=job, input=dict(args, id="scripted"), requestKey="scripted")
    a = call("script.run", **replay)
    assert call("script.run", **replay) == a
    assert a["result"]["digest"] == corrected["details"]["digest"]
    assert a["result"]["weights"] == weights
    b = a["result"]["revision"]

    def reject(**bad):
        try:
            call("models.prepare", base=b, requestKey="denied", id="bad", **bad)
        except RuntimeError as err:
            assert "weightCopies" in str(err), str(err)
        else:
            raise AssertionError("chain accepted")
        assert call("session.attach")["revision"] == b

    args["settings"]["rig"]["weightCopies"] = [
        {"piece": 0, "from": 0, "to": [1]}, {"piece": 0, "from": 1, "to": [2]}]
    reject(**args)
    try:
        call("script.run", source=job, input=dict(args, id="blocked"), requestKey="blocked")
    except RuntimeError as err:
        assert "weightCopies" in str(err), str(err)
    else:
        raise AssertionError("script accepted an invalid chain")
    assert call("session.attach")["revision"] == b
    many, batch = panel(903)
    many["settings"]["rig"]["weightCopies"] = batch
    big = call("script.run", source=job, input=dict(many, id="large"), requestKey="large")["result"]
    w = big["weights"]
    report = w["weightCopies"]
    assert report["groups"] == 903 and report["destinations"] == 7224
    assert 0 < report["changed"] <= 7224
    assert w["unweighted"] == 0 and w["quantizedSum"] == 255
    assert report["unweighted"] == 0 and report["quantizedSum"] == 255
    assert w["vertices"] == sum(w["byInfluenceCount"]) == 8127
    result = dict(automatic=first["details"]["digest"], copied=corrected["details"]["digest"],
                  driftBeforeMetres=pre, driftAfterMetres=post, small=stats, batch=report)
    if limits:
        end = call("models.prepare", **limit_case(), base=big["revision"], id="limit", requestKey="limit")
        final = end["details"]["report"]["preparation"]["rigging"]["weights"]
        cap = final["weightCopies"]
        assert final["vertices"] == 73728
        assert cap["groups"] == 8192 and cap["destinations"] == 65536
        assert final["quantizedSum"] == 255 and final["unweighted"] == 0
        result["limits"] = cap
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=ROOT / "target/release/engine")
    parser.add_argument("--limits", action="store_true", help="Also cook all 65,536 destinations")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="rig-weights-") as scratch:
        print(json.dumps(prove(args.engine.resolve(), Path(scratch).resolve(), args.limits), indent=2))


if __name__ == "__main__":
    main()
