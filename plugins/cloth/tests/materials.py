"""Deterministic material edits on indexed, reduced and split surfaces."""
from collections import Counter
from pathlib import Path
import argparse
import hashlib
import json
import math
import os

from numerics import ROOT, actor, guestbuild, method, probe, prepare, sheet
from examples.yard.assets import cape, curved, net
from records import compact
from fabric import preview

CASES = ("fold", "reordered", "fan", "perforated", "stitched", "annulus", "reduced")
MAP = dict(property="bend", group="crease", value=0.)
WIND = dict(climate=[0, 0, 0], advection=0, wind=[.4, 0, 6], terrain=False)
MATERIAL = dict(preset="cotton", density=.35, bend=1.)


def fan():
    # Nonplanar irregular rim, off-centre hub and a separate UV island.
    points = [[-.45, .01, 0], [-.56, -.44, .012], [-.35, -.92, .06],
              [.04, -1.08, -.047], [.37, -.88, .01], [.58, -.32, .03],
              [.33, -.025, .04], [-.02, .035, 0], [.075, -.41, .084]]
    ids = ["nw", "w", "sw", "s", "se", "e", "ne", "n", "hub"]
    triangles = [[8, i, (i + 1) % 8] for i in range(8)]
    uv = [[(x + .6) / 1.2, (y + 1.1) / 1.2] for x, y, _ in points]
    corners = [[[uv[v][0] + int(i < 2), uv[v][1]] for v in t]
               for i, t in enumerate(triangles)]
    return dict(positions=points, ids=ids, triangles=triangles, uv=uv, cornerUV=corners,
                groups=dict(rail=["nw", "n", "ne"]),
                edgeGroups=dict(crease=[["w", "hub"], ["hub", "se"], ["e", "hub"]],
                                hem=[["sw", "s"]]))


def annulus():
    # A true hole. Six rings of sixteen vertices simultaneously reach all
    # four guest capacities (96 nodes, 160 faces, 256 links, 224 hinges).
    points, uv, faces = [], [], []
    for j in range(6):
        radius = .14 + .08 * j
        for k in range(16):
            t = math.tau * k / 16
            x, y = radius * math.cos(t), radius * math.sin(t)
            points.append([x, y - .55, .018 * math.cos(3 * t + j * .41)])
            uv.append([x / 1.1 + .5, y / 1.1 + .5])
            if j:
                a = 16 * (j - 1) + k
                b = 16 * (j - 1) + (k + 1) % 16
                faces.extend([[a, a + 16, b + 16], [a, b + 16, b]])
    return dict(positions=points, triangles=faces, uv=uv,
                ids=[f"v{x}" for x in range(96)], groups=dict(rail=["v83", "v84", "v85"]))


def recipe(kind):
    """The Wasm and offline cookers consume the same editable inputs."""
    group = "rail"
    solver = {}
    if kind in ("fold", "reordered"):
        mesh = sheet(2, 2)
        mesh["edgeGroups"]["crease"] = [["0_1", "1_1"], ["2_1", "1_1"]]
        mesh["groups"].update(fold=["0_1", "1_1", "2_1"], tip=["2_2"],
                              knot=["1_2"], heel=["0_2"])
    elif kind == "fan":
        mesh = fan()
    elif kind == "annulus":
        mesh = annulus()
        solver.update(substeps=1, iterations=1)
    elif kind == "stitched":
        mesh = curved(1, 4)
        mesh["groups"]["rail"] = [x for x in mesh["ids"] if x.endswith("_0")]
    elif kind == "perforated":
        mesh = net()
    elif kind == "reduced":
        mesh = cape()
        group = "collar"
    else:
        raise ValueError(kind)
    edge_groups = mesh.setdefault("edgeGroups", {})
    if "crease" not in edge_groups:
        pairs = Counter(tuple(sorted((v, tri[(i + 1) % 3])))
                        for tri in mesh["triangles"] for i, v in enumerate(tri))
        interior = [(mesh["ids"][a], mesh["ids"][b]) for (a, b), n in pairs.items() if n == 2]
        if kind == "stitched":
            interior = [(a, b) for a, b in interior if a.startswith("p")]
        elif kind == "reduced":
            interior = interior[len(interior) // 2:len(interior) // 2 + 1]
        edge_groups["crease"] = [[b, a] if i % 2 else [a, b]
                                 for i, (a, b) in enumerate(interior)]
    return dict(mesh=mesh, material=MATERIAL, fabric=WIND, solver=solver,
                attachments=[dict(id="head", group=group)])


def offline(kind, maps=()):
    params = recipe(kind)
    mesh = params.pop("mesh")
    if kind == "reduced":
        params["simulation"] = dict(triangles=122)
    cfg = prepare(mesh, maps=maps, **params)
    if kind == "reordered":
        # Preserve directions and attributes as entire link records.
        s, t = cfg["records"]["Surface"], cfg["records"]["Textile"]
        n = s["edges"]
        rows = list(zip(s["links"][:2*n:2], s["links"][1:2*n:2]))
        s["links"][:2*n] = [v for row in reversed(rows) for v in row]
        for row, field in [(s, "directions"), (t, "edgeGroup"), (t, "compliance"), (t, "grain")]:
            row[field][:n] = row[field][:n][::-1]
    if kind in ("fold", "fan"):
        cfg["records"] = compact(cfg["records"])
    return cfg


def edit(tick, asset, selector, prop, value):
    names = asset["ids"]
    key = selector if isinstance(selector, int) else (names["groups"] | names["edgeGroups"])[selector]
    return method(tick, "setMaterial", region=key, property=prop, value=value)


def run(p, asset, calls, ticks):
    return probe(p, [actor(asset)], ticks, [*calls, method(ticks, "nodes"), method(ticks, "budget")])


def output(r):
    return r["channels"]["deformation"]["revision"]


def equivalent(p, kind, initial, cooked):
    """Require a physical effect and bit-exact agreement with the painted reference."""
    ticks = 5 if kind == "annulus" else 12
    other = []
    if kind == "stitched":
        other.append(method(3, "cut", first=2, last=2, seam=initial["ids"]["seams"]["curved"]))
        other.append(method(ticks, "events"))
    untreated = run(p, initial, other, ticks)
    expected = run(p, cooked, other, ticks)
    edited = run(p, initial, [edit(1, initial, "crease", 8, 0.), *other], ticks)
    accepted = dict(accepted=True, changed=1, recook=False)
    assert edited["observed"][0] == accepted, kind
    assert edited["observed"][1:] == expected["observed"], kind
    assert output(edited) == output(expected) != output(untreated), kind
    before = untreated["observed"][-2]
    after = edited["observed"][-2]
    change = max(map(math.dist, before["positions"], after["positions"]))
    assert change > 1e-7 and after["tick"] == ticks - 1, (kind, change)
    if kind == "stitched":
        events = edited["observed"][-3]
        assert events["count"] == 1 and events["segments"][0] == 2
    if kind == "fold":
        vertices = run(p, initial, [edit(1, initial, "fold", 8, 0.)], ticks)
        assert vertices["observed"] == edited["observed"] and output(vertices) == output(edited)
    s = initial["records"].get("Surface", initial["records"].get("MiniSurface"))
    r = initial["records"].get("Render", initial["records"].get("MiniRender"))
    if kind == "annulus":
        assert (s["vertices"], s["triangles"], s["edges"], s["bends"]) == (96, 160, 256, 224)
    if kind in ("fan", "reduced"):
        assert r["vertices"] > s["vertices"]
    return dict(nodes=s["vertices"], triangles=s["triangles"], links=s["edges"], hinges=s["bends"],
                renderVertices=r["vertices"], sampleTick=ticks - 1, differenceFromBlankM=change,
                deformation=output(edited), nodeSha256=hashlib.sha256(
                    json.dumps(after, sort_keys=True, separators=(",", ":")).encode()).hexdigest(),
                state=edited["stateDigest"], methodFuel=edited["methods"][0]["cost"]["fuel"],
                hookFuel=edited["peak"])


def refusals(p):
    obj = offline("fold")
    # Three singleton groups cannot induce a link or hinge. The hem is all boundary.
    missing = [(v, i) for v in ("knot", "tip", "heel") for i in (5, 6, 7, 9, 8)] + [("hem", 8)]
    bad = [edit(i + 1, obj, g, k, .2) for i, (g, k) in enumerate(missing)]
    density = edit(17, obj, 0, 1, .75)
    blank = run(p, obj, [], 18)
    empty = run(p, obj, bad, 18)
    recovered = run(p, obj, [*bad, density], 18)
    valid = run(p, obj, [density], 18)
    reject = dict(accepted=False, changed=0, recook=False)
    assert empty["observed"][:-2] == [reject] * 16
    assert empty["stateDigest"] == blank["stateDigest"] and output(empty) == output(blank)
    assert recovered["stateDigest"] == valid["stateDigest"] and output(recovered) == output(valid)
    assert recovered["observed"][-3]["accepted"] and abs(recovered["observed"][-1]["mass"] - .75) < 1e-6
    incompatible = run(p, obj, [edit(k, obj, "hem", k, .03) for k in (1, 2, 3, 4)]
                       + [edit(5, obj, 11, 1, .3)], 7)
    assert incompatible["observed"][:-2] == [reject] * 5
    tri = prepare(dict(positions=[[0, 0, 0], [0, -1, 0], [1, 0, 0]], triangles=[[0, 1, 2]]))
    assert run(p, tri, [edit(1, tri, 0, 8, .01)], 2)["observed"][0] == reject
    mesh = recipe("fold")["mesh"]
    for select in (dict(group="hem"), dict(group="tip"), dict(expression="0")):
        result = preview(mesh, maps=[dict(property="bend", value=0., **select)])
        assert not result["ok"] and result["error"]["code"] == "material.empty", result
        assert result["error"]["domain"] == "hinge" and result["error"]["selected"] == 0
    return dict(emptyBeforeValid=16, incompatibleOrUnknown=5, globalNoHinges=1,
                offlineEmpty=3, densityKg=recovered["observed"][-1]["mass"],
                blankState=blank["stateDigest"], validState=valid["stateDigest"])


def check(p):
    before = p.call("session.attach")["revision"]
    report = {}
    for kind in CASES:
        original, painted = offline(kind), offline(kind, [MAP])
        result = equivalent(p, kind, original, painted)
        result["selected"] = painted["report"]["maps"][0]["selected"]
        if kind == "annulus":
            assert result["selected"] == 224
        report[kind] = result
    report["refusals"] = refusals(p)
    assert p.call("session.attach")["revision"] == before
    return report
