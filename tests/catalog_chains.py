"""Synthetic metadata only. No engine build, project cache or network required."""
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch
from collections import Counter
import struct
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import catalog
import export_assets as delivery


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest()


def source(label, n, terms="https://www.fab.com/eula"):
    uid = f"abc00000-0000-0000-0000-{n:012d}"
    seller = f"Artist {n}"
    record = dict(provider="Fab", uid=uid, title=f"Demo {n}", seller=seller,
                  url="https://www.fab.com/listings/" + uid, licenseUrl=terms,
                  digest=sha(label + ":raw"), sha256=sha(label + ":archive"), free=True)
    return dict(format="model", digest=sha(label), author=seller, license=catalog.TERMS[terms],
                distribute=True, bytes=12, settings=dict(provenance=record))


def origins(asset):
    meta = asset["settings"]
    return deepcopy(meta.get("origins", [dict(provenance=meta["provenance"], license=asset["license"])]))


def derive(name, parents):
    inputs = [dict(id=k, **{f: p[f] for f in ["digest", "author", "license", "distribute"]})
              for k,p in parents.items()]
    inherited = {o["provenance"]["digest"]:o for p in parents.values() for o in origins(p)}
    settings = dict(inputs=inputs, origins=list(inherited.values()),
                    provenance=deepcopy(next(iter(inherited.values()))["provenance"]))
    return dict(format="model", digest=sha(name), bytes=18, distribute=True, settings=settings,
                license=" + ".join(sorted({p["license"] for p in parents.values()})),
                author=", ".join(sorted({p["author"] for p in parents.values()})))


def delivered(asset):
    return dict(asset, settings=None, source="")


def credit(grants):
    rows = {}
    for name, asset in grants.items():
        for entry in origins(asset):
            v = entry["provenance"]
            row = rows.setdefault(v["uid"], dict(uid=v["uid"], title=v["title"], seller=v["seller"],
                url=v["url"], license=entry["license"], licenseUrl=v["licenseUrl"], free=True,
                aiGenerated=None, assets=[]))
            row["assets"].append(dict(id=name,format=asset["format"],source=v["digest"],
                                      sha256=v["sha256"],cooked=asset["digest"]))
    text = "".join(f"{v['title']} · {v['seller']} · {v['license']}\n{v['url']}\n{v['licenseUrl']}\n"
                   "Adapted and optimized for this game.\n\n" for _, v in sorted(rows.items()))
    return list(rows.values()), text


class CatalogChains(unittest.TestCase):
    def setUp(self):
        a = source("mesh",1)
        b = source("motion",2,"https://creativecommons.org/licenses/by/4.0/")
        c = source("surface",3)
        assembled = derive("assembled", {"mesh":a, "motion":b})
        final = derive("child", {"assembled":assembled, "surface":c})
        self.src = dict(mesh=a, motion=b, surface=c, assembled=assembled, child=final)
        self.active = {"child":delivered(final)}
        self.items, self.blocks = credit({"child":final})

    def verify(self):
        return catalog.strict_chains(self.active, self.src.get, self.items, self.blocks)

    def test_nested_different_grants_and_inactive_parents(self):
        summary = self.verify()
        self.assertEqual(summary, dict(active=1, assetsVerified=5, inputEdges=4, creditEdges=3,
                                       retainedCollisions=0, distinctArchives=3))

    def test_mixed_local_or_inline_and_hidden_inactive_parent(self):
        self.src["assembled"]["settings"]["localCredits"] = [dict(title="Local metadata")]
        with self.assertRaisesRegex(ValueError,"mixes local"):
            self.verify()
        self.src["assembled"]["settings"].pop("localCredits")
        self.src["assembled"]["settings"]["inputs"][1] = dict(kind="inline", distribute=True,
                                                              digest=sha("private"))
        with self.assertRaisesRegex(ValueError,"inline"):
            self.verify()

    def test_missing_or_replaced_parent(self):
        parent = self.src.pop("mesh")
        with self.assertRaisesRegex(ValueError,"missing"):
            self.verify()
        self.src["mesh"] = dict(parent, digest=sha("other"))
        with self.assertRaisesRegex(ValueError,"stale source"):
            self.verify()

    def test_disallowed_ancestor_cannot_be_made_public_by_a_child(self):
        self.src["motion"]["distribute"] = False
        with self.assertRaisesRegex(ValueError,"distribution"):
            self.verify()

    def test_inherited_origins_must_match_every_input_even_when_credits_agree(self):
        self.src["assembled"]["settings"]["origins"].pop()
        self.src["child"]["settings"]["origins"].pop(1)
        self.items, self.blocks = credit({"child":self.src["child"]})
        with self.assertRaisesRegex(ValueError,"inherited"):
            self.verify()

    def test_cycle_and_stale_primary(self):
        self.src["child"]["settings"]["provenance"]["free"] = False
        with self.assertRaisesRegex(ValueError,"stale primary"):
            self.verify()
        self.src["child"]["settings"]["provenance"]["free"] = True
        self.src["assembled"]["settings"]["inputs"][0]["id"] = "child"
        with self.assertRaisesRegex(ValueError,"cyclic"):
            self.verify()

    def test_dropped_duplicate_replaced_or_malformed_link(self):
        valid = deepcopy(self.items)
        for key, value in [("id","retired"),("cooked",sha("other")),("source",sha("other")),
                           ("sha256",sha("false")),("source","z"*64),("format","prototype")]:
            with self.subTest(field=key):
                self.items = deepcopy(valid)
                self.items[0]["assets"][0][key] = value
                with self.assertRaises(ValueError):
                    self.verify()
        self.items = deepcopy(valid)
        self.items[0]["assets"] *= 2
        with self.assertRaisesRegex(ValueError,"duplicate"):
            self.verify()
        self.items = valid[:-1]
        with self.assertRaisesRegex(ValueError,"missing"):
            self.verify()

    def test_metadata_and_blocks_must_agree_even_when_all_old_substrings_remain(self):
        # Swapping publishers fools per-field "in text" checks.
        self.blocks = self.blocks.replace("Artist 1","tmp").replace("Artist 2","Artist 1").replace("tmp","Artist 2")
        with self.assertRaisesRegex(ValueError,"attribution blocks"):
            self.verify()
        self.items[0]["seller"],self.items[1]["seller"] = self.items[1]["seller"],self.items[0]["seller"]
        with self.assertRaisesRegex(ValueError,"conflicting Fab listing"):
            self.verify()

    def test_conflicting_archives_and_terms(self):
        self.src["motion"]["settings"]["provenance"]["sha256"]=sha("wrong")
        with self.assertRaisesRegex(ValueError,"checksums"):
            self.verify()
        self.src["motion"]["settings"]["provenance"]["licenseUrl"]="https://example.invalid/grant"
        with self.assertRaisesRegex(ValueError,"terms URL"):
            self.verify()

    def test_raw_receipt_and_normalized_grant_must_agree(self):
        self.src["mesh"]["settings"]["provenance"]["license"]="CC-BY"
        with self.assertRaisesRegex(ValueError,"source license"):
            self.verify()

    def test_world_asset_substitution_rejected(self):
        self.active["child"]["digest"]=sha("other")
        with self.assertRaisesRegex(ValueError,"delivered world"):
            self.verify()

    def test_retained_collision_needs_a_pinned_geometry_snapshot(self):
        src=self.src["mesh"]
        tag="collision:fitted/mesh"
        old=dict(src, id="mesh", credits=dict(origins=origins(src)))
        recipes={"fitted":{"kind":"collision","info":{"source":{"assets":[old]}}}}
        self.assertFalse(catalog.retained_collisions(recipes,self.src.get))
        frozen=catalog.retained_collisions(recipes,{}.get)
        links,blocks=credit({tag:dict(src, format="collision")})
        self.assertEqual(catalog.strict_chains({},{}.get,links,blocks,frozen)["retainedCollisions"],1)
        with self.assertRaises(ValueError):
            catalog.strict_chains({},{}.get,links,blocks,{})
        old["distribute"]=False
        with self.assertRaisesRegex(ValueError,"distribution"):
            catalog.strict_chains({},{}.get,links,blocks,frozen)

    def test_mixed_export_remains_auditable_without_strict_flag(self):
        # Real receipt and package-shaped files, synthetic public API adapter.
        with tempfile.TemporaryDirectory() as tmp:
            folder=Path(tmp)
            entries={}
            def emit(label,text):
                (folder/label).write_text(text)
                entries[label]=dict(path=label,bytes=len(text.encode()),sha256=sha(text))
            from_fab=self.src["mesh"]
            local=dict(from_fab,author="Studio",digest=sha("custom"),settings={},license="Local")
            assets={"mesh":from_fab,"authored":local}
            listings,text=credit({"mesh":from_fab})
            emit("credits.txt","authored · Studio · Local\nAdapted and optimized for this game.\n\n"+text)
            emit("world.json", json.dumps(dict(game=dict(id="example"),assets={k:delivered(a) for k,a in assets.items()})))
            manifest=json.dumps(dict(project="example",files=entries,build="game"))
            (folder/"manifest.json").write_text(manifest)
            (folder/"author.json").write_text(json.dumps(dict(build="game",project=tmp,export=tmp,
                verification=dict(build="game",manifestSha256=sha(manifest)),session="demo",revision="pin")))

            class FakeClient:
                def __init__(self,*args):
                    pass
                def __call__(self,op,revision,**args):
                    if op=="asset.list":
                        return dict(source=revision,total=2,rows=[dict(v,id=k,users=["scene"]) for k,v in assets.items()])
                    if op=="fab.credits":
                        return dict(revision=revision,listings=listings)
                    if op=="project.inspect":
                        return dict(revision=revision,assets=list(assets),recipes=[])
                    if op=="asset.inspect":
                        assert args["verify"]
                        return dict(id=args["id"],revision=revision,asset=assets[args["id"]],sha256=sha("verified"))
                    raise AssertionError(op)

            with patch.object(catalog,"Client",FakeClient):
                report=catalog.audit(folder,"engine",False)
                self.assertEqual(report["other"],["authored"])
                self.assertEqual(report["listed"],1)
                with self.assertRaisesRegex(ValueError,"missing Fab"):
                    catalog.audit(folder,"engine",True)


def packet(slot, edge, flags=0, alpha=255, channel=1):
    # Minimal framing for the dimensions and packet checks, no image input.
    header = struct.pack(">HHHBHHB",0xffd8,0xffc0,8,8,edge,edge,3)
    rgb = header+bytes([channel,255,217])
    stream = zlib.compressobj(wbits=-15)
    extra=stream.compress(bytes([alpha,0])*(edge*edge))+stream.flush()
    return struct.pack("<4s6I",b"MAT1",slot,edge,flags,len(rgb),len(rgb),len(extra))+rgb+rgb+extra


class DeliveryChecks(unittest.TestCase):
    def test_stream_remaps_only_the_assigned_slot(self):
        expected=delivery.stack(b"".join(packet(0,n,32) for n in [64,256,512]))
        scene={"materials":[dict(id="source/0",slot=5,flags=32)]}
        files={"materials/coarse.mat":packet(5,64,32),"materials/5-256.mat":packet(5,256,32),
               "materials/5-512.mat":packet(5,512,32)}
        def inspect():
            return delivery.material_tiers(scene,"",files.get,{"source/0":expected},Counter())
        self.assertEqual(inspect(),{5:expected})
        files["materials/5-512.mat"]=packet(5,512,32,channel=7)
        with self.assertRaisesRegex(ValueError,"streamed map"):
            inspect()
        files["materials/coarse.mat"]=packet(5,256,32)
        with self.assertRaisesRegex(ValueError,"startup map"):
            inspect()

    def test_invisible_and_truncated_maps_are_not_valid_layers(self):
        with self.assertRaisesRegex(ValueError,"invisible"):
            list(delivery.tiles(packet(3,64,1,alpha=0)))
        with self.assertRaisesRegex(ValueError,"truncated"):
            list(delivery.tiles(packet(3,64)[:-3]))
        with self.assertRaisesRegex(ValueError,"prepared material stack"):
            delivery.stack(packet(3,64)*3)

    def test_index_range_and_missing_material_binding(self):
        raw=struct.pack("<5I",0x41525431,3,3,3,0)+bytes(32*3)+struct.pack("<3I",0,1,2)
        header=dict(bytes=len(raw),digest=sha("mesh"),id=3,vertexCount=3,indexCount=3,
                    clusterCount=0,sphere=[0,0,0,1])
        delivery.mesh(header,raw,{})
        with self.assertRaisesRegex(ValueError,"outside vertex"):
            delivery.mesh(header,raw[:-4]+struct.pack("<I",3),{})
        with self.assertRaisesRegex(ValueError,"missing static"):
            delivery.mesh(header,raw[:42]+bytes([32])+raw[43:],{})

    def test_scalar_base_color_is_a_valid_source_material(self):
        mat=dict(texture=None,emissiveMap=None,roughness=.5,metallic=1,cutoff=0)
        piece=dict(min=[0,0,0],max=[1,1,0],count=3,material=mat)
        scene=dict(pages=[],visuals=dict(slots=[0],models=[dict(source="a",pieces=[piece])]))
        stats=Counter()
        delivery.geometry(scene,"",None,{"a":([piece],[])},{},{"a":[False]},{"a":set()},stats)
        self.assertEqual(stats["scalarWithoutOverride"],1)


if __name__=="__main__":
    unittest.main()
