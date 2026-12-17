"""Check an installed toolkit, immutable document edits and indexed simulation."""
import argparse
from pathlib import Path
import os

from materials import check, equivalent, recipe
from verify import ROOT, add, guestbuild, verify_sdk


class Author:
    def __init__(self, p):
        self.p = p
        self.lock = p.call("plugin.package.list")["lock"]["cloth"]["sha256"]
        discovery = p.call("plugin.tools", id="cloth")
        rows = discovery["rows"]
        self.tools = {row["method"]: row["mcp"] for row in rows}
        assert set(self.tools) == {"describe", "create", "edit", "validate", "compile", "load"}
        assert all(row["sha256"] == self.lock and row["mcp"] == "pkg_cloth__" + row["method"]
                   for row in rows)
        self.costs = []
        self.rejected = []

    def read(self, result, name):
        item = result["files"][name]
        value = self.p.call("artifact.read", id=item["id"])
        assert value["encoding"] == "json" and value["digest"] == item["digest"]
        return value["data"]

    def invoke(self, method, args, document=None, reject=None):
        files = [dict(id="source", document=document)] if document else []
        key = "recipe-" + str(len(self.rejected) + len(self.costs))
        info = self.p.call("plugin.cook", id="cloth", method=method, args=args, files=files,
                           sha256=self.lock, requestKey=key, reject=reject)
        if reject:
            self.rejected.append(info["message"])
            return
        assert info["sha256"] == self.lock and info["method"] == method
        self.costs.append(dict(method=method, **info["cost"]))
        return info

    def payload(self, item):
        return {name: self.read(item, name) for name in ("records", "ids")}

    def apply(self, plan, label):
        dry = self.p.call("plugin.apply", dryRun=True, **plan)
        assert dry["dryRun"] and dry["changes"] > 0
        assert all(x["path"].startswith("/documents") for x in dry["diff"]), dry
        assert self.p.call("session.attach")["revision"] == plan["base"]
        rev = self.p.call("plugin.apply", **plan, requestKey=label)["revision"]
        doc = self.p.call("plugin.documents", id="cloth", document=plan["document"])
        assert doc["revision"] == rev and doc["rows"][0]["release"] == self.lock
        return rev, doc["rows"][0]


def recipes(author):
    p = author.p
    assert author.invoke("describe", {})["report"]["version"] == 1
    source = (ROOT / "examples/material-plan.psy").read_text()
    document = "asymmetric"
    data = p.call("script.run", source=source, input=dict(recipe=recipe("fan"), document=document),
                  requestKey="design")["result"]
    assert data["preview"]["dryRun"] and data["made"]["sha256"] == author.lock
    made = data["made"]
    author.costs.append(dict(method="create", **made["cost"]))
    revision, doc = author.apply(data["plan"], "create-cloth")
    assert doc["value"] == author.read(made, "source")
    validation = author.invoke("validate", {}, document)
    assert validation["report"] == made["report"]
    original = author.payload(made)
    digest = validation["report"]["sourceSha256"]
    maps = [dict(property="bend", edgeGroup="crease", value=0)]
    patch = dict(maps=maps)
    author.invoke("edit", dict(expected="0"*64, patch=patch), document, "source changed")
    author.invoke("create", dict(**recipe("fold"), maps=[
        dict(property="bend", edgeGroup="hem", value=0)]), reject="no matching")
    author.invoke("create", dict(**recipe("fold"), maps=[
        dict(property="warp", group="tip", value=0)]), reject="no matching")
    assert p.call("session.attach")["revision"] == revision
    updated = author.invoke("edit", dict(expected=digest, patch=patch), document)
    plan = dict(base=revision, id="cloth", document=document, expected=doc["digest"],
                invocation=updated["invocation"]["id"], source=updated["files"]["source"]["id"])
    change, changed = author.apply(plan, "bend-cloth")
    assert changed["digest"] != doc["digest"] and changed["value"]["maps"] == maps
    painted = author.invoke("compile", {}, document)
    assert painted["report"] == updated["report"]
    assert painted["report"]["binding"] == made["report"]["binding"]
    assert painted["report"]["assetSha256"] != made["report"]["assetSha256"]
    resolved = author.payload(painted)
    assert resolved == author.payload(updated)
    probe = p.call("plugin.run", **author.read(painted, "probe"))["report"]
    assert probe["tick"] == 3 and probe["methods"][0]["result"]["ready"]
    wind = author.invoke("load", {"wind":[0, 0, 6]}, document)["report"]["load"]
    assert wind["firstTick60HzN"][2] > 0
    results = dict(fan=equivalent(p, "fan", original, resolved))
    for kind in ("fold", "perforated", "stitched", "annulus"):
        plain = author.invoke("create", recipe(kind))
        coloured = author.invoke("create", dict(**recipe(kind), maps=maps))
        results[kind] = equivalent(p, kind, author.payload(plain), author.payload(coloured))
    assert p.call("session.attach")["revision"] == change
    report = dict(methods=author.tools, costs=author.costs, refused=author.rejected, results=results,
                  documents=[doc["digest"], changed["digest"]], pressureN=wind["firstTick60HzN"])
    return change, report, original


def stage(p, revision, panel):
    from grouped import style
    groups = panel["ids"]["edgeGroups"]
    state = dict(crease=groups["crease"], hem=groups["hem"], refused=False, edited=False,
                 active=True, work=0)
    play = dict(state=state, sdk=dict(version=1, actorView="none"),
                controls=dict(move=False, look=False,
                              actions=[dict(id="toggle", key="KeyT", label="Toggle fabric")]))
    ops = [dict(op="game.set", field="rules", value="game"),
           *[dict(op="game.set", field="play." + k, value=v) for k, v in play.items()],
           dict(op="terrain.configure", value=dict(form="flat", water="dry")),
           dict(op="script.set", id="game", source=(ROOT / "examples/material-game.psy").read_text())]
    legacy = dict(Fabric=dict(width=.85, height=1., tint=[.72, .07, .025],
                              wind=[1, 0, 3], terrain=False, climate=[0, 0, 0]))
    for name, x, data in [("panel", 0, panel["records"]), ("banner", -1.25, legacy),
                          ("drape", 1.3, dict(Garment=style(3, 1)))]:
        ops.append(dict(op="create", id=name, at=[x, 3, 0], components=dict(Extensions={"cloth":data})))
    return p.call("scene.patch", base=revision, ops=ops, requestKey="display")["revision"]


QUERIES = [dict(plugin="cloth", method=name, args=dict(target="panel"))
           for name in ("budget", "inspect", "contacts", "nodes")]


def replay(p, revision):
    run = p.call("run.start", revision=revision, seat=0, requestKey="play-material")["run"]

    def advance(start, end, label):
        result = p.call("run.step", run=run, expectedTick=start, ticks=end-start, requestKey=label)
        plain = p.call("play.inspect", run=run)
        info = p.call("play.inspect", run=run, extensionQueries=QUERIES)
        queries = info["extensionQueries"]
        assert result["tick"] == info["tick"] == queries["tick"] == end
        assert info["digest"] == result["digest"] == plain["digest"]
        assert info["state"]["refused"] and info["state"]["edited"]
        assert all(row["tick"] == row["value"]["tick"] == end for row in queries["rows"])
        assert queries["rows"][0]["value"]["renderVertices"] == 12
        return dict(digest=info["digest"], reserved=queries["reservedFuel"],
                    fuel=sum(row["cost"]["fuel"] for row in queries["rows"]),
                    deformation=info["extensions"]["cloth"]["channels"]["deformation"]["revision"])

    begin = advance(0, 4, "initial")
    sample = p.call("run.snapshot", run=run, expectedTick=4, requestKey="save-crease")["snapshot"]
    reject = p.call("play.inspect", run=run, extensionQueries=[
        dict(plugin="cloth", method="setMaterial", args=dict(target="panel", property=1, value=.35, region=0))],
        reject="is a command")
    assert begin["digest"] == p.call("play.inspect", run=run)["digest"]
    end = advance(4, 12, "end")
    p.call("run.restore", run=run, snapshot=sample, expectedTick=12, requestKey="resume-crease")
    assert end == advance(4, 12, "resumed")
    p.call("run.seek", run=run, expectedTick=12, tick=0, requestKey="seek-crease")
    assert end == advance(0, 12, "sought")
    return dict(begin=begin, end=end, restored=True, sought=True, refusal=reject["message"])


def browser(p, revision, folder):
    """Exercise all three draw counts on one running development instance."""
    import base64
    import hashlib
    job = p.call("build.create", revision=revision, requestKey="build")
    while True:
        result = p.call("job.wait", job=job["id"], timeoutMs=270000)
        if result["state"] not in ("queued", "pending", "running"):
            break
    assert result["state"] == "succeeded", result
    build = result["build"]
    p.call("build.verify", build=build)
    instance = p.call("runtime.open", build=build, width=640, height=400, controls=True,
                      requestKey="runtime")["instance"]
    samples = []
    try:
        reader = p.call("runtime.attach", instance=instance, requestKey="initial")["attachment"]
        control = p.call("runtime.attach", instance=instance, access="control",
                         requestKey="player")["attachment"]
        for i, action in enumerate(("Enter", "KeyT", "KeyT")):
            p.call("runtime.input", attachment=control, requestKey=f"input-{i}",
                   actions=[dict(type="press", key=action), dict(type="wait", ms=300)])
            if i == 2:
                reader = p.call("runtime.attach", instance=instance, requestKey="resume")["attachment"]
            shot = p.call("runtime.capture", attachment=reader,
                          parts=["renderer", "passes", "gameplay"], extensionQueries=QUERIES,
                          requestKey=f"capture-{i}")
            stamp = shot["stamp"]
            tick = stamp["tick"]
            graph = shot["renderer"]["extensions"]
            queries = shot["extensionQueries"]
            assert shot["instance"] == instance and shot["build"] == build
            assert graph["frame"] == stamp["gpuFrame"]
            assert graph["tick"] == queries["tick"] == shot["gameplay"]["tick"] == tick
            active = i != 1
            assert queries["rows"][0]["value"]["active"] == active
            state = shot["gameplay"]["state"]
            assert state["refused"] and state["edited"] and state["active"] == active
            package, = graph["packages"]
            draws = [row for row in package["passes"] if row["stage"] == "draw"]
            assert [d["name"] for d in draws] == [
                "plugin.cloth.fabricDraw", "plugin.cloth.surfaceDraw", "plugin.cloth.garmentDraw"]
            assert [d["submittedInstances"] for d in draws] == [1, int(active), 1]
            assert [d["executed"] for d in draws] == [True, active, True]
            assert [d["instanceRows"]["stride"] for d in draws] == [1856, 4, 144]
            assert draws[1]["submittedVertices"] == (96 if active else 0)
            assert all(d["ignoredTailBytes"] == 0 for d in draws)
            reference = shot["artifact"]
            image = folder / f"cloth-{i}.png"
            with image.open("wb") as sink:
                offset = 0
                while offset is not None:
                    part = p.call("artifact.read", id=reference["id"], offset=offset, bytes=262144)
                    sink.write(base64.b64decode(part["data"], validate=True))
                    offset = part["next"]
            samples.append(dict(stamp=stamp, state=state, draws=draws, image=image.name,
                                vertices=sum(row["vertices"] * row["submittedInstances"] for row in draws),
                                sha256=hashlib.sha256(image.read_bytes()).hexdigest(),
                                budget=queries["rows"][0]["value"], shader=package["digest"]))
            if i == 1:
                p.call("runtime.detach", attachment=reader, requestKey="leave")
        assert samples[0]["stamp"]["tick"] < samples[1]["stamp"]["tick"] < samples[2]["stamp"]["tick"]
        return dict(build=build, instance=instance, reattached=True, samples=samples)
    finally:
        p.call("runtime.close", instance=instance, requestKey="finish")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    parser.add_argument("--expect", default=os.environ.get("PIN"))
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    folder = args.out.resolve()
    if folder.exists() or ROOT in folder.parents:
        parser.error("Use a fresh output directory outside the package.")
    folder.mkdir(parents=True)
    home = Path(os.environ["ENGINE_HOME"])
    kit = verify_sdk(home, args.expect)
    with guestbuild.sandbox() as p:
        add(p, p.base, "install")
        author = Author(p)
        result = dict(sdk=kit, lock=author.lock, materials=check(p))
        revision, result["recipes"], original = recipes(author)
        for name, cooked in result["recipes"]["results"].items():
            assert cooked["nodeSha256"] == result["materials"][name]["nodeSha256"], name
        scene = stage(p, revision, original)
        result["replay"] = replay(p, scene)
        guestbuild.write(folder / "report.json", result)
        if args.browser:
            result["browser"] = browser(p, scene, folder)
            guestbuild.write(folder / "report.json", result)
        assert p.call("session.attach")["revision"] == scene
    assert verify_sdk(home, args.expect) == kit
    print(author.lock, "installed authoring and material checks passed")


if __name__ == "__main__":
    main()
