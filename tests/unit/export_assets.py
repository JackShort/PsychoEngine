"""Offline coverage and binding checks on sealed game exports, including streamed levels.

Reads only an existing ledger, delivered files and project-prepared asset records.
Output contains aggregate counts and build identity. No model, texture, audio,
font, source filename, grant metadata, listing or local path is published.
"""
from argparse import ArgumentParser
from array import array
from collections import Counter, defaultdict
from hashlib import sha256
import json
import math
from pathlib import Path
import struct
import sys
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from catalog import (digest, require, retained_collisions, strict_chains, ui_inventory, verified_file)


def field(values, n):
    return isinstance(values, list) and len(values) == n and all(math.isfinite(k) for k in values)


def jpeg(data, width, height):
    require(data[:2]==b'\xff\xd8' and data[-2:]==b'\xff\xd9', "missing packed image")
    pos=2
    while pos+4 <= len(data):
        marker, code, size = struct.unpack_from(">BBH",data,pos)
        require(marker==0xff and size>=2 and pos+2+size<=len(data),"truncated JPEG marker")
        if code in (0xc0,0xc1,0xc2):
            require(size>=8 and struct.unpack_from(">BHHB",data,pos+4)==(8,height,width,3),
                    "unexpected packed image size or format")
            return
        pos += 2+size
    raise ValueError("missing JPEG frame")


def sky(data):
    require(data[:4] in (b"DME1",b"DME2"), "invalid sky header")
    pos=4
    if data[:4]==b"DME2":
        require(len(data)>=112 and all(abs(c)<=128 for c in struct.unpack_from("<27f",data,pos)),
                "invalid sky coefficients")
        pos+=108+8192
    layers=[]
    for i in range(7):
        require(pos+4<=len(data), "missing sky level")
        size,=struct.unpack_from("<I",data,pos)
        pos+=4
        packet=data[pos:pos+size]
        jpeg(packet,2048>>i,1024>>i)
        layers.append(sha256(packet).digest())
        pos+=size
    require(pos==len(data),"invalid sky size")
    # The GGX filter rebuilds all but the first two source levels.
    return tuple(layers[:2])


def tiles(data, evidence=None):
    """MAT1 packets. Keep only normalized hashes, never sampled colors."""
    i = 0
    while i < len(data):
        require(i + 28 <= len(data), "short material header")
        magic, slot, edge, flags, rgb, response, extra = struct.unpack_from("<4s6I", data, i)
        require(magic == b"MAT1" and slot < 128 and flags <= 255, "invalid material header")
        require(edge in (64, 256, 512, 1024, 2048), "invalid material tier")
        end = i + 28 + rgb + response + extra
        require(end <= len(data) and min(rgb, response, extra) > 0, "truncated material map")
        for at, size in [(i+28, rgb), (i+28+rgb, response)]:
            jpeg(data[at:at+size], edge, edge)
        # Raw DEFLATE holds 8-bit coverage and metallic in alternating bytes.
        decoder = zlib.decompressobj(-15)
        raw = decoder.decompress(data[end-extra:end], 2*edge*edge+1)
        require(decoder.eof and not decoder.unused_data and len(raw) == 2*edge*edge,
                "malformed opacity or metal stream")
        if flags & 1:
            require(max(raw[::2]) > 0, "fully invisible alpha material")
        # Bundle allocation changes exactly this four-byte slot word.
        code = sha256(data[i:i+4] + bytes(4) + data[i+8:end]).hexdigest()
        if evidence is not None:
            # Some startup layers include the exact 256 px streaming packet.
            marker = (end-i, sha256(raw).digest())
            require(evidence.setdefault((slot,edge), marker)==marker, "conflicting material packets")
        yield slot, edge, flags, code
        i = end


def stack(data):
    rows = list(tiles(data))
    require(len(rows) in (3,4) and [r[1] for r in rows[:3]] == [64,256,512] and
            (len(rows)==3 or rows[3][1] in (1024,2048)) and
            len({(r[0], r[2]) for r in rows}) == 1, "invalid prepared material stack")
    return {edge:code for _,edge,_,code in rows}


def model(data):
    require(len(data)>=20, "truncated imported model")
    magic, header, coarse, fine, count = struct.unpack_from("<4s4I", data)
    require(magic == b'VMD1' and count<=128, "unsupported model package")
    pos = 20 + header + coarse + fine
    require(pos <= len(data), "invalid model stream bounds")
    info = json.loads(data[20:20+header])
    layers = []
    for _ in range(count):
        require(pos+4<=len(data), "missing model material")
        n, = struct.unpack_from("<I", data, pos)
        pos += 4
        require(pos+n<=len(data), "truncated model material")
        layers.append(stack(data[pos:pos+n]))
        pos += n
    require(pos == len(data), "unclaimed model data")
    return info["pieces"], layers


def prepared(project, asset):
    key = asset["digest"]
    fmt = asset["format"]
    require(digest(key) and fmt in {"actor","surface","model","wav","sky"}, "unsupported prepared record")
    path = project/"assets"/"data"/(key+"."+fmt)
    if not path.is_file():
        path = project/".engine"/"blobs"/key
    require(project.resolve() in path.resolve().parents and path.stat().st_size==asset["bytes"],
            "prepared blob missing or changed")
    return path.read_bytes()


def appearances(scene, assets, stats):
    usage = defaultdict(list)
    clips = defaultdict(set)
    def visit(v):
        if v.get("material"):
            require(assets.get(v["material"],{}).get("format")=="surface", "unknown material override")
            stats["surfaceBindings"] += 1
        if v.get("asset"):
            key = v["asset"]
            require(key in assets, "unknown visual asset")
            usage[key].append(bool(v.get("material")))
            if v.get("clip"):
                clips[key].add(v["clip"])
        for part in v.get("parts", []):
            visit(part)
    for entity in scene["entities"]:
        value = entity["components"].get("Visual")
        if value:
            visit(value)
    return usage, clips


def derived_layers(proof, records, assets, project, maps):
    """Reconcile generated layers with the credited source and an active leaf part."""
    variants = {}
    for v in proof.get("materialVariants", []):
        owner, parent, slot = v["id"], v["sourceId"], v["sourceSlot"]
        require(v["kind"]=="leafClusters" and v["version"]==1 and owner==parent+"/leaf-clusters"
                and digest(v["digest"]) and owner not in maps, "unrecognized or duplicate variant")
        src = assets.get(parent, {})
        record = records.get(parent, {})
        require(src.get("format")=="surface" and src.get("digest")==v["sourceDigest"]
                and record.get("distribute") and record["settings"]["slot"]==slot,
                "generated layer has no matching source surface")
        eligible = [p for key,a in assets.items() if a["format"]=="prototype" and records[key]["distribute"]
                    for p in records[key]["settings"]["parts"] if p.get("leaves") is True
                    and p.get("slot")==slot and p.get("leafClusters",True) is True]
        require(eligible, "no credited prototype requests this leaf source")
        raw = prepared(project, src)
        require(sha256(raw).hexdigest()==v["sourceSha256"], "variant source changed")
        extra = {}
        rows = list(tiles(raw, extra))
        require(all(s==slot and f & ~32 == 3 and f|32==v["flags"] for s,_,f,_ in rows),
                "invalid source slot or flags for clustered leaves")
        require([q["edge"] for q in v["tiers"]]==[64,256,512] and
                all(digest(q["sha256"]) and 28<q["bytes"]<=256*1024 for q in v["tiers"]),
                "invalid variant tier fingerprints")
        maps[owner] = {tier["edge"]:tier["sha256"] for tier in v["tiers"]}
        variants[owner] = (v, extra)
    return variants


def material_tiers(scene, prefix, get, prepared_maps, stats, variants, used, bindings):
    entries = scene.get("materials", [])
    if not entries:
        return {}
    evidence = {}
    packet = list(tiles(get(prefix+"materials/coarse.mat"),evidence))
    require(len(entries)==len(packet)==len({q[0] for q in packet}), "invalid startup material coverage")
    by_slot = {slot:(edge,flags,code) for slot,edge,flags,code in packet}
    active = {}
    for item in entries:
        slot, flags, owner = item["slot"],item["flags"],item["id"]
        require(slot in by_slot and slot not in active and owner in prepared_maps, f"missing or stale material owner {owner} in slot {slot}")
        edge, actual_flags, code = by_slot[slot]
        initial = 256 if not flags&32 and (flags&24 or slot in (12,19,20,21,22)) else 64
        expected = prepared_maps[owner]
        require((edge,actual_flags,code)==(initial,flags,expected[initial]), "startup map changed or mislabeled")
        quality = [256,512]
        if item.get("detailEdge"):
            quality.append(item["detailEdge"])
        require(set(expected)=={64,*quality}, "declared and prepared tiers differ")
        for n in quality:
            item_bytes = get(f"{prefix}materials/{slot}-{n}.mat")
            require(list(tiles(item_bytes,evidence))==[(slot,n,flags,expected[n])], "streamed map differs from prepared map")
        if owner in variants:
            v, source = variants[owner]
            src = v["sourceSlot"]
            require(item.get("digest")==v["digest"] and flags==v["flags"] and 24<=slot<128 and slot!=src,
                    "wrong generated layer identity")
            require(any(q["slot"]==src and q["id"]==v["sourceId"] and q.get("digest")==v["sourceDigest"]
                        for q in entries), "source surface missing from scene")
            for q in v["tiers"]:
                size, mask = evidence[slot,q["edge"]]
                require(size==q["bytes"] and mask==source[src,q["edge"]][1],
                        "generated opacity or metal stream changed")
            require(slot not in bindings, "multiple variants share one slot")
            bindings[slot] = src
            used.add(owner)
            stats["generatedLeafLayers"] += 1
            stats["verifiedVariantTiers"] += len(v["tiers"])
        active[slot] = expected
        stats["materialPackets"] += 1+len(quality)
    stats["materialSlots"] += len(active)
    return active


def indices(raw, pos, count, vertices):
    require(count>=0 and count%3==0 and pos+4*count<=len(raw), "invalid triangle stream size")
    data = array("I",raw[pos:pos+4*count])
    if sys.byteorder != "little":
        data.byteswap()
    require(max(data,default=-1)<vertices, "triangle index outside vertex buffer")
    return pos+4*count


def actor(raw, tag, layers, stats):
    require(raw[:4]==b"ACT1" and len(raw)>=8, "unknown actor format")
    pos=8+struct.unpack_from("<I",raw,4)[0]
    info=json.loads(raw[8:pos])
    n=len(info["names"])
    require(tag==info["kind"] and 1<=n<=32 and n==len(info["rest"])
            and all(field(p,3) for p in info["rest"]), "invalid actor binding")
    for clip in info["clips"]:
        require(1<=clip["samples"]<=1024 and 0.01<=clip["length"]<=120, "invalid actor clip")
        end=pos+28*n*clip["samples"]
        require(end<=len(raw),"invalid actor pose count")
        for pose in struct.iter_unpack("<7f",raw[pos:end]):
            require(abs(sum(q*q for q in pose[:4])-1)<0.001 and all(math.isfinite(k) for k in pose[4:]),
                    "invalid actor pose")
        pos=end
        stats["actorClips"] += 1
    require(len(info["vertices"])==len(info["indices"])==3, "missing actor LOD")
    for nverts, nindices in zip(info["vertices"],info["indices"]):
        require(0<nverts<=120000 and 3<=nindices<=300000, "invalid actor LOD counts")
        end=pos+32*nverts
        require(end<=len(raw), "truncated actor vertices")
        require({v-32 for v in raw[pos+22:end:32]}.issubset(layers), "missing actor material")
        for j in range(4):
            require(max(raw[pos+28+j:end:32])<n,"invalid actor joint")
        pos=indices(raw,end,nindices,nverts)
        stats["actorLods"] += 1
    require(pos==len(raw),"unclaimed actor data")


def mesh(page, raw, layers, bindings, marked):
    """Check ART1 geometry and optional visual stream boundaries: VIZ3/VIZ4
    and, with packed clips, VIZ5 with 44-byte vertices, or VIZ1/VIZ2 with 40-byte ones from before
    vertices carried a tangent."""
    require(len(raw)==page["bytes"] and len(raw)>=20 and digest(page["digest"]), "mesh page size mismatch")
    magic, key, vertices, count, clusters = struct.unpack_from("<5I",raw)
    # The number of the page is only in the list. Older builds have it here too.
    require(key in (0,page["id"]) and (magic,vertices,count,clusters)==(0x41525431,page["vertexCount"],
            page["indexCount"],page["clusterCount"]), "mesh header differs from manifest")
    require(field(page["sphere"],4) and page["sphere"][3]>=0,"invalid mesh bounds")
    pos=indices(raw,20+32*vertices,count,vertices)
    require({v-32 for v in raw[42:20+32*vertices:32] if v>=32}.issubset(layers),
            "missing static mesh material")
    # ART1 stores the negated generated slot in the fourth normal byte.
    # The regular material byte must still reference the original leaf.
    for marker, kind in zip(raw[35:20+32*vertices:32],raw[42:20+32*vertices:32]):
        if marker >= 128:
            variant = 256-marker
            require(bindings.get(variant)==kind-32, "invalid generated layer marker on mesh")
            marked[variant] += 1
    for _ in range(clusters):
        require(pos+48<=len(raw),"short cluster record")
        c=struct.unpack_from("<4f8I",raw,pos)
        extra=c[10]>>8
        require(all(math.isfinite(k) for k in c[:4]) and c[4]%3==c[5]%3==extra%3==0
                and c[4]+c[5]+extra<=count, "invalid cluster bounds or triangle range")
        pos+=48
    expected=(page.get("visualVertices",0),page.get("visualIndices",0))
    if expected==(0,0):
        require(pos==len(raw),"unexpected visual stream")
        return
    require(pos+16<=len(raw),"missing visual model header")
    sig,verts,n,keys=struct.unpack_from("<4s3I",raw,pos)
    require(sig in (b"VIZ1",b"VIZ2",b"VIZ3",b"VIZ4",b"VIZ5") and n>0 and (verts,n)==expected,"invalid visual header")
    stride=40 if sig in (b"VIZ1",b"VIZ2") else 44
    pos=indices(raw,pos+16+stride*verts,n,verts)+20*keys
    if sig==b"VIZ5":
        require(pos+4<=len(raw),"missing packed clips")
        pos+=4+4*struct.unpack_from("<I",raw,pos)[0]
    if sig in (b"VIZ2",b"VIZ4",b"VIZ5"):
        require(pos+4<=len(raw),"missing morph data")
        pos+=4+12*struct.unpack_from("<I",raw,pos)[0]
    # Coarser triangles for rays may follow, over the same vertices.
    if raw[pos:pos+4]==b"RAY1":
        require(pos+8<=len(raw),"short ray triangles")
        pos=indices(raw,pos+8,struct.unpack_from("<I",raw,pos+4)[0],verts)
    require(pos==len(raw),"invalid mesh payload length")


def geometry(scene, prefix, get, models, layers, usage, found, stats, bindings):
    marked = Counter()
    for page in scene["pages"]:
        raw = get(prefix+"scenery/"+page["name"]+".mesh")
        mesh(page,raw,layers,bindings,marked)
        stats["meshPages"] += 1
    require(set(marked)==set(bindings), "unreferenced generated layer")
    if marked:
        stats["clusteredLeafVertices"] += sum(marked.values())
    visual = scene.get("visuals", {})
    visible = visual.get("models", [])
    require(all(type(n) is int and 0<=n<len(visible) for n in visual.get("slots",[])), "invalid visual instance slot")
    for entry in visible:
        key = entry["source"]
        pieces = entry.get("pieces", [])
        require(pieces and all(part.get("count",0)>0 and part["count"]%3==0 for part in pieces),
                "empty or incomplete mesh piece")
        for part in pieces:
            require(field(part["min"],3) and field(part["max"],3) and
                    all(a<=b for a,b in zip(part["min"],part["max"])), "invalid piece bounds")
        if key not in models:
            continue  # generated geometry
        original, maps = models[key]
        require(len(original)==len(pieces), "source model piece count changed")
        found[key].update(clip["name"] for clip in entry.get("rig",{}).get("clips",[]))
        found[key].add(None)
        for src, part in zip(original, pieces):
            mat, source = part["material"], src["material"]
            require(all(math.isfinite(mat[f]) and 0<=mat[f]<=1 for f in ("roughness","metallic","cutoff")),
                    "invalid scalar material")
            for field_name in ("texture","emissiveMap"):
                bound, local = mat.get(field_name), source.get(field_name)
                if local is None:
                    require(bound is None, "unexpected material bound to a solid source")
                else:
                    require(type(local) is int and 0<=local<len(maps) and type(bound) is int
                            and layers.get(bound)==maps[local], "model texture mapped to a different source")
                    stats["textureBindings"] += 1
            stats["modelPieces"] += 1
            if mat.get("texture") is None:
                # An authored scalar material is legal. Explicit overrides
                # can also make a completely untextured source model useful.
                stats["scalarBasePieces"] += 1
                if usage.get(key) and all(usage[key]):
                    stats["scalarWithOverride"] += 1
                else:
                    stats["scalarWithoutOverride"] += 1


def check(delivery, project, proof):
    manifest_raw = (delivery/"manifest.json").read_bytes()
    manifest = json.loads(manifest_raw)
    require(manifest["build"]==proof["build"] and manifest["project"]==proof["project"] and
            sha256(manifest_raw).hexdigest()==proof["manifestSha256"], "wrong game or manifest seal")
    files = manifest["files"]
    seen = set()
    def get(key):
        require(key in files, "required runtime file absent")
        seen.add(key)
        return verified_file(delivery, files[key])
    world = json.loads(get("world.json"))
    assets = world["assets"]
    records = {p.name[:-11]:json.loads(p.read_text()) for p in (project/"assets").glob("*.asset.json")}
    root = world["game"]["scene"]
    require(isinstance(root,str) and Path(root).name == root, "invalid scene identifier")
    recipes = json.loads((project/"scenes"/(root+".scene.json")).read_text()).get("recipes", {})
    fits = {key.split(".",2)[2]:v for key,v in recipes.items() if key.startswith("geometry.output.")}
    summary = strict_chains(assets, records.get, proof["listings"], get("credits.txt").decode(),
                            retained_collisions(fits,records.get))
    require(proof["listed"]==len(assets)==len(proof["assets"]), "missing imported records")
    require({a["id"]:(a["format"],a["digest"],a["bytes"]) for a in proof["assets"] if a["fab"]} ==
            {k:(a["format"],a["digest"],a["bytes"]) for k,a in assets.items()}, "inaccurate imported asset list")
    stats = Counter()
    stats["fontFaces"] = len(ui_inventory(delivery,manifest,project,assets,set(assets),True))
    usage, clips = appearances(world["scene"], assets, stats)
    maps, models, actors, skies = {}, {}, {}, set()
    for name, asset in assets.items():
        fmt = asset["format"]
        if fmt == "model":
            parts, layers = model(prepared(project,asset))
            models[name]=(parts,layers)
            maps.update({f"{name}/{i}":m for i,m in enumerate(layers)})
            stats["models"] += 1
        elif fmt=="surface":
            maps[name] = stack(prepared(project,asset))
            stats["namedSurfaces"] += 1
        elif fmt=="actor":
            actors[records[name]["settings"]["actor"]] = prepared(project,asset)
        elif fmt=="sky":
            skies.add(sky(prepared(project,asset)))
        elif fmt=="prototype":
            stats["prototypes"] += 1
        elif fmt=="wav":
            require(get("audio/"+name+".wav")==prepared(project,asset), "audio payload changed")
            stats["sounds"] += 1
    variants = derived_layers(proof,records,assets,project,maps)
    used_variants = set()
    found = defaultdict(set)
    roles=set()
    for filename in files:
        if filename!="scenery.json" and not filename.endswith("/scenery.json"):
            continue
        prefix = filename[:-len("scenery.json")]
        scene = json.loads(get(filename))
        roles.update(row["role"] for row in scene["prototypes"])
        stats["scenes"] += 1
        bindings = {}
        layers = material_tiers(scene,prefix,get,maps,stats,variants,used_variants,bindings)
        for name, asset in assets.items():
            if asset["format"]=="prototype":
                for part in records[name]["settings"]["parts"]:
                    require(part.get("slot") in layers, "unknown prototype material")
                    stats["prototypeParts"] += 1
        for tag in scene.get("actors", []):
            require(actors.get(tag)==get(prefix+"actors/"+tag+".act"), "actor payload changed")
            actor(actors[tag],tag,layers,stats)
            stats["actors"] += 1
        geometry(scene,prefix,get,models,layers,usage,found,stats,bindings)
    require(used_variants==set(variants), "unused variant recipe")
    for name, asset in assets.items():
        if asset["format"]=="prototype" and records[name]["settings"].get("role"):
            require(records[name]["settings"]["role"] in roles, "unresolved prototype role")
    for name in usage:
        require(name in found and clips[name].issubset(found[name]), "unresolved visible model or clip")
        stats["clipBindings"] += len(clips[name])
    for name in files:
        if name.endswith((".mesh",".mat",".act",".wav")):
            require(name in seen, "orphaned model, material or audio stream")
        if name.endswith(".sky"):
            require(sky(get(name)) in skies,"unrecognized sky source")
            stats["skies"] += 1
    return dict(game=manifest["project"],build=manifest["build"],chains=summary,checks=dict(stats))


def run(args):
    items=json.loads(args.provenance.read_text())["projects"]
    names={p["project"] for p in items}
    require(all(k not in ("",".","..") and Path(k).name==k for k in names) and len(items)==len(names),
            "invalid or duplicate project names")
    require(names=={d.name for d in (args.collection/"games").iterdir() if d.is_dir()},"collection scope mismatch")
    rows=[check(args.collection/"games"/p["project"],args.projects/p["project"],p) for p in items]
    totals=Counter()
    for row in rows:
        totals.update(row["chains"])
        totals.update(row["checks"])
    totals["distinctArchives"] = len({link["source"] for p in items for listing in p["listings"]
                                      for link in listing["assets"]})
    totals["distinctListings"] = len({listing["uid"] for p in items for listing in p["listings"]})
    return dict(totals=dict(totals), projects=rows)


if __name__ == "__main__":
    parser=ArgumentParser(description=__doc__)
    parser.add_argument("--collection",required=True,type=Path)
    parser.add_argument("--provenance",required=True,type=Path)
    parser.add_argument("--projects",default=Path("examples"),type=Path)
    print(json.dumps(run(parser.parse_args()),indent=2))
