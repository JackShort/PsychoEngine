"""Exercise native geometry through CLI, authoring Psychoscript and MCP."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


def smoke(binary, scratch):
    project = scratch / "walk"
    env = dict(os.environ, ENGINE_STATE=str(scratch / "sessions"))
    env.pop("ENGINE_SOCKET", None)
    session = None

    def call(name, expect_error=False, **params):
        if session and name not in ("search", "guide", "describe", "schema.list"):
            params["session"] = session
        proc = subprocess.run([binary, name, json.dumps(params)],
                              text=True, capture_output=True, env=env, timeout=70)
        reply = json.loads(proc.stdout)
        assert (proc.returncode != 0) == expect_error, (name, str(reply)[:500])
        return reply

    created = call("project.create", template="blank", path=str(project), requestKey="init")
    opened = call("session.open", project=str(project), requestKey="open")
    session = opened["session"]
    base = created["revision"]
    assert opened["revision"] == base
    profile = [[-1, 0], [0, 0.03], [1, 0]]
    curve = {"kind": "catmullRom", "points": [[-5, 0.2, 1], [0, 0.2, 0], [5, 0.2, 1]],
             "conform": True, "widths": [1, 1.25, 1]}
    sweep = {"curve": curve, "segments": 32, "profile": profile, "lods": [16, 8]}
    recipe = {"sweep": sweep, "collision": True, "collisionLod": 1,
              "appearance": {"color": "#876544"}}
    commands = call("search", query="geometry.sweep")
    assert any(m["name"] == "geometry.sweep" for m in commands["matches"])
    page = call("geometry.curve", items=[{"curve": curve}] * 3, limit=2)
    assert page["truncated"] and len(page["rows"]) == 2
    last = call("geometry.curve", items=[{"curve": curve}] * 3, cursor=page["cursor"])
    assert len(last["rows"]) == 1 and not last["truncated"]
    call("geometry.curve", items=[{"curve": curve}], cursor=page["cursor"], expect_error=True)

    script = """
    const sweep=ctx.input.sweep
    const curves = await call("geometry.curve", {
      items: [{curve:sweep.curve, sampling:{fractions:[0,0.5,1]}}]
    })
    const body = await call("geometry.sweep", {items:[sweep], buffers:true})
    const mesh = body.rows[0].levels[0].mesh
    const result = await call("geometry.generate", {
      base:ctx.revision, id:"walk", recipe:ctx.input, requestKey:"trail"
    })
    return {
      revision:result.revision, sample:curves.rows[0].samples[1],
      mesh:result.details.info, uv:mesh.uv.map(p => p[1])
    }
    """
    request = dict(source=script, input=recipe, requestKey="make")
    built = call("script.run", **request)
    assert call("script.run", **request) == built
    data = built["result"]
    base = data["revision"]
    assert abs(data["sample"]["position"][0]) < 1e-4
    assert data["mesh"]["collisionLod"] == 1
    assert [v["triangles"] for v in data["mesh"]["levels"]] == [128, 64, 32]
    assert data["uv"] == sorted(data["uv"])
    assert all(data["uv"][j+3] > data["uv"][j] for j in range(0, 96, 3))
    stored = call("geometry.inspect", id="walk", source=True)
    assert stored["recipe"] == recipe
    assert not stored["overrides"] and not stored["suppressed"]
    window = call("geometry.sweep", items=[sweep],
                  slice={"level": 0, "vertexOffset": 12, "triangleOffset": 5, "limit": 4})
    chunk = window["rows"][0]["levels"][0]["slice"]
    assert [v[1] for v in chunk["uv"]] == data["uv"][12:16]
    assert chunk["nextVertex"] == 16 and chunk["nextTriangle"] == 9
    assert call("project.validate")["verdict"] == "pass"

    with subprocess.Popen([binary, "mcp", "--tools", "geometry"], env=env, text=True,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        def rpc(method, args, index=None):
            body = {"jsonrpc": "2.0", "method": method, "params": args}
            if index is not None:
                body["id"] = index
            print(json.dumps(body), file=proc.stdin, flush=True)
            if index is not None:
                return json.loads(proc.stdout.readline())["result"]

        rpc("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                           "clientInfo": {"name": "geometry", "version": "1"}}, 1)
        rpc("notifications/initialized", {})
        names = [tool["name"] for tool in rpc("tools/list", {}, 2)["tools"]]
        assert "geometry_curve" in names and "geometry_generate" in names
        out = rpc("tools/call", {"name": "geometry_inspect",
                                 "arguments": {"session": session, "id": "walk", "source": True}}, 3)
        assert out["structuredContent"] == stored
        proc.stdin.close()
        assert proc.wait(10) == 0
    square = {"outer": [[-5,-5],[5,-5],[5,5],[-5,5]]}
    inner = {"outer": [[-1,-1],[1,-1],[1,1],[-1,1]]}
    cut = call("geometry.polygon", items=[{"op":"subtract", "regions":[square], "other":[inner]}])["rows"][0]
    assert cut["area"] == 96 and cut["holes"] == 1
    floor = {"op":"triangulate", "regions":cut["regions"], "height":0.2}
    tri = call("geometry.polygon", items=[floor], buffers=True)["rows"][0]
    assert tri["levels"][0]["area"] == 96 and tri["levels"][0]["triangles"] == 8
    neighbor = {"polygon":floor, "transform":{"translation":[25,0,0]}, "collision":True}
    setup = call("scene.patch", base=base, requestKey="setup", ops=[
        {"op":"game.set", "field":"play", "value":{}},
        {"op":"script.set", "id":"game", "source":"function step(f){return {}} return {step}"},
        {"op":"geometry.generate", "id":"yard", "recipe":neighbor},
        {"op":"set", "entity":"walk", "component":"Visual", "field":"color", "value":"#664477"}
    ])
    base = setup["revision"]
    yard = call("scene.query", id="yard")["rows"][0]
    old_ground = call("terrain.sample", points=[[25,0]])["samples"][0]
    def stage(height):
        return {"type":"brush","value":{"center":[0,0],"radius":4,"core":0.5,"add":height}}
    preview = call("geometry.layer", base=base, id="rise", input=stage(1), dryRun=True)
    assert preview["details"]["retainedOutputs"] == 1
    assert call("geometry.layers")["rows"] == []
    update = call("geometry.layer", base=base, id="rise", input=stage(1), requestKey="raise")
    base = update["revision"]
    assert update["details"]["affectedOutputs"] == 1
    assert update["details"]["outputs"][0]["id"] == "walk"
    bound = call("geometry.inspect", id="walk")
    assert bound["terrainLayers"] == ["rise"]
    assert "components.Visual.color" in bound["overrides"]
    assert bound["info"]["levels"][0]["digest"] != stored["info"]["levels"][0]["digest"]
    raised = call("geometry.sweep", items=[sweep], buffers=True)["rows"][0]["levels"][0]["mesh"]
    longitudinal = [p[1] for p in raised["uv"]]
    assert longitudinal == sorted(longitudinal)
    assert all(longitudinal[i+3] > longitudinal[i] for i in range(0,96,3))
    assert call("scene.query", id="yard")["rows"][0] == yard
    next_ground = call("terrain.sample", points=[[25,0]])["samples"][0]
    for field in ("height","normal","grade","waterDepth","onPath","walkable"):
        assert next_ground[field] == old_ground[field], (field, next_ground, old_ground)
    start = call("run.start", requestKey="collision", revision=base, seat=0)
    hits = call("physics.query", run=start["run"], query={
        "type":"ray","origin":[0,5,0],"direction":[0,-1,0],"distance":10})["hits"]
    assert hits[0]["id"] == "walk" and abs(hits[0]["point"][1] - 1.23)<0.002, hits
    assert hits[1]["id"]=="@terrain" and abs(hits[1]["point"][1]-1)<1e-4
    spatial = call("geometry.query", items=[
        {"type":"ray","origin":[0,5,0],"direction":[0,-1,0],"distance":10},
        {"type":"nearest","origin":[0,1,0],"filter":{"limit":1,"bodiesOnly":True}},
        {"type":"region","bounds":[15,-5,-6,35,5,6]}
    ])["rows"]
    assert spatial[0]["hits"] == hits
    assert spatial[1]["hits"][0]["id"] == "walk"
    assert [e["id"] for e in spatial[2]["hits"]] == ["yard"]
    sample = call("geometry.sample",items=[{"points":[[0,0],[25,0]],"overhead":3}])["rows"][0]["samples"]
    assert sample[0]["height"] == 1 and sample[0]["overhead"]["id"] == "walk"
    assert sample[1]["height"] == 0 and sample[1]["overhead"] is None
    call("run.stop", run=start["run"], expectedTick=0, requestKey="stop")
    down = call("geometry.layer", base=base,id="rise",enabled=False,requestKey="disable")
    assert call("geometry.inspect",id="walk")["info"] == stored["info"]
    assert call("scene.query",id="walk")["rows"][0]["components"]["Visual"]["color"] == "#664477"
    undone = call("revision.revert",base=down["revision"],revision=down["revision"],requestKey="restore")
    base = undone["revision"]
    assert call("geometry.inspect",id="walk")["info"] == bound["info"]
    assert call("project.validate")["verdict"] == "pass"
    checks = call("script.run", requestKey="surface", source="""
      const state = {seed:19, stream:"growth"}
      const distribution = {type:"normal", mean:5, deviation:0.25}
      const draws = await call("geometry.random", {items:[
        {state, distribution, count:6}, {state, distribution, count:2}
      ]})
      const next = await call("geometry.random", {items:[
        {state:draws.rows[1].next, distribution, count:4}
      ]})
      const floor = await call("geometry.polygon", {items:[ctx.input]})
      const nearby = await call("geometry.query", {items:[
        {type:"nearest",origin:[0,1,0],filter:{limit:1,bodiesOnly:true}}
      ]})
      const terrain = await call("geometry.sample",{items:[{points:[[0,0]]}]})
      const layers = await call("geometry.layers", {})
      return {
        same:draws.rows[0].values[5]===next.rows[0].values[3],
        area:floor.rows[0].area, id:nearby.rows[0].hits[0].id,
        height:terrain.rows[0].samples[0].height,layer:layers.rows[0].id
      }
    """, input=floor)
    assert checks["result"] == {"same": True, "area":96, "id":"walk", "height":1, "layer":"rise"}
    grove = call("script.run",requestKey="forest",source="""
      const scatter = {state:{seed:17,stream:"canopy"},bounds:[8,8,18,18],count:24,
        spacing:1.0, scale:[0.8,1.4], offset:0.5, alignNormal:true, clearance:0.2}
      const preview = await call("geometry.scatter",{items:[scatter],slice:{offset:0,limit:8}})
      const recipe = {scatter, visual:{kind:"box",size:[0.4,1,0.4]},
        body:{kind:"static",shape:{type:"box",halfExtents:[0.2,0.5,0.2]}}}
      const batch = await call("geometry.instance",{base:ctx.revision,id:"grove",recipe,requestKey:"plant"})
      return {revision:batch.revision,count:batch.details.changed,preview:preview.rows[0].accepted,
        placement:preview.rows[0].placements[0].transform,next:preview.rows[0].nextOffset}
    """)["result"]
    base = grove["revision"]
    assert grove["count"] == grove["preview"] == 24 and grove["next"] == 8, grove
    placement = call("scene.query",id="grove--0")["rows"][0]["components"]
    assert placement["Transform"]["translation"] == grove["placement"]["translation"]
    placed = call("geometry.inspect",id="grove")
    assert placed["info"]["accepted"] == 24 and not placed["overrides"]
    assert call("project.validate")["verdict"] == "pass"
    source = call("models.prepare",base=base,id="gate",geometry={"kind":"box","size":[2,2,3]},
                  author="Geometry tests",license="CC0-1.0",distribute=True,requestKey="derive")
    base = source["revision"]
    recipe = {"asset":"gate","transform":{"translation":[-10,1,0]},"settings":{"kind":"hull"}}
    reports = call("geometry.collision",items=[recipe,dict(recipe,settings={"kind":"box"})])["rows"]
    assert reports[0]["source"]["assets"][0]["digest"] == source["details"]["digest"]
    assert reports[0]["source"]["assets"][0]["license"] == "CC0-1.0"
    assert all(abs(row["volume"] - 12) < 0.01 for row in reports), reports
    assert reports[0]["queryCost"]["rays"] == 243
    assert reports[0]["shapes"][0]["shape"]["triangleCount"] == 12
    fit = call("script.run",requestKey="fitting",input=recipe,source="""
      const preview = await call("geometry.collision",{items:[ctx.input],buffers:true})
      const out = await call("geometry.fit",{base:ctx.revision,id:"solid",recipe:ctx.input,requestKey:"cook"})
      return {revision:out.revision,count:preview.rows[0].shapes[0].shape.vertices.length,
        same:out.details.info.digest===preview.rows[0].digest}
    """)["result"]
    base = fit["revision"]
    assert fit["same"] and fit["count"] == 8
    stored_collider = call("geometry.inspect",id="solid",source=True)
    assert stored_collider["recipe"] == recipe and not stored_collider["stale"]
    hit = call("geometry.query",items=[{"type":"ray","origin":[-10,4,0],"direction":[0,-1,0],"distance":8}])["rows"][0]["hits"][0]
    assert hit["id"] == "solid--0" and abs(hit["point"][1]-2) < 0.001, hit
    assert "collision:solid" in call("asset.inspect",id="gate")["users"]
    ground = call("geometry.layer",base=base,id="under",input={
        "type":"brush","value":{"center":[-10,0],"radius":2,"add":0.5}},requestKey="foundation")
    base = ground["revision"]
    assert ground["details"]["affectedOutputs"] == 1
    assert not call("geometry.inspect",id="solid")["stale"]
    run = call("run.start",requestKey="fitted-run",revision=base,seat=0)["run"]
    top = call("physics.query",run=run,query={
        "type":"ray","origin":[-10,4,0],"direction":[0,-1,0],"distance":8})["hits"]
    assert top[0]["id"] == "solid--0" and abs(top[0]["point"][1]-2)<0.001,top
    assert top[1]["id"] == "@terrain" and abs(top[1]["point"][1]-0.5)<0.001,top
    call("run.stop",run=run,expectedTick=0,requestKey="stop-fitted")
    assert call("project.validate")["verdict"] == "pass"
    # Execute the guide unchanged in a clean project with its example asset.
    examples = (Path(__file__).resolve().parents[1]/"docs/geometry.md").read_text()
    delimiter = chr(96)*3
    scripts = [part.split(delimiter)[0] for part in examples.split(delimiter+"js")[1:]]
    assert len(scripts) == 3
    session = None
    guide = scratch/"guide"
    call("project.create",template="blank",path=str(guide),requestKey="guide-init")
    opened = call("session.open",project=str(guide),requestKey="guide-open")
    session = opened["session"]
    call("models.prepare",base=opened["revision"],id="gate",geometry={"kind":"box","size":[2,2,3]},
         author="Geometry tests",license="CC0-1.0",distribute=True,requestKey="derive")
    examples = [call("script.run",requestKey=f"guide-{i}",source=text)["result"]
                for i,text in enumerate(scripts)]
    assert abs(examples[0]["hit"]["point"][1] - 1.23)<0.002
    assert examples[1]["accepted"] == 24
    assert examples[2]["report"]["shapeCount"] == 1
    assert call("project.validate")["verdict"] == "pass"
    return {"revision": base, "length": data["mesh"]["length"], "instances":grove["count"],"hull":fit["count"],
            "layerCollisionY": hits[0]["point"][1], "neighborUnchanged":True, "holeArea":cut["area"],
            "meshLOD": [i["triangles"] for i in data["mesh"]["levels"]],
            "cli": True, "psychoscript": True, "mcp": True}


if __name__ == "__main__":
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", type=Path, default=root/"target/release/engine")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="geometry-", dir=root/"target") as tmp:
        print(json.dumps(smoke(args.engine.resolve(), Path(tmp)), indent=2))

