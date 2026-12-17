"""Run public gameplay typings as native Psychoscript.

Use python3 -B tests/sdk_surface.py --engine target/debug/engine.
Set TSC to the local TypeScript compiler if tsc is outside PATH.
"""
from copy import copy
import json
import os
import re
import runpy
import subprocess

from engine_fixture import fixture, ROOT


def visual_schema(public):
    reference = public("schema.describe", name="Visual")["schema"]
    assert reference == public("describe", name="component.Visual")["inputSchema"]
    assert not reference["additionalProperties"]
    fields = reference["properties"]
    assert fields["parts"]["items"] == {"$ref": "#"}
    assert fields["color"] == fields["tint"]
    binding = fields["deformation"]
    assert set(binding["required"]) == {"plugin", "stream", "meshId"}
    assert binding["additionalProperties"] is False
    assert {case["required"][0] for case in binding["anyOf"]} == {"coarse", "fine"}
    props = binding["properties"]
    for field, accepted, rejected in [
        ("plugin", "ripples.v2", "_ripples"),
        ("stream", "river_2", "river.2"),
        ("meshId", "a3" * 32, "A3" * 32),
    ]:
        pattern = props[field]["pattern"]
        assert re.fullmatch(pattern, accepted) and not re.fullmatch(pattern, rejected)
    for key in ("fine", "coarse"):
        span = props[key]
        assert set(span["required"]) == {"first", "count"}
        assert span["additionalProperties"] is False
        assert span["properties"]["count"]["minimum"] == 1
        assert span["properties"]["first"]["minimum"] == 0


def nested_visual(p):
    # A missing deformation plugin leaves the authored binding dormant.
    # This lets the public editor validate it without a GPU or live plugin.
    prism = runpy.run_path(str(ROOT / "tests/gpu-deformation.py"))["prism"]
    prism(p.root / "assets/panel.gltf")
    head = p.call("session.attach")["revision"]
    p.call("asset.import", id="panel", path="assets/panel.gltf", base=head,
           author="Engine tests", license="Generated geometry", distribute=True,
           settings={"visual": True}, requestKey="model")
    coarse = p.call("models.mesh", id="panel", lod="coarse", table="vertices", limit=1)
    binding = dict(plugin="surface", stream="sheet", meshId=coarse["meshId"],
                   coarse=dict(first=3, count=coarse["total"]))
    head = p.call("session.attach")["revision"]

    def check(value, reject=None):
        child = dict(kind="model", asset="panel", deformation=value)
        create = dict(op="create", id="panel", at=[0, 0, 0],
                      components=dict(Visual=dict(kind="group", parts=[child])))
        p.call("scene.patch", base=head, ops=[create], dryRun=True, reject=reject)

    check(binding)
    check({**binding, "coarse": None}, "coarse or fine")
    check({**binding, "coarse": dict(first=0, count=0)}, "nonempty vertex")
    check({**binding, "typo": True}, "unknown field")
    assert p.call("session.attach")["revision"] == head


def modules(public, folder):
    declarations = public("sdk.types")["declarations"]
    marker = public("describe", name="hook.onMarker")["declaration"]
    assert marker.replace("onMarker", "onMarker?") in declarations
    for method in ("read", "readMany", "change"):
        assert public("describe", name=f"gameplay.{method}")["declaration"] in declarations
    (folder / "engine.d.ts").write_text(declarations)
    (folder / "surface.ts").write_text((ROOT / "tests/fixtures/sdk-surface.ts").read_text())
    subprocess.run([
        os.environ.get("TSC", "tsc"), "--strict", "--target", "es2022", "--lib", "es2022",
        "--module", "es2022", "--moduleDetection", "legacy", "--noEmitOnError", "engine.d.ts", "surface.ts"
    ], cwd=folder, check=True)
    emitted = (folder / "surface.js").read_text()
    return emitted + "\nreturn worldModule", emitted + "\nreturn listeners"


def run(p, game, behavior):
    call = p.call
    payload = {"sample": {"type": "integer"}, "silent": {"type": "boolean"}}
    sdk = {
        "version": 1,
        "events": {"pulse": {"type": "object", "properties": payload}},
        "behaviors": {"ears": {"batch": True, "script": "ears", "hooks": ["onBatch"], "publish": ["pulse"]}}
    }
    setup = [
        dict(op="game.set", field="play", value={"state": {}, "sdk": sdk}),
        dict(op="script.set", id="ears", source=behavior),
        dict(op="script.set", id="game", source=game),
        dict(op="create", id="beacon", at=[0, 1, 0], components={
            "Driver": {"bindings": {"listen": {"module": "ears"}}},
            "Light": {"lumens": 10, "radius": 4, "color": "#ffffff"},
            "Emitter": {"kind": "embers", "color": "#ffffff", "rate": 1}})
    ]
    start = call("session.attach")["revision"]
    revision = call("scene.patch", base=start, ops=setup, requestKey="configure")["revision"]
    run_id = call("run.start", revision=revision, seat=0, requestKey="play")["run"]
    step = call("run.step", run=run_id, expectedTick=0, ticks=2, requestKey="tick")
    assert step["tick"] == 2 and not step.get("error"), step
    state = call("play.inspect", run=run_id)["state"]
    assert state["timer"] == "flash" and state["timerOwner"] == "world"
    assert state["received"] == state["due"] == 1 and state["message"] == "pulse"
    assert state["payload"] == {"sample": 800, "silent": True}, state
    actor = call("play.actors", run=run_id, id="beacon", fields=["light", "emitter"])["rows"][0]
    assert state["committed"] == [140, 37]
    assert actor["light"]["lumens"] == 140 and "spot" not in actor["light"]
    assert actor["emitter"]["rate"] == 11
    update = dict(op="script.set", id="game", source="const patchNumber = 2\n" + game)
    revision = call("scene.patch", base=revision, ops=[update], requestKey="update")["revision"]
    call("run.reload", run=run_id, expectedTick=2, revision=revision, requestKey="reload")
    final = call("play.inspect", run=run_id)["state"]
    assert final["versionPair"] == [1, 1] and final["reloaded"] == 1, final
    return final


if __name__ == "__main__":
    with fixture("sdk-surface") as (project, _):
        client = copy(project)
        client.session = None
        visual_schema(client.call)
        nested_visual(project)
        print(json.dumps(run(project, *modules(client.call, project.temp)), indent=2))

