"""Build a local provenance report from one or more pinned authoring receipts.

No marketplace request or grant is made. No source payload, private directory,
actor or session handle is included in the report.
"""
import argparse
import re
import hashlib
import struct
import json
from pathlib import Path
from urllib.parse import urlparse

from author import Client, root


def require(ok, error):
    if not ok:
        raise ValueError(error)



# These are the same normalized credit labels emitted by surfaces::stage.
TERMS = {
    "https://www.fab.com/eula": "Fab Standard",
    "https://creativecommons.org/licenses/by/4.0/": "CC BY 4.0",
    "https://creativecommons.org/publicdomain/zero/1.0/": "CC0 1.0",
}


def digest(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value) is not None


def exact_listing(item):
    uid = item.get("uid")
    require(isinstance(uid, str) and re.fullmatch(
        "[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", uid), "invalid Fab listing ID")
    require(item.get("url") == "https://www.fab.com/listings/" + uid, "unexpected Fab listing URL")
    terms = item.get("licenseUrl")
    require(isinstance(terms, str) and terms in TERMS and item.get("license") == TERMS[terms],
            "conflicting Fab grant or terms URL")
    require(item.get("free") is True, "Fab source is missing its free grant")
    for field in ["title", "seller"]:
        value = item.get(field)
        require(isinstance(value, str) and value.strip() and len(value.splitlines()) == 1
                and "\n" not in value and "\r" not in value, "empty or multiline Fab attribution")
    require(item.get("aiGenerated") is None or type(item.get("aiGenerated")) is bool,
            "invalid Fab authorship flag")
    return {k:item.get(k) for k in ("uid","title","seller","url","license","licenseUrl","free","aiGenerated")}


def credit_blocks(records):
    return "".join(f"{item['title']} · {item['seller']} · {item['license']}\n"
                   f"{item['url']}\n{item['licenseUrl']}\nAdapted and optimized for this game.\n\n"
                   for _,item in sorted(records.items()))


def strict_chains(active, resolve, listings, text, retained=None):
    """Check every source edge independently of the generated credit inventory.

    resolve(id) returns the exact asset at the audited revision, including
    inactive parents. Only aggregate counts escape this function.
    """
    catalog, archives, checksums, visited, stack = {}, {}, {}, {}, set()
    expected = set()
    edges = 0

    def origin_key(origin, license):
        require(isinstance(origin, dict) and origin.get("provider") == "Fab",
                "mixed or missing Fab provenance")
        if "license" in origin:
            # Historical collision receipts retain the normalized grant
            # and URL only. Direct sources also carry Fab's original label.
            raw = origin["license"]
            require(isinstance(raw,str) and raw.strip(), "missing source license")
            normalized = {"CC-BY":"CC BY 4.0","CC0":"CC0 1.0","CC-0":"CC0 1.0"}.get(raw,"Fab Standard")
            require(license == normalized, "conflicting source license")
        record = exact_listing(dict(origin, license=license, aiGenerated=origin.get("isAiGenerated")))
        uid, source, sha = record["uid"], origin.get("digest"), origin.get("sha256")
        require(digest(source) and digest(sha), "missing or invalid Fab source hash")
        require(catalog.setdefault(uid, record) == record, "conflicting Fab listing metadata")
        require(archives.setdefault(source, sha) == sha, "conflicting Fab source checksums")
        require(checksums.setdefault(sha, source) == source, "conflicting Fab source identities")
        return uid, source, sha

    def declared(name, asset, collision=False):
        meta = (asset.get("credits") if collision else asset.get("settings")) or {}
        require(isinstance(meta, dict), "invalid asset metadata")
        require(asset.get("distribute") is True and digest(asset.get("digest")),
                f"{name} has no distribution grant or cooked pin")
        require(meta.get("localCredits") in (None, []), f"{name} mixes local and Fab sources")
        origins = meta.get("origins", [])
        require(isinstance(origins, list), f"{name} has malformed inherited origins")
        inherited = set()
        for item in origins:
            require(isinstance(item, dict), f"{name} has malformed attribution")
            key = origin_key(item.get("provenance"), item.get("license"))
            require(key not in inherited, f"{name} has duplicate inherited origins")
            inherited.add(key)
        if not collision:
            primary = meta.get("provenance")
            # A derived record's asset license may combine multiple grants.
            # The primary pointer must match its own inherited record.
            if inherited:
                require(primary == origins[0].get("provenance"), f"{name} has a stale primary source")
            else:
                inherited.add(origin_key(primary, asset.get("license")))
                require(asset.get("author") == primary.get("seller"), f"{name} has a conflicting source author")
        require(inherited, f"{name} has no Fab origins")
        if collision:
            grants = {catalog[uid]["license"] for uid, _, _ in inherited}
            require(isinstance(asset.get("license"),str) and set(asset["license"].split(" + ")) == grants,
                    f"{name} has a conflicting historical grant")
        return inherited

    def walk(name):
        nonlocal edges
        if name in visited:
            return visited[name]
        require(name not in stack and len(stack) < 128, "cyclic or excessive asset derivation")
        stack.add(name)
        asset = resolve(name)
        require(isinstance(asset, dict), f"{name} source is missing at the pinned revision")
        origins = declared(name, asset)
        meta = asset["settings"]
        inputs = meta.get("inputs", [])
        require(isinstance(inputs, list), f"{name} has malformed model inputs")
        if inputs or meta.get("origins"):
            require(inputs and meta.get("origins"), f"{name} is missing inputs or inherited origins")
            ancestors, pins = set(), set()
            for pin in inputs:
                require(isinstance(pin, dict), f"{name} has malformed model input")
                parent = pin.get("id")
                require(isinstance(parent,str) and parent and pin.get("kind") != "inline",
                        f"{name} mixes inline or unpinned sources with Fab")
                require(parent not in pins, f"{name} repeats an input pin")
                pins.add(parent)
                upstream, inherited = walk(parent)
                require(pin.get("distribute") is True and
                        all(pin.get(field) == upstream.get(field) for field in
                            ["digest", "license", "author", "distribute"]),
                        f"{name} has a stale source pin or changed upstream grant")
                ancestors.update(inherited)
                edges += 1
            require(ancestors == origins, f"{name} has missing or unreferenced inherited origins")
            for field in ("author", "license"):
                merged = (", " if field == "author" else " + ").join(sorted({p[field] for p in inputs}))
                if field == "author" and len(merged.encode()) > 256:
                    merged = "Multiple authors (see inputs)"
                require(asset.get(field) == merged, f"{name} has a conflicting derived {field}")
        stack.remove(name)
        visited[name] = asset, origins
        return asset, origins

    for name, delivered in active.items():
        asset, origins = walk(name)
        require(all(asset.get(k) == delivered.get(k) for k in
                    ("digest", "format", "author", "license", "bytes", "distribute"))
                and delivered.get("distribute") is True and not delivered.get("source"),
                f"{name} differs between the project and delivered world")
        for key in origins:
            expected.add((name, asset["format"], asset["digest"], *key))
    for name, snapshot in (retained or {}).items():
        require(name not in active and name.startswith("collision:"), "invalid retained collision identity")
        for key in declared(name, snapshot, collision=True):
            expected.add((name, "collision", snapshot["digest"], *key))

    actual, rows = set(), {}
    for item in listings:
        record = exact_listing(item)
        uid = record["uid"]
        require(uid not in rows, "duplicate Fab listing")
        rows[uid] = record
        require(isinstance(item.get("assets"), list) and item["assets"], "Fab listing has no asset links")
        for link in item["assets"]:
            require(isinstance(link,dict) and all(digest(link.get(k)) for k in ["source","sha256","cooked"]),
                    "invalid Fab credit checksum")
            require(all(isinstance(link.get(k), str) and link[k] for k in ("id", "format")),
                    "invalid Fab credit identity")
            identity = (link.get("id"), link.get("format"),link["cooked"],uid,link["source"],link["sha256"])
            require(identity not in actual, "duplicate Fab credit edge")
            actual.add(identity)
    require(rows == catalog, "missing, stale or conflicting Fab listing")
    require(expected == actual, "missing, stale or conflicting Fab asset credit")
    require(text == credit_blocks(catalog), "credit file has missing, mixed or conflicting attribution blocks")
    return dict(active=len(active), assetsVerified=len(visited), inputEdges=edges, creditEdges=len(expected),
                retainedCollisions=len(retained or {}), distinctArchives=len(archives))


def retained_collisions(recipes, lookup):
    """Bind historical fits to the snapshot kept by the geometry cooker."""
    retained = {}
    for fit, info in recipes.items():
        if info.get("kind") != "collision":
            continue
        for asset in info["info"]["source"].get("assets", []):
            name = asset.get("id")
            require(isinstance(name, str) and name, "invalid fitted source identity")
            current = lookup(name)
            fields = ("digest","author","license")
            if current is not None and all(current.get(k) == asset.get(k) for k in fields):
                continue
            key = f"collision:{fit}/{name}"
            require(key not in retained, "duplicate retained collision source")
            retained[key] = asset
    return retained


def strict_revision(client, revision, ids, world, listings, text):
    """Read metadata and verify immutable cooked blobs through public APIs."""
    require(set(ids) == set(world), "active project and delivered asset sets differ")
    loaded = {}
    metadata = client("project.inspect", revision=revision)
    require(metadata.get("revision") == revision, "unexpected project revision")
    installed = set(metadata["assets"])

    def resolve(name):
        if name not in installed:
            return None
        if name not in loaded:
            result = client("asset.inspect", id=name, revision=revision, verify=True)
            require(result.get("id") == name and result.get("revision") == revision and
                    digest(result.get("sha256")), "could not verify pinned asset")
            record = result["asset"]
            if name in ids:
                require(all(ids[name][k] == record.get(k) for k in
                            ["digest","format","bytes","distribute","license"]),
                        f"{name} has conflicting asset inventory metadata")
            loaded[name] = record
        return loaded[name]

    fits = {}
    prefix = "geometry.output."
    for key in metadata["recipes"]:
        if key.startswith(prefix):
            name = key[len(prefix):]
            item = client("geometry.inspect", id=name, revision=revision)
            require(item.get("revision") == revision and item.get("id") == name, "stale geometry inspection")
            fits[name] = item
    return strict_chains(world, resolve, listings, text, retained_collisions(fits, resolve))


def verified_file(dist, record):
    path = (dist / record["path"]).resolve()
    require(dist.resolve() in path.parents, "delivery contains an external file reference")
    raw = path.read_bytes()
    require(len(raw) == record.get("bytes",len(raw)) and hashlib.sha256(raw).hexdigest() == record["sha256"],
            "delivery file changed after export")
    return raw


def variant_receipts(client, revision, dist, manifest, assets):
    """Recreate used canopy layers from a verified source at this exact revision."""
    receipts = {}
    for key, file in manifest["files"].items():
        if key != "scenery.json" and not key.endswith("/scenery.json"):
            continue
        layers = json.loads(verified_file(dist, file)).get("materials", [])
        for layer in layers:
            owner = layer["id"]
            if not owner.endswith("/leaf-clusters"):
                continue
            parent = owner.rsplit("/", 1)[0]
            src = assets.get(parent, {})
            require(src.get("format") == "surface", f"{owner} lacks a credited surface")
            if owner not in receipts:
                row = client("asset.inspect", revision=revision, id=parent, variants=True)
                require(row.get("id") == parent and row.get("revision") == revision and
                        row["asset"]["digest"] == src["digest"] and digest(row.get("sha256")),
                        f"wrong source for {owner}")
                choices = [v for v in row.get("variants", []) if v["id"] == owner]
                require(len(choices) == 1, f"cannot reproduce {owner} with this engine")
                v = choices[0]
                require(v["kind"] == "leafClusters" and v["version"] == 1 and
                        v["sourceId"] == parent and v["sourceDigest"] == src["digest"],
                        f"invalid recipe for {owner}")
                receipts[owner] = dict(v, sourceSha256=row["sha256"])
            proof = receipts[owner]
            require(proof["digest"] == layer.get("digest") and proof["flags"] == layer["flags"] and
                    any(m["id"] == parent and m["slot"] == proof["sourceSlot"]
                        and m.get("digest") == src["digest"] for m in layers),
                    f"layer {owner} does not match its source in {key}")
    return [receipts[k] for k in sorted(receipts)]


def ui_inventory(dist, manifest, project, ids, credited, strict):
    """Walk the actual package records, including implicit faces in the delivery."""
    files = manifest["files"]
    if strict:
        forbidden = {".otf", ".ttf", ".ttc", ".woff", ".woff2", ".zip"}
        require(not any(Path(p).suffix.lower() in forbidden for k,v in files.items()
                        for p in (k,v["path"])), "source font or archive in game")
    item = files.get("interface.pui")
    if not item:
        return []
    raw = verified_file(dist, item)
    require(raw.startswith(b"PUI0001\n"), "unsupported UI format")
    pos = 8
    def take():
        nonlocal pos
        require(pos+4 <= len(raw), "truncated UI size")
        n = struct.unpack_from("<I",raw,pos)[0]
        pos += n+4
        require(pos <= len(raw), "truncated UI data")
        return raw[pos-n:pos]
    meta = json.loads(take())
    take()  # bytecode
    faces = []
    tables = set("head hhea hmtx maxp GSUB GPOS GDEF cmap kern OS/2 vhea vmtx BASE".split())
    for alias in meta["fonts"]:
        font = take()
        asset = meta["config"]["fonts"].get(alias, "builtin:system")
        if strict:
            require(asset in credited, f"no Fab record for delivered typeface {alias}")
        if not font.startswith(b"UIRG0001"):
            require(not strict, f"native font included for {alias}")
            faces.append(dict(alias=alias,asset=asset,format="native"))
            continue
        record = ids.get(asset)
        require(record and record["format"] == "glyphs", "missing mask asset")
        digest = record["digest"]
        require(len(digest) == 64 and all(c in "abcdef0123456789" for c in digest), "bad glyph digest")
        path = project/".engine"/"blobs"/digest
        if not path.is_file():
            path = project/"assets"/"data"/(digest+".glyphs")
        require(path.read_bytes() == font, f"glyph asset mismatch for {asset}")
        em, count, codes, size = struct.unpack_from("<HHII",font,8)
        layout = font[20:20+size]
        require(len(layout) == size and size >= 12, "invalid shaping header")
        nt = struct.unpack_from(">H",layout,4)[0]
        require(0 < nt <= len(tables) and 12+nt*16 <= size, "invalid shaping directory")
        tags = []
        for j in range(nt):
            tag, _, base, length = struct.unpack_from(">4sIII",layout,12+j*16)
            tag = tag.decode("ascii")
            require(tag in tables and tag not in tags and base+length <= size, "unexpected font payload")
            tags.append(tag)
        at = 20+size+6*codes
        require(count and at+count*8 <= len(font), "truncated glyph metadata")
        mask_bytes = sum(w*h for x,y,w,h in struct.iter_unpack("<hhHH",font[at:at+count*8]))
        require(at+count*8+mask_bytes == len(font), "unexpected data after glyph masks")
        faces.append(dict(alias=alias,asset=asset,format="glyphs",pixelsPerEm=em,
                          glyphs=count,codepoints=codes,shapingTables=tags,maskBytes=mask_bytes))
    for alias,(width,height) in meta["images"]:
        if strict:
            require(meta["config"]["images"][alias] in credited, f"no Fab record for image {alias}")
        require(len(take()) == width*height*4, "UI image size mismatch")
    require(pos == len(raw), "unexpected data after UI records")
    return faces


def audit(folder, binary, fab_only):
    receipt = json.loads((folder / "author.json").read_text())
    dist = Path(receipt["export"])
    raw = (dist / "manifest.json").read_bytes()
    manifest = json.loads(raw)
    revision = receipt["revision"]
    build = receipt["build"]
    name = manifest["project"]
    require(manifest["build"] == build == receipt["verification"]["build"], f"{name} build changed")
    verified = hashlib.sha256(raw).hexdigest()
    require(receipt["verification"]["manifestSha256"] == verified, f"{name} manifest changed")
    state = next((p for p in [folder / "state", folder / "controller"] if p.is_dir()), None)
    c = Client(str(binary), str(state.resolve()) if state else None)
    c.session = receipt["session"]
    ids = {}
    cursor = {}
    seen = set()
    while True:
        page = c("asset.list", revision=revision, limit=128, **cursor)
        if fab_only:
            require(page.get("source") == revision, "unexpected asset inventory revision")
        for row in page["rows"]:
            require(row["id"] not in seen, "duplicate active asset page")
            seen.add(row["id"])
            if row["users"]:
                ids[row["id"]] = row
        if not page.get("cursor"):
            break
        cursor = {"cursor": page["cursor"]}
    if fab_only:
        require(len(seen) == page["total"], "incomplete asset inventory")
    credits = c("fab.credits", revision=revision)
    listings = credits["listings"]
    credited = set()
    credit = manifest["files"].get("credits.txt")
    text = ""
    if credit:
        text = verified_file(dist,credit).decode("utf-8")
    chains = {}
    if fab_only:
        require(credits.get("revision") == revision, "unexpected Fab credits revision")
        world = json.loads(verified_file(dist,manifest["files"]["world.json"]))
        require(world["game"]["id"] == name, "mismatched project in delivered world")
        chains["sourceChains"] = strict_revision(c, revision, ids, world["assets"], listings, text)
        variants = variant_receipts(c, revision, dist, manifest, world["assets"])
        if variants:
            chains["materialVariants"] = variants
    source_digests = set()
    for item in listings:
        url = urlparse(item["url"])
        require(url.scheme=="https" and url.hostname=="www.fab.com" and not url.query
                and url.path.endswith(item["uid"]), "listing URL missing or unexpected")
        require(item["free"] and item["license"] and item["licenseUrl"], f"{name} grant missing")
        for field in ["title","seller","url","license","licenseUrl"]:
            require(item[field] and item[field] in text, f"{name} missing credit for {item['uid']} ({field})")
        for link in item["assets"]:
            require(len(link["source"])==64 and len(link["sha256"])==64, "missing source hash")
            source_digests.add(link["sha256"])
            asset = ids.get(link["id"])
            if asset:
                require(link["cooked"]==asset["digest"] and asset["distribute"],
                        f"{name} inconsistent cooked record for {link['id']}")
                credited.add(link["id"])
    uncovered = sorted(set(ids).difference(credited))
    if fab_only:
        require(not uncovered, f"{name} active non-Fab asset records {uncovered}")
    require(not source_digests.intersection(f.get("sha256","") for f in manifest["files"].values()),
            f"{name} contains an unmodified original archive")
    require(all(".engine" not in Path(f["path"]).parts for f in manifest["files"].values()),
            f"{name} manifest references a private path")
    fonts = ui_inventory(dist, manifest, Path(receipt['project']), ids, credited, fab_only)
    return dict(fonts=fonts,project=name, build=build, revision=revision, manifestSha256=verified,
                assets=[dict(id=i, format=row["format"], digest=row["digest"], bytes=row["bytes"],
                             references=len(row["users"]), fab=i in credited) for i,row in sorted(ids.items())],
                listed=len(credited), other=uncovered, listings=listings, **chains)


def safe(value):
    return str(value).replace("\n"," ").replace("\r"," ").replace("|","&#124;").replace("[","&#91;").replace("]","&#93;").replace("<","&lt;").replace(">","&gt;")
def report(args):
    projects = [audit(folder,args.engine.resolve(),args.fab_only) for folder in args.folders]
    total = sum(len(p["assets"]) for p in projects)
    fab = sum(p["listed"] for p in projects)
    distinct = len(set(item["uid"] for p in projects for item in p["listings"]))
    summary = f"{fab} of {total} active asset records trace to {distinct} distinct Fab listings across {len(projects)} projects."
    doc = ["# Asset provenance", "", summary, "",
           "Counts include prepared models, surfaces, audio, skies, imported typefaces and other referenced project assets. Engine primitives, procedural geometry, shader effects, code, layout and built-in template fonts are outside this count. Each project uses its own revision. Shared sources count once per project in the sections below.", "",
           "Checks match the sealed manifest, credit file and cooked asset digests. The [machine-readable inventory]("+args.out.with_suffix(".json").name+") retains source and cooked checksums. No marketplace cache is included. These checks document traceability and do not establish rights for any other project."]
    for p in projects:
        doc.extend(["", "## " + safe(p["project"]),"",
                    f"Build `{p['build']}` uses {p['listed']} Fab-backed records from {len(p['listings'])} listings. Revision `{p['revision']}`.","",
                    "| Fab listing | Publisher | Terms | Prepared IDs |","|---|---|---|---|"])
        for item in sorted(p["listings"],key=lambda q:q["title"].lower()):
            ids = ", ".join("`"+safe(s["id"])+"`" for s in item["assets"])
            doc.append(f"| [{safe(item['title'])}]({item['url']}) | {safe(item['seller'])} | [{safe(item['license'])}]({item['licenseUrl']}) | {ids} |")
        for variant in p.get("materialVariants", []):
            edges = ", ".join(str(t["edge"]) for t in variant["tiers"])
            doc.extend(["", f"Generated foliage layer `{safe(variant['id'])}` uses `{safe(variant['sourceId'])}` at {edges} pixels. Its source is counted once. The inventory records the generation recipe and the hash of each resolution."])
        for face in p['fonts']:
            if face['format']=='glyphs':
                doc.extend(["", f"The packaged `{safe(face['alias'])}` face uses `{safe(face['asset'])}` with {face['glyphs']} prepared glyph masks at {face['pixelsPerEm']} px/em. Only shaping tables and raster masks are present."])
        if p["other"]:
            doc.extend(["","Other project asset records include " + ", ".join(map(safe,p["other"]))+"."])
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.with_suffix(".md").write_text("\n".join(doc)+"\n")
    args.out.with_suffix(".json").write_text(json.dumps(dict(summary=summary,projects=projects),indent=2,ensure_ascii=False)+"\n")
    print(summary)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folders",type=Path,nargs="+",help="Directories containing author.json")
    parser.add_argument("--engine",type=Path,default=root/"target/release/engine")
    parser.add_argument("--fab-only",action="store_true")
    parser.add_argument("--out",type=Path,required=True,help="Report prefix without extension")
    report(parser.parse_args())
