"""No browser, downloads or existing project. Exercise the public branch adoption example."""
import argparse
import json
from pathlib import Path
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from author import Client, root


def run(engine, tmp):
    project = tmp / "example"
    c = Client(engine, tmp / "state")
    c("project.create", path=str(project), template="blank", requestKey="create")
    main = c("session.open", project=str(project), branch="main", requestKey="main")
    private = c("session.open", project=str(project), requestKey="private")
    script = (root / "examples/programs/model-lod.psy").read_text()
    defaults = dict(coarseTriangles=240, maxStreamBytes=64000,
                    maxAddedStretch=0.01, maxSilhouetteError=0.20)
    requests = [dict(id="paint"), dict(id="other"), dict(id="tooSmall", maxStreamBytes=1),
                dict(id="ready", coarseTriangles=2000), dict(id="animated")]

    def submit(key, data):
        return c("script.run", source=script, input=data, requestKey=key)["result"]

    def reject(key, data, message):
        before = c("session.attach")["revision"]
        try:
            submit(key, data)
        except RuntimeError as error:
            assert message in str(error), str(error)[:500]
        else:
            raise AssertionError(f"accepted {key}")
        assert c("session.attach")["revision"] == before

    c.session = main["session"]
    reject("main-denied", dict(base=main["revision"], assets=requests, apply=True), "private")
    c.session = private["session"]
    base = private["revision"]
    for index, row in enumerate(requests):
        settings = dict(triangles=2000, coarseTriangles=2000)
        if row["id"] == "animated":
            settings["rig"] = dict(type="chain", segments=3, testPose=True)
        geometry = dict(parts=[
            dict(kind="sphere", segments=32, translation=[-0.4, 0, 0], color="#208040"),
            dict(kind="box", translation=[0.6, 0, 0], color="#403020")
        ])
        base = c("models.prepare", base=base, id=row["id"], geometry=geometry,
                 settings=settings, author="Engine tests", license="Private test geometry",
                 distribute=index != 1, requestKey="source-" + row["id"])["revision"]
    ops = [dict(op="create", id="subject-" + row["id"],
                components={"Transform": {"translation": [i * 3, 0, 0]},
                            "Visual": {"kind": "model", "asset": row["id"]}})
           for i, row in enumerate(requests)]
    base = c("scene.patch", base=base, ops=ops, requestKey="scene")["revision"]
    inspect = lambda key, rev: c("asset.inspect", id=key, revision=rev, verify=True)
    sources = {row["id"]: inspect(row["id"], base) for row in requests}
    request = dict(base=base, defaults=defaults, assets=requests)
    preview = submit("preview", request)
    assert preview["revision"] == c("session.attach")["revision"] == base
    assert [row["status"] for row in preview["rows"]] == [
        "recommended", "recommended", "noFit", "alreadyFits", "unsupported"]
    assert submit("preview", request) == preview
    assert submit("noop", dict(request, apply=True, assets=requests[2:]))["revision"] == base
    reject("duplicate", dict(request, apply=True, assets=[requests[0]] * 2), "distinct")
    reject("stale", dict(request, base=private["revision"], apply=True), "Pin base")
    reject("limit", dict(request, apply=True, assets=[requests[0]] * 16), "128-call")
    reject("bad-last", dict(request, apply=True, assets=[requests[0],
           dict(requests[1], expectedDigest="0" * 64)]), "Preview changed")

    # Prevent an intervening recook from silently changing a reviewed result.
    pinned = []
    for requested, measured in zip(requests, preview["rows"]):
        pin = dict(requested, sourceDigest=measured["sourceDigest"])
        if "expectedDigest" in measured:
            pin["expectedDigest"] = measured["expectedDigest"]
        pinned.append(pin)
    adopt = dict(request, apply=True, assets=pinned)
    out = submit("accept", adopt)
    assert submit("accept", adopt) == out
    assert out["branch"] == private["branch"] and out["changed"] == 2
    assert [row["status"] for row in out["rows"]] == [
        "adopted", "adopted", "noFit", "alreadyFits", "unsupported"]
    assert out["deliverable"] is False
    head = out["revision"]
    assert head != base and head == c("session.attach")["revision"]
    assets = c("project.inspect", revision=head)["assets"]
    assert not any(key.startswith("lod-") for key in assets)
    for i, result in enumerate(out["rows"]):
        key = result["id"]
        before = sources[key]
        after = inspect(key, head)
        assert before["users"] == after["users"]
        if i >= 2:
            assert after["asset"] == before["asset"]
            continue
        assert after["asset"]["digest"] == pinned[i]["expectedDigest"]
        assert after["asset"]["distribute"] == before["asset"]["distribute"]
        assert inspect(result["archived"], head)["asset"] == before["asset"]
        assert result["proposed"]["streamBytes"] <= defaults["maxStreamBytes"]
    c.session = main["session"]
    assert c("session.attach")["revision"] == main["revision"]
    return dict(selected=len(requests), adopted=out["changed"], retained=len(requests)-out["changed"],
                pinned=True, privateBranch=True, idempotent=True, unchangedMain=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/debug/engine")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as folder:
        print(json.dumps(run(args.engine.resolve(), Path(folder)), indent=2))

