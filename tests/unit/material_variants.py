"""Offline checks for generated texture receipts and vertex bindings.

Use synthetic headers here. Rust leaf_clusters tests exercise actual pixels.
"""
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
import struct
import tempfile
import unittest
import zlib

import export_assets as audit
from catalog import variant_receipts


def packet(slot, edge, flags, alpha=150):
    image = b"\xff\xd8\xff\xc0" + struct.pack(">HBHHB", 8, 8, edge, edge, 3) + b"\xff\xd9"
    writer = zlib.compressobj(wbits=-15)
    mask = writer.compress(bytes([alpha, 0]) * (edge * edge)) + writer.flush()
    return struct.pack("<4s6I", b"MAT1", slot, edge, flags, len(image), len(image),
                       len(mask)) + image + image + mask


def signature(data):
    return next(audit.tiles(data))[3]


class Derived(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.path = Path(temp.name)
        data = self.path/"assets"/"data"
        data.mkdir(parents=True)
        self.files = {}
        src = b""
        tiers = []
        for n in [64,256,512]:
            self.files[f"materials/19-{n}.mat"] = a = packet(19,n,3)
            self.files[f"materials/29-{n}.mat"] = b = packet(29,n,35)
            src += a
            tiers.append(dict(edge=n,bytes=len(b),sha256=signature(b)))
        self.files["materials/coarse.mat"] = self.files["materials/19-256.mat"] + self.files["materials/29-64.mat"]
        (data/("a"*64+".surface")).write_bytes(src)
        self.maps = {"elm":audit.stack(src)}
        self.asset = dict(format="surface", digest="a"*64, bytes=len(src))
        self.assets = dict(elm=self.asset, sapling=dict(format="prototype"))
        self.records = dict(elm=dict(distribute=True,settings=dict(slot=19)),
                            sapling=dict(distribute=True,settings=dict(parts=[dict(slot=19,leaves=True)])))
        self.proof = dict(kind="leafClusters", version=1, id="elm/leaf-clusters", sourceId="elm",
                          sourceDigest="a"*64,sourceSha256=sha256(src).hexdigest(),sourceSlot=19,
                          digest="b"*64,flags=35,tiers=tiers)
        self.layers = [dict(slot=19,id="elm",digest="a"*64,flags=3),
                       dict(slot=29,id="elm/leaf-clusters",digest="b"*64,flags=35)]
        self.scene = dict(materials=self.layers)
    def collect(self):
        data = json.dumps(self.scene).encode()
        (self.path/"scenery.json").write_bytes(data)
        manifest = dict(files={"scenery.json":dict(path="scenery.json",sha256=sha256(data).hexdigest())})
        def inspect(op, revision, id, variants):
            self.assertEqual((op,id,revision,variants), ("asset.inspect","elm","r_a",True))
            return dict(id=id, revision=revision, asset=self.asset,
                        sha256=self.proof["sourceSha256"], variants=[self.proof])
        return variant_receipts(inspect,"r_a",self.path,manifest,self.assets)

    def check_layers(self):
        ledger = dict(materialVariants=self.collect())
        maps, stats, used, bindings = dict(self.maps), Counter(), set(), {}
        registered = audit.derived_layers(ledger,self.records,self.assets,self.path,maps)
        audit.material_tiers(self.scene,"",self.files.__getitem__,maps,stats,registered,used,bindings)
        self.assertEqual(used, set(registered))
        self.assertEqual(stats["verifiedVariantTiers"], 3)
        return bindings

    def test_complete(self):
        self.assertEqual(self.check_layers(), {29:19})

    def test_stale_tier(self):
        self.proof["tiers"][2]["sha256"]="e"*64
        with self.assertRaisesRegex(ValueError,"streamed map"):
            self.check_layers()

    def test_remapped_material(self):
        self.layers[0]["slot"]=20
        with self.assertRaisesRegex(ValueError,"does not match"):
            self.check_layers()

    def test_forged_coverage_with_new_hash(self):
        self.files["materials/29-256.mat"] = bad = packet(29,256,35,140)
        self.proof["tiers"][1].update(bytes=len(bad),sha256=signature(bad))
        with self.assertRaisesRegex(ValueError,"opacity or metal"):
            self.check_layers()

    def test_unapproved_mesh(self):
        self.records["sapling"]["distribute"]=False
        with self.assertRaisesRegex(ValueError,"credited prototype"):
            self.check_layers()

    def test_disabled_in_source(self):
        self.records["sapling"]["settings"]["parts"][0]["leafClusters"]=False
        with self.assertRaisesRegex(ValueError,"credited prototype"):
            self.check_layers()

    def test_wrong_parent(self):
        self.proof["sourceSha256"]="0"*64
        with self.assertRaisesRegex(ValueError,"source changed"):
            self.check_layers()

    def test_wrong_marker(self):
        def make(slot, number=0):
            triangle = struct.pack("<5I",0x41525431,number,3,3,0)
            v = bytearray(32)
            v[15], v[22] = 256-slot, 51
            return triangle + v*3 + struct.pack("<3I",0,1,2)
        page = dict(bytes=len(make(29)),digest="c"*64,id=2,vertexCount=3,indexCount=3,
                    clusterCount=0,sphere=[0,0,0,1])
        marked = Counter()
        audit.mesh(page,make(29),{19,29},{29:19},marked)
        self.assertEqual(marked,{29:3})
        with self.assertRaisesRegex(ValueError,"layer marker"):
            audit.mesh(page,make(28),{19,29},{29:19},Counter())
        # Pages of older builds have their number, and it has to be the right one.
        audit.mesh(page,make(29,2),{19,29},{29:19},Counter())
        with self.assertRaisesRegex(ValueError,"header differs"):
            audit.mesh(page,make(29,3),{19,29},{29:19},Counter())


if __name__ == "__main__":
    unittest.main()
