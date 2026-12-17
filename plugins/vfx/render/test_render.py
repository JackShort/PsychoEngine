"""Offline contract tests. Browser proofs are separate and require WebGPU."""
import base64
import hashlib
import json
import math
from pathlib import Path
import struct
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import render
from render.chambers import book


class GraphTests(unittest.TestCase):
    def test_empty_policy_graph_uses_the_same_sheet_inputs_for_all_three_draws(self):
        self.assertNotIn("productVariant", render.build({"slots":render.SLOTS}))
        g = render.build({"slots":render.SLOTS}, committed_rows=True, project_inputs=True)
        rule = g["productVariant"]
        self.assertEqual((g["abi"],rule["version"],rule["product"]),(1,1,"surfaces"))
        self.assertEqual(set(rule["absent"]),{"sprite","spriteHits","spriteRaw"})
        self.assertEqual(g["shaderFiles"]["sheets"],"render/sheets.wgsl")
        self.assertNotIn("sheets",g["shaders"])
        base = (HERE/"sheets.wgsl").read_text()
        self.assertNotIn("receiverIds",base)
        self.assertNotIn("filterTable",base)
        self.assertNotIn("data",g["resources"]["surfaces"])
        for p in g["passes"]:
            if p["id"] not in rule["absent"]:
                self.assertNotEqual(p.get("shader"),"receiver")
                continue
            variant = rule["absent"][p["id"]]
            self.assertEqual(variant,dict(shader="sheets",omitBindings=["filterTable","receiverIds"]))
            self.assertEqual(p["shader"],"receiver")
            omitted = [b for b in p["bindings"] if b["name"] in variant["omitBindings"]]
            self.assertEqual([b["resource"] for b in omitted],["surfaces","@materialIds"])
            self.assertTrue(all(b["access"]=="read" for b in omitted))
            twin = next(v for v in g["passes"] if v["id"]==p["id"].replace("sprite","glow"))
            self.assertEqual([b for b in p["bindings"] if b not in omitted], twin["bindings"])

    def test_package_contract(self):
        manifest = render.build({"slots": render.SLOTS})
        self.assertEqual(manifest["abi"], 1)
        self.assertEqual(manifest["budget"], {"bytes": 491120, "vertices": 516192, "invocations": 30720})
        self.assertEqual(len(set(render.grants())), len(render.grants()))
        self.assertTrue(all(g.startswith("gpu.") for g in render.grants()))
        channels = {r["channel"]: r["bytes"] for r in manifest["resources"].values() if "channel" in r}
        self.assertEqual(channels, {"particles": 131072, "extras": 32768, "veils": 24576})
        manifest_source = json.loads((HERE.parent / "sim/manifest.json").read_bytes())
        for channel, limit in channels.items():
            self.assertEqual(manifest_source["simulation"]["channels"][channel]["maxBytes"], limit)
        self.assertEqual(manifest["resources"]["counters"]["bytes"], 384)
        self.assertEqual(len(render.COUNTERS), 16)
        self.assertEqual(len(render.RENDER_COUNTERS), 16)
        self.assertEqual(len(render.EMITTER_COUNTERS), 4)
        files = set(manifest["shaderFiles"].values())
        installed = render.build({"slots": render.SLOTS}, committed_rows=True, project_inputs=True)
        shipped = set(installed["shaderFiles"].values())
        self.assertEqual(files | shipped, {"render/" + p.name for p in HERE.glob("*.wgsl")})
        self.assertEqual(shipped - files, {"render/display.wgsl"})
        self.assertEqual(files - shipped, {"render/publish.wgsl"})
        self.assertEqual(installed["budget"]["invocations"], manifest["budget"]["invocations"] + 4096)
        self.assertEqual(installed["resources"]["fields"]["bytes"], 67584)
        self.assertEqual(installed["resources"]["looks"]["product"], "presentation")
        self.assertEqual(installed["resources"]["controls"]["bytes"],
                         manifest_source["simulation"]["channels"]["display"]["maxBytes"])
        self.assertEqual(installed["resources"]["endpoints"]["bytes"], 2048*16)
        self.assertEqual(installed["resources"]["sight"]["bytes"],
                         manifest_source["simulation"]["channels"]["sight"]["maxBytes"])
        self.assertEqual(installed["budget"]["bytes"], 1692736)
        self.assertEqual(installed["budget"]["vertices"], 2236512)
        stages = {p["id"]:p for p in installed["passes"]}
        self.assertEqual(len(stages), 25)
        self.assertEqual(installed["resources"]["surfaces"],
                         dict(bytes=576,kind="buffer",format="vec4u",product="surfaces"))
        self.assertNotIn("surfaces", manifest["resources"])
        self.assertNotIn("@materialIds", json.dumps(manifest))
        self.assertIn("textureLoad(receiverIds,pixel,0).x",installed["shaders"]["receiver"])
        for k,p in stages.items():
            bindings = {b["resource"] for b in p["bindings"]}
            for resource in ("@materialIds","surfaces"):
                self.assertEqual(resource in bindings, k in {"sprite","spriteHits","spriteRaw"})
            if "surfaces" in bindings:
                self.assertEqual(p["shader"], "receiver")
                self.assertEqual(p["lighting"], stages["sprite"]["lighting"])
        for name in ("sprite","glow","trail","radiant"):
            for suffix,depth in (("Hits","test"),("Raw","none")):
                meter = stages[name+suffix]
                self.assertEqual(meter["instanceRows"]["resource"], "sight")
                self.assertEqual(meter["depth"], depth)
                self.assertEqual(meter["blend"], "add")
                self.assertEqual(meter["shader"], stages[name]["shader"])
                self.assertEqual(meter["vertices"], stages[name]["vertices"])
                self.assertEqual(meter["instances"], stages[name]["instances"])
                self.assertEqual(meter["params"][2:], [stages[name]["params"][2], 1])
        self.assertEqual(installed["passes"][0]["id"], "generate")
        self.assertEqual(installed["passes"][1]["shader"], "display")
        self.assertIn("endpoints", [row["resource"] for row in stages["classify"]["bindings"]])
        self.assertEqual([p["id"] for p in manifest["passes"]], [
            "publish", "reset", "classify", "rank", "link", "prefix0", "prefix1", "prefix2",
            "prefix3", "light", "mesh", "veil", "sprite", "glow", "trail", "radiant"])

    def test_graph_and_bounds_at_workgroup_edges(self):
        for n in (1, 63, 64, 65, 2047, 2048):
            m = render.build({"slots": n})
            sizes = {k: r.get("bytes", r.get("capacity", 0) * 64) for k, r in m["resources"].items()}
            self.assertEqual(sum(sizes.values()) + 400 + 1200, m["budget"]["bytes"])
            self.assertEqual([p["id"] for p in m["passes"] if p.get("lighting")],
                             ["mesh", "veil", "sprite", "glow"])
            self.assertEqual(sizes["particles"], 64*n)
            self.assertEqual(sizes["ordered"], 8*n)
            self.assertEqual(sizes["bits"], 64*64*2*4)
            self.assertEqual(sizes["trails"], 64*16*4)
            available = {"@scene", "@normals"} | {
                k for k, r in m["resources"].items() if "channel" in r or "data" in r}
            vertices = 0
            invocations = 0
            for p in m["passes"]:
                self.assertIn(p["shader"], m["shaderFiles"])
                self.assertEqual(p["params"][:2], [n,16])
                names = set()
                for binding in p["bindings"]:
                    self.assertNotIn(binding["name"], names)
                    names.add(binding["name"])
                    resource = binding["resource"]
                    if binding["access"] == "read":
                        self.assertIn(resource, available)
                    else:
                        self.assertIn(resource, sizes)
                        self.assertNotIn("channel", m["resources"][resource])
                        available.add(resource)
                if p["stage"] == "draw":
                    vertices += p["vertices"] * p["instances"]
                else:
                    self.assertEqual(vertices, 0)
                    invocations += math.prod(p["workgroup"]) * math.prod(p["groups"])
                    self.assertGreaterEqual(p["groups"][0] * p["workgroup"][0], n)
            self.assertEqual(vertices, m["budget"]["vertices"])
            self.assertEqual(invocations, m["budget"]["invocations"])

    def test_slots(self):
        for layout in [None, ["slots"], {}, {"slots":32, "flags":3}] + [
                {"slots": k} for k in (-1, 0, 2049, 12., "64", True, None)]:
            with self.assertRaises(ValueError):
                render.build(layout)


TRIANGLE = [[-2.,1.,1.], [0.,0.,1.], [1.,3.,2.]]


def pages(mutate=None):
    def call(method, **params):
        assert method == "models.mesh"
        header = dict(asset="spindle", revision="r1", digest="d", meshId="m", piece=0, pin="p", version=1)
        if "table" not in params:
            return header
        assert params["pin"] == "p" and params["revision"] == "r1"
        offset = 14 if params["lod"] == "fine" else 298
        rows = [dict(indices=[0,1,2], streamIndices=[offset+i for i in range(3)])]
        if params["table"] == "vertices":
            rows = [dict(index=i, streamIndex=offset+i, restPosition=v)
                    for i,v in enumerate(TRIANGLE)]
        start = int(params.get("cursor", "0"))
        last = start + 1 == len(rows)
        page = dict(header, lod=params["lod"], table=params["table"], total=len(rows), start=start,
                    truncated=not last, cursor=None if last else str(start+1), rows=rows[start:start+1])
        if mutate and start == 1:
            mutate(page)
        return page
    return call


class AssetTests(unittest.TestCase):
    def test_lods_and_radius(self):
        g = render.project_mesh(pages(), "spindle", revision="r1")
        self.assertEqual(g["fine"], TRIANGLE)
        self.assertEqual(g["coarse"], TRIANGLE)
        self.assertEqual(g["provenance"]["pin"], "p")
        prepared = render.geometry_buffer(g)
        payload = base64.b64decode(prepared["resource"]["data"])
        self.assertEqual(hashlib.sha256(payload).hexdigest(), prepared["sha256"])
        self.assertEqual(len(payload), 16 * 7)
        vertices = list(struct.iter_unpack("<4f", payload))[1:]
        self.assertAlmostEqual(max(math.hypot(*v[:3]) for v in vertices), .5)
        self.assertEqual(vertices[:3], vertices[3:])

    def test_page_invariants(self):
        for fields in [dict(total=900), dict(total=2), dict(start=0), dict(pin="q"), dict(meshId="e"),
                       dict(piece=1), dict(revision="r2"), dict(lod="coarse"), dict(rows=[]),
                       dict(cursor="1"), dict(cursor=None), dict(rows=[None]*257), dict(truncated=False)]:
            with self.assertRaises(ValueError):
                render.project_mesh(pages(lambda p:p.update(fields)), "spindle")
        with self.assertRaises(ValueError):
            render.project_mesh(pages(lambda p:p["rows"][0].update(streamIndex=0)), "spindle")
        with self.assertRaises(ValueError):
            render.project_mesh(pages(), "spindle", revision="r2")

    def test_shape_guards(self):
        for stream in (None, [], [None]*3, [0.]*3, [[0.]*3]*3, TRIANGLE*257, TRIANGLE[:2]):
            with self.assertRaises(ValueError):
                render.geometry_buffer({"fine":stream})
        for x in (1e8, math.inf, 10**400, True, math.nan):
            with self.assertRaises(ValueError):
                render.geometry_buffer({"fine":[[0.,x,1.]] + TRIANGLE[1:]})
        for material in (None, [-1.,1.,1.,.5], [1.,1.,1.,1.5], [1.,1.]):
            with self.assertRaises(ValueError):
                render.geometry_buffer({"fine":TRIANGLE, "material":material})

    def test_atlas_header_digest_and_budget(self):
        atlas = book()
        prepared = render.atlas_buffer(atlas)
        payload = base64.b64decode(prepared["resource"]["data"])
        self.assertEqual(hashlib.sha256(payload).hexdigest(), prepared["sha256"])
        self.assertEqual(struct.unpack("<6IfI", payload[:32]), (16,16,2,1,2,2,0.,5))
        self.assertEqual(payload[32:], bytes(atlas["rgba"]))
        encoded = base64.b64encode(atlas["rgba"]).decode()
        self.assertEqual(prepared, render.atlas_buffer(dict(atlas,rgba=encoded)))

        graph = render.build({"slots":2048}, geometry={"fine":TRIANGLE*256}, atlas=atlas)
        self.assertEqual(graph["resources"]["atlas"], prepared["resource"])
        self.assertEqual(graph["passes"][2]["params"][2], 2)
        self.assertEqual(graph["budget"]["vertices"], 516192 + 2048*(768-48))

    def test_atlas_guards(self):
        atlas = book()
        for fields in [dict(frames=0), dict(frames=3), dict(padding=8), dict(rows=1e5),
                       dict(tileWidth=1024,tileHeight=1024), dict(rgba=b"\0"), dict(rgba="A"*3500),
                       dict(loop=0), dict(interpolate=1), dict(fps=-1), dict(fps=481),
                       dict(sourceDigest="X"*64), dict(colorSpace="unknown"), dict(extra=True)]:
            with self.assertRaises(ValueError):
                render.atlas_buffer(dict(atlas,**fields))


if __name__ == "__main__":
    unittest.main()
