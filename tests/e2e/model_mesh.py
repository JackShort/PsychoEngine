"""Reconstruct an original skinned glTF using only CLI, MCP and Venom scripts."""
from pathlib import Path
import argparse
import base64
import json
import math
import struct
import subprocess
import tempfile

from model_morphs import crown
import sys as _sys; from pathlib import Path as _Path; _sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "plugins"))
from visual_diagnostics import Client, reject, root


def mul(a, b):
    return [sum(a[k * 4 + i] * b[j * 4 + k] for k in range(4))
            for j in range(4) for i in range(4)]


def apply(m, p):
    return [sum(m[k * 4 + i] * p[k] for k in range(3)) + m[12 + i]
            for i in range(3)]


def make_source(path):
    names = crown(path)
    d = json.loads(path.read_text())
    buffer = d["buffers"][0]
    header, payload = buffer["uri"].split(",")
    payload = bytearray(base64.b64decode(payload))

    def accessor(data, kind, count):
        payload.extend(b"\0" * ((-len(payload)) % 4))
        d["bufferViews"].append(dict(buffer=0, byteOffset=len(payload), byteLength=len(data)))
        payload.extend(data)
        d["accessors"].append(dict(bufferView=len(d["bufferViews"]) - 1, count=count,
                                   componentType=5126, type=kind))
        return len(d["accessors"]) - 1

    primitive = d["meshes"][0]["primitives"][0]
    uv = b"".join(struct.pack("<ff", i / 96, j / 24) for i in range(96) for j in range(24))
    primitive["attributes"]["TEXCOORD_0"] = accessor(uv, "VEC2", 96 * 24)
    d["nodes"][1]["translation"] = [.1, .2, .3]
    inverse = struct.pack("<16f", 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, -.1, -.2, -.3, 1)
    d["skins"][0]["inverseBindMatrices"] = accessor(inverse + inverse, "MAT4", 2)
    buffer.update(byteLength=len(payload), uri=header + "," + base64.b64encode(payload).decode())
    path.write_text(json.dumps(d))
    return names


def make_project(client, folder):
    folder = folder / "project"
    client("project.create", path=str(folder), template="blank", requestKey="create")
    opened = client("session.open", project=str(folder), requestKey="open")
    client.session = opened["session"]
    path = folder / "assets/crown.gltf"
    path.parent.mkdir(exist_ok=True)
    names = make_source(path)
    result = client("asset.import", id="crown", path="assets/crown.gltf", author="Test",
                    license="Original generated geometry", distribute=False,
                    settings=dict(visual=True, triangles=6000, coarseTriangles=420),
                    base=opened["revision"], requestKey="import")
    return names, result["revision"]


def adapters(client, initial):
    args = dict(id="crown", table="vertices", revision=initial["revision"],
                pin=initial["pin"], limit=3)
    expected = client("models.mesh", **args)
    calls = [("initialize", {}), ("tools/list", {}),
             ("tools/call", dict(name="models_mesh", arguments=dict(**args, session=client.session)))]
    lines = "".join(json.dumps(dict(id=i, jsonrpc="2.0", method=m, params=p)) + "\n"
                    for i, (m, p) in enumerate(calls))
    output = subprocess.run([client.binary, "mcp", "--tools", "models"], cwd=root, env=client.env,
                            text=True, input=lines, timeout=40, capture_output=True, check=True)
    data = {r["id"]: r["result"] for r in map(json.loads, output.stdout.splitlines()) if "result" in r}
    tool = next(t for t in data[1]["tools"] if t["name"] == "models_mesh")
    assert tool["annotations"]["readOnlyHint"]
    assert len(tool["outputSchema"]["allOf"]) == 7
    assert data[2]["structuredContent"] == expected
    source = """@deterministic
pub fn run(_s: str, _i: str) -> Result<str, str> {
    .Ok(r#"{"calls":[{"op":"models.mesh","args":"$input"},{"op":"models.mesh","args":{"id":"$input.id","table":"$input.table","lod":"$input.lod","piece":"$input.piece","limit":"$input.limit","revision":"$input.revision","pin":"$input.pin","cursor":"$calls.0.cursor"}}],"return":["$calls.0.meshId","$calls.0.rows.1.streamIndex","$last.rows.0.index"]}"#)
}
"""
    ps = client("script.run", source=source, input=args, requestKey="reader")
    assert ps["result"] == [initial["meshId"], expected["rows"][1]["streamIndex"], 3]
    return expected



def binding(client, base, origin):
    # The pose handshake has two independent selectors, asset and placement.
    reject(client, "plugin.animation.bind", "meshId changed", base=base, asset="second",
           meshId=origin["meshId"], requestKey="stale-bind")
    result = client("plugin.animation.bind", base=base, asset="crown", meshId=origin["meshId"],
                    requestKey="bind")
    created = client("scene.patch", base=result["revision"], requestKey="place", ops=[dict(
        op="create", id="bust", components=dict(Visual=dict(parts=[
            dict(kind="model", asset="second"), dict(kind="model", asset="crown")])))])
    placement = client("plugin.animation.inspect", asset="crown", entity="bust",
                       revision=created["revision"])
    row, = placement["rows"]
    assert row["part"] == "Visual.parts.1" and row["bound"] and not row["stale"]
    assert row["meshId"] == origin["meshId"] and row["rigId"] == origin["rigId"]
    assert row["assetKey"] == origin["assetKey"] and row["sourceDigest"] == origin["digest"]
    assert struct.pack("<8I", *row["meshWords"]).hex() == origin["meshId"]
    after = client("models.mesh", id="crown", table="nodes")
    assert after["meshId"] == row["meshId"] and after["rigId"] == row["rigId"]
    for name in ["entity", "asset", "part"]:
        value = 2166136261
        for b in row[name].encode():
            value = ((value ^ b) * 16777619) & 0xffffffff
        assert row[name + "Key"] == value
    return dict(assetKey=row["assetKey"], part=row["part"], partKey=row["partKey"])


def check(client, names, revision):
    before = client("project.inspect")
    first = client("models.mesh", id="crown")
    assert first["version"] == 1 and first["revision"] == revision
    token = 2166136261
    for b in b"crown":
        token = ((token ^ b) * 16777619) & 0xffffffff
    assert token == first["assetKey"]
    page = adapters(client, first)
    reject(client, "models.mesh", "mesh_changed", id="crown", pin="a" * 64)
    reject(client, "models.mesh", "cursor_expired", id="crown", table="nodes", cursor=page["cursor"])
    reject(client, "models.mesh", "cursor_expired", id="crown", table="vertices", lod="coarse",
           cursor=page["cursor"])
    reject(client, "models.mesh", "piece out of range", id="crown", piece=999)
    reject(client, "models.mesh", "Unknown argument", id="crown", clip="bloom")
    reject(client, "models.mesh", "Unknown argument", id="crown", path="../other")
    count = 0

    def fetch(table, lod="fine"):
        nonlocal count
        rows, args = [], dict(id="crown", revision=revision, pin=first["pin"],
                              table=table, lod=lod, limit=4096)
        while True:
            r = client("models.mesh", **args)
            assert r["start"] == len(rows) and r["meshId"] == first["meshId"]
            assert r["stream"] == lod and r["rigId"] == first["rigId"]
            assert r["truncated"] == bool(r["cursor"])
            rows.extend(r["rows"])
            count += 1
            if not r["truncated"]:
                assert len(rows) == r["total"] and all(i == row["index"] for i, row in enumerate(rows))
                return rows
            args["cursor"] = r["cursor"]

    nodes, joints = fetch("nodes"), fetch("joints")
    for n in nodes:
        parent = first["summary"]["correction"] if n["parent"] is None else nodes[n["parent"]]["matrix"]
        assert math.dist(mul(parent, n["local"]), n["matrix"]) < 1e-6
        assert n["poseKey"] == n["index"]
    for j in joints:
        assert j["poseKey"] == j["node"]
        assert math.dist(mul(nodes[j["node"]]["matrix"], j["inverseBind"]), j["palette"]) < 1e-6
    assert len(joints) == 2 and first["summary"]["skins"] == 1
    stats = {}
    for lod in ["coarse", "fine"]:
        piece, = fetch("pieces", lod)
        verts = fetch("vertices", lod)
        triangles = fetch("triangles", lod)
        targets = fetch("targets", lod)
        assert [t["name"] for t in targets] == names
        assert len(verts) == piece["vertices"] and len(triangles) == piece["triangles"]
        assert len({tuple(v["uv"]) for v in verts}) > 50
        assert len({v["streamIndex"] for v in verts}) == len(verts)
        assert any(v["weights"][1] > 0 for v in verts)
        for tri in triangles:
            assert tri["streamIndices"] == [verts[i]["streamIndex"] for i in tri["indices"]]
        pose = client("models.pose", id="crown", clip="bloom", seconds=.5, table="bones", lod=lod)
        weights = client("models.pose", id="crown", clip="bloom", seconds=.5, table="morphs")
        samples = []
        query = dict(id="crown", clip="bloom", seconds=.5, table="vertices", lod=lod,
                     revision=revision, limit=250)
        while True:
            sample = client("models.pose", **query)
            samples.extend(sample["rows"])
            if not sample["truncated"]:
                break
            query["cursor"] = sample["cursor"]
        assert len(samples) == len(verts)
        palette = [mul(b["matrix"], b["inverseBind"]) for b in pose["rows"]]
        bind = [list(v["position"]) for v in verts]
        local = [list(v["position"]) for v in verts]
        for morph in fetch("morphs", lod):
            i, t = morph["vertex"], morph["target"]
            assert verts[i]["streamIndex"] == morph["streamIndex"]
            for axis, d in enumerate(morph["position"]):
                bind[i][axis] += d * targets[t]["weight"]
                local[i][axis] += d * weights["rows"][t]["weight"]

        def skin(v, matrices, point):
            out = [0., 0., 0.]
            for joint, node, weight in zip(v["joints"], v["nodes"], v["weights"]):
                assert joints[joint]["node"] == node
                if weight:
                    for k, x in enumerate(apply(matrices[joint], point)):
                        out[k] += x * weight / 255
            return out

        rest_matrices = [j["palette"] for j in joints]
        rest_error = 0
        posed = {}
        for i, v in enumerate(verts):
            assert sum(v["weights"]) == 255
            assert abs(math.dist(v["normal"], [0, 0, 0]) - 1) < 1e-6
            assert math.dist(v["morphedPosition"], bind[i]) < 1e-6
            rest_error = max(rest_error, math.dist(v["restPosition"], skin(v, rest_matrices, bind[i])))
            posed[v["streamIndex"]] = skin(v, palette, local[i])
        error = max(math.dist(row["position"], posed[row["index"]]) for row in samples)
        assert max(rest_error, error) < 2e-6
        stats[lod] = dict(vertices=len(verts), triangles=len(triangles), restMax=rest_error,
                          posedMax=error, posedCompared=len(samples))

    assert before == client("project.inspect")
    assert first == client("models.mesh", id="crown")
    derived = client("models.prepare", base=revision, id="second", source="crown",
                     settings={"coarseTriangles": 200}, requestKey="copy")
    assert derived["revision"] != revision
    reject(client, "models.mesh", "cursor_expired", id="crown", table="vertices", cursor=page["cursor"])
    assert client("models.mesh", id="crown", revision=revision, table="vertices",
                  cursor=page["cursor"], limit=1)["start"] == 3
    reject(client, "models.mesh", "mesh_changed", id="second", pin=first["pin"])
    assert first["meshId"] != client("models.mesh", id="second")["meshId"]
    pose_binding = binding(client, derived["revision"], first)
    return dict(streams=stats, pages=count, nodes=len(nodes), joints=len(joints), morphs=len(names),
                poseBinding=pose_binding,
                meshId=first["meshId"], unchanged=True, adapters=["cli", "mcp", "venom"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--engine", type=Path, default=root / "target/release/engine")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="mesh-api-", dir=root / "target") as folder:
        client = Client(args.engine.resolve(), Path(folder) / "state")
        report = check(client, *make_project(client, Path(folder)))
        print(json.dumps(report, indent=2))
