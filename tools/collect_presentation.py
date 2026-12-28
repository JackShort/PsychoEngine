#!/usr/bin/env python3
"""Collect local review material. No browser, engine, server or network required."""
import argparse
import array
import base64
import hashlib
import io
import json
import math
from pathlib import Path
import re
import shutil
import struct
import sys
import tempfile
import wave
import zlib


class Invalid(ValueError):
    pass


def need(condition, why):
    if not condition:
        raise Invalid(why)


def strict(x, fields, required=()):
    need(isinstance(x, dict), "expected an object")
    extra = set(x).difference(fields.split())
    need(not extra, "unknown fields " + ", ".join(sorted(extra)))
    need(all(k in x for k in required), "missing required fields")


def unique(pairs):
    d = {}
    for k, v in pairs:
        need(k not in d, f"duplicate JSON key {k}")
        d[k] = v
    return d


def digest(data):
    return hashlib.sha256(data).hexdigest()


def encode(value):
    return json.dumps(value, allow_nan=False, ensure_ascii=True, separators=(",", ":"))


def read(path, limit=32 << 20):
    need(path.is_file() and path.stat().st_size <= limit, f"missing or oversized file {path}")
    return path.read_bytes()


def parse(data):
    obj = json.loads(data, object_pairs_hook=unique)
    encode(obj)  # Reject NaN, infinities and overflow.
    need(isinstance(obj, dict), "expected a JSON object")
    return obj


def sha(s):
    need(isinstance(s, str) and re.fullmatch("[0-9a-f]{64}", s), "invalid SHA-256")
    return s


def ident(s):
    need(isinstance(s, str) and re.fullmatch("[A-Za-z0-9][a-zA-Z0-9_.-]{0,95}", s), "invalid ID")
    return s


def label(s):
    need(isinstance(s, str) and 0 < len(s.strip()) <= 400, "invalid label")
    return s


def number(v):
    need(type(v) in (int, float) and math.isfinite(v) and v >= 0, "expected a nonnegative number")
    return v


def counter(v):
    need(type(v) is int and 0 <= v < 2**53, "expected a nonnegative safe integer")
    return v


def profile(s):
    need(s in ("standard", "compact", "unspecified"), "unknown rendering profile")
    return s


def span(x):
    need(isinstance(x, list) and len(x) == 2 and counter(x[0]) <= counter(x[1]), "invalid interval")
    return x


def png_size(data):
    """Check container structure, CRCs and compressed stream, without rewriting pixels."""
    need(data.startswith(b"\x89PNG\r\n\x1a\n"), "invalid PNG signature")
    pos, size, image, ended = 8, None, bytearray(), False
    while pos < len(data):
        need(pos + 12 <= len(data), "truncated PNG")
        n, kind = struct.unpack_from(">I4s", data, pos)
        end = pos + 8 + n
        need(end + 4 <= len(data), "truncated PNG chunk")
        need(zlib.crc32(data[pos+4:end]) == struct.unpack_from(">I", data, end)[0], "invalid PNG CRC")
        chunk = data[pos+8:end]
        pos = end + 4
        if kind == b"IHDR":
            need(not size and n == 13 and pos == 33, "invalid PNG header")
            w, h, depth, color, comp, filt, inter = struct.unpack(">IIBBBBB", chunk)
            need(w > 0 and h > 0 and w*h <= 16777216 and max(w,h) <= 8192, "PNG dimensions out of range")
            need(comp == filt == inter == 0 and depth == 8 and color in (0, 2, 4, 6),
                 "requires a noninterlaced 8-bit grayscale or RGB PNG, with optional alpha")
            stride = 1 + w*{0:1, 2:3, 4:2, 6:4}[color]
            size = [w, h]
        elif kind == b"IDAT":
            need(size, "PNG data before header")
            image.extend(chunk)
        elif kind == b"IEND":
            need(n == 0 and pos == len(data), "invalid PNG trailer")
            ended = True
        else:
            need(kind[:1].islower() or kind == b"PLTE", "unsupported PNG chunk")
    need(ended and image and size, "incomplete PNG")
    stream = zlib.decompressobj()
    pixels = stream.decompress(image, stride*h+1)
    need(stream.eof and not stream.unused_data and len(pixels) == stride*h
         and all(f <= 4 for f in pixels[::stride]), "invalid PNG stream")
    return size


def media(path, store, expected=None):
    ext = path.suffix.lower()
    need(ext in (".png",".wav",".ogg",".webm",".mp4"), f"unsupported file type {ext}")
    data = read(path, 64 << 20 if ext == ".png" else 256 << 20)
    signature = digest(data)
    if expected is not None:
        need(signature == sha(expected), f"media digest mismatch {path.name}")
    row = dict(sha256=signature, bytes=len(data), file=f"media/{signature}{ext}")
    if ext == ".png":
        row.update(format="image", size=png_size(data))
    elif ext in (".wav",".ogg"):
        need(len(data) > 44 and ((ext == ".wav" and data[:4] == b"RIFF" and data[8:12] == b"WAVE")
             or (ext == ".ogg" and data[:4] == b"OggS")), "unsupported audio header")
        row.update(format="audio")
        if ext == ".wav":
            with wave.open(io.BytesIO(data), "rb") as sound:
                count, rate, channels = sound.getnframes(), sound.getframerate(), sound.getnchannels()
                need(count > 0 and rate > 0 and 1 <= channels <= 8 and sound.getsampwidth() == 2,
                     "expected signed 16-bit PCM WAV")
                peaks = []
                previous, bins = 0, min(360, count)
                for i in range(1, bins+1):
                    end = count*i//bins
                    samples = array.array("h", sound.readframes(end-previous))
                    need(len(samples) == (end-previous)*channels, "truncated WAV")
                    if sys.byteorder == "big":
                        samples.byteswap()
                    peaks.append(max(-min(samples),max(samples)))
                    previous = end
                row.update(rate=rate, channels=channels, duration=count/rate, peaks=peaks)
    else:
        need(len(data) > 32 and ((ext == ".mp4" and data[4:8] == b"ftyp")
             or (ext == ".webm" and data[:4] == b"\x1a\x45\xdf\xa3")), "unsupported video header")
        row.update(format="video")
    out = store / row["file"]
    if not out.exists():
        out.write_bytes(data)
    return row


class Pack:
    def __init__(self, base, store, plan):
        strict(plan, "schema title games collections motions assets requirements")
        need(plan["schema"] == 1 and type(plan["schema"]) is int, "unsupported plan schema")
        self.base, self.store = base, store
        (store/"media").mkdir()
        self.out = dict(schema=1, title=label(plan.get("title", "Presentation review")),
                        human="pending", games={}, collections=[], items=[], missing=[], failed=[])
        self.games = self.out["games"]
        self.keys = set()
        for p in plan.get("games", []):
            strict(p, "id title focus start compare")
            name = ident(p["id"])
            need(name not in self.games, f"duplicate game {name}")
            self.games[name] = dict(title=label(p["title"]), start=ident(p.get("start", "menu")),
                compare=ident(p.get("compare", p.get("start", "menu"))),
                focus=label(p.get("focus", "Check framing, contrast and legibility in motion.")), builds={})
        for entry in plan.get("collections", []):
            self.collection(entry)
        for entry in plan.get("motions", []):
            self.motion(entry)
        for entry in plan.get("assets", []):
            self.extra(entry)
        for req in plan.get("requirements", []):
            strict(req, "game build profile source cases")
            tag = self.tag(req)
            p, source = profile(req["profile"]), req["source"]
            need(source in ("motion","device","image","video","audio","cue"), "unknown required source")
            need(type(req["cases"]) is list and req["cases"], "empty cases")
            for case in req["cases"]:
                if (*tag,p,source,ident(case)) not in self.keys:
                    self.gap(tag, f"Missing {source} case · {case} · {p}")
        need(self.games, "empty plan")
        for g, game in self.games.items():
            if not game["builds"]:
                self.gap((g, None), "No build supplied")
            for b in game["builds"]:
                if not any(i["game"] == g and i["build"] == b for i in self.out["items"]):
                    self.gap((g, b), "No local media supplied")
        self.out["machine"] = "failed" if self.out["failed"] else "incomplete" if self.out["missing"] else "collected"

    def path(self, raw):
        need(isinstance(raw, str) and raw and "://" not in raw and not raw.startswith(("//", "\\\\")),
             "expected a local path")
        return (self.base / raw).resolve()

    def tag(self, data):
        return ident(data["game"]), ident(data["build"])

    def build(self, tag, title=None):
        g, b = tag
        game = self.games.setdefault(g, dict(title=label(title or g), start="menu",
            focus="Check framing, contrast and legibility in motion.", builds={}))
        return game["builds"].setdefault(b, dict(motion={}, routes=[]))

    def gap(self, tag, reason, bad=False):
        row = dict(game=tag[0], build=tag[1], reason=reason)
        bucket = self.out["failed" if bad else "missing"]
        if row not in bucket:
            bucket.append(row)

    def add(self, tag, case, source, p, medium, **meta):
        key = (*tag,profile(p),source,ident(case))
        need(key not in self.keys, f"duplicate case {key}")
        self.keys.add(key)
        self.out["items"].append(dict(game=tag[0], build=tag[1], case=case, source=source, profile=p, **medium, **meta))

    def collection(self, entry):
        strict(entry, "label verification playtests devices cues")
        verification, playtests = [read(self.path(entry[f])) for f in ("verification","playtests")]
        v, t = parse(verification), parse(playtests)
        need(v["kind"] == "webgpu-collection" and t["schema"] == 1, "unsupported evidence version")
        need(sha(v["collectionSha256"]) == sha(t["collection"]) and
             counter(v["verified"]) == counter(t["verifiedFiles"]), "collection mismatch")
        ids = [ident(game["id"]) for game in v["games"]]
        need(ids and len(set(ids)) == len(ids) and set(t["games"]) == set(ids), "game roster mismatch")
        devices = entry["devices"]
        need(isinstance(devices, dict) and set(devices) <= set(ids), "unknown game in devices")
        cues = entry.get("cues", {})
        need(isinstance(cues, dict) and set(cues) <= set(ids), "unknown game in cues")
        self.out["collections"].append(dict(label=label(entry["label"]), browser=label(t["browser"]),
            collection=v["collectionSha256"], verified=v["verified"], verification=digest(verification), playtests=digest(playtests)))
        matched = 0
        for game in v["games"]:
            g, p = game["id"], game["player"]
            tag = (g, ident(p["build"]))
            tcase = t["games"][g]
            need(sha(tcase["manifestSha256"]) == sha(p["manifestSha256"]) and
                 tag[1] == tcase["build"] == tcase["launch"]["build"] and g == tcase["launch"]["id"],
                 f"build or manifest mismatch for {g}")
            need(self.tag(tcase["device"]) == tag and tcase["device"]["revision"] == tcase["revision"],
                 "embedded device build mismatch")
            record = self.build(tag, tcase["launch"]["title"])
            need("collection" not in record, f"duplicate collection for {g}")
            record.update(collection=entry["label"], browser=t["browser"], manifest=p["manifestSha256"],
                          revision=ident(tcase["revision"]), verified=counter(p["verified"]))
            if g in cues:
                spec = cues[g]
                strict(spec, "export names")
                folder = self.path(spec["export"])
                raw = read(folder/"manifest.json")
                listing = parse(raw)
                need(digest(raw) == record["manifest"] and listing["build"] == tag[1], "cue manifest mismatch")
                need(isinstance(spec["names"],list) and spec["names"], "expected cue names")
                for name in spec["names"]:
                    key = "audio/"+ident(name)+".wav"
                    path = folder/("app-"+tag[1])/key
                    if not path.is_file() or key not in listing["files"]:
                        self.gap(tag, "Missing export cue · " + name)
                        continue
                    contents = media(path, self.store, sha(listing["files"][key]["sha256"]))
                    self.add(tag,name,"cue","unspecified",contents)
            if not tcase["routes"]:
                self.gap(tag, "No route records")
            for route in tcase["routes"]:
                checks, comparisons = route["checks"], route["comparisons"]
                name = ident(route["name"])
                need(isinstance(checks, list) and isinstance(comparisons, list), "invalid route checks")
                need(not any(x["name"] == name for x in record["routes"]), "duplicate route")
                comparisons_seen = {v.get("assert") for v in comparisons}
                passes = (bool(checks) and {"native.status","native.receipts","native.recording"} <= comparisons_seen
                          and all(isinstance(x.get("assert"),str) and x.get("pass") is True for x in checks+comparisons)
                          and all(sha(x["observed"]) == sha(x["expected"]) for x in comparisons))
                if not passes:
                    self.gap(tag, f"Route {name} has missing or failed assertions", True)
                matched += int(passes)
                record["routes"].append(dict(name=name, ticks=counter(route["ticks"]), passed=passes,
                    checks=len(checks), comparisons=len(comparisons), state=sha(route["stateDigest"])))
            if g not in devices or not (self.path(devices[g])/"proof.json").is_file():
                self.gap(tag, "No device proof supplied")
                continue
            self.device(tag, record, tcase, self.path(devices[g]))
        if matched != counter(t["matchingRoutes"]):
            self.gap((None, None), "Reported route total disagrees with passing records", True)

    def device(self, tag, record, tcase, root):
        raw = read(root/"proof.json")
        proof = parse(raw)
        need(self.tag(proof) == tag and record["revision"] == proof["revision"], "device build mismatch")
        need(json.dumps(proof,sort_keys=True) == json.dumps(tcase["device"],sort_keys=True),
             "device proof disagrees with playtests")
        record.update(proof=digest(raw), viewport=proof["viewport"], actions=len(proof["actions"]))
        if proof["errors"] != []:
            self.gap(tag, "Device run reported errors", True)
        if not proof["captures"]:
            self.gap(tag, "Empty device proof")
        for case, item in proof["captures"].items():
            ident(case)
            need(item["build"] == tag[1], "capture build mismatch")
            frame, state = root/(case+".png"), root/(case+".json")
            if not frame.is_file() or not state.is_file():
                self.gap(tag, f"Device capture or state missing · {case}")
                continue
            raw = read(state)
            need(digest(raw) == sha(item["stateSha256"]), f"state digest mismatch {case}")
            snapshot = parse(raw)
            need(self.tag(snapshot) == tag, f"state build mismatch {case}")
            if snapshot["errors"] != []:
                self.gap(tag, f"Device errors · {case}", True)
            ticks = span(item["ticks"])
            phases = item["phase"]
            need(type(phases) is list and len(phases) == 2 and snapshot["phase"] == phases[-1] and
                 ticks[0] <= counter(snapshot["tick"]) <= ticks[1], f"state outside capture interval {case}")
            medium = media(frame, self.store, sha(item["sha256"]))
            metrics = snapshot["metrics"]
            audio = snapshot.get("audio", {})
            fields = dict(state=digest(raw), frames=span(item["frames"]), ticks=ticks,
                          phase=ident(snapshot["phase"]), scale=number(metrics["resolution"]["scale"]))
            if "scheduled" in audio:
                fields["scheduled"] = counter(audio["scheduled"])
                fields["dropped"] = counter(audio["dropped"])
            timings = metrics.get("frameMs", {})
            if timings.get("count"):
                fields["timing"] = [counter(timings["count"]), number(timings["p95"])]
            self.add(tag, case, "device", metrics["graphics"].get("profile","unspecified"), medium, **fields)

    def extra(self, entry):
        strict(entry, "game build profile case path sha256 tick note")
        tag = self.tag(entry)
        self.build(tag)
        profile(entry["profile"])
        ident(entry["case"])
        path = self.path(entry["path"])
        sha(entry["sha256"])
        if not path.is_file():
            self.gap(tag, "Missing named media · " + ident(entry["case"]))
            return
        item = media(path, self.store, entry["sha256"])
        opts = {}
        if "tick" in entry:
            opts["ticks"] = [counter(entry["tick"])]*2
        if "note" in entry:
            opts["note"] = label(entry["note"])
        self.add(tag, entry["case"], item["format"], entry["profile"], item, **opts)

    def motion(self, entry):
        strict(entry, "game build label root export profiles")
        tag = self.tag(entry)
        record = self.build(tag)
        need("motionLabel" not in record, "duplicate motion study")
        record["motionLabel"] = label(entry["label"])
        root = self.path(entry["root"])
        profiles = entry.get("profiles", ["standard","compact"])
        need(profiles and set(profiles) <= {"standard","compact"} and len(profiles) == len(set(profiles)),
             "expected distinct motion profiles")
        reference = None
        if "export" in entry:
            manifest = read(self.path(entry["export"])/"manifest.json")
            listing = parse(manifest)
            need(listing["build"] == tag[1], "motion export build mismatch")
            need(record.get("manifest", digest(manifest)) == digest(manifest), "motion manifest mismatch")
            reference = {name:sha(listing["files"][file]["sha256"]) for name, file in
                         [("client","player_bg.wasm"), ("code","orders.venom"), ("scene","world.json"),
                          ("manifest","scenery.json")]}
            record["motionManifest"] = digest(manifest)
            app = self.path(entry["export"]) / ("app-"+tag[1])
            for k, file in (("client","player_bg.wasm"), ("code","orders.venom"),
                            ("scene","world.json"), ("manifest","scenery.json")):
                need(digest(read(app/file,256 << 20)) == reference[k], f"changed motion source {file}")
        record["association"] = "export" if reference is not None else "supplied"
        if (root/"public.json").is_file():
            raw = read(root/"public.json")
            public = parse(raw)
            stamp = public["stamp"]
            need(stamp["build"] == tag[1], "roster stamp build mismatch")
            need(record.get("revision", stamp["revision"]) == stamp["revision"], "roster revision mismatch")
            fixed = ("sameTick","digest","recording","gameCamera","sceneCameras","sameLevel","presentation")
            if not all(public["unchanged"].get(k) is True for k in fixed):
                self.gap(tag, "Diagnostic state changed", True)
            rider, mount = counter(public["pair"]["tag"]), counter(public["hooves"]["tag"])
            if (public["pair"]["mount"] != mount or public["summary"]["allocated"] != len(public["roster"])
                    or not any(r["tag"] == rider and r["mount"] == mount for r in public["roster"])
                    or not any(r["tag"] == mount for r in public["contacts"])):
                self.gap(tag, "Diagnostic roster disagreement", True)
            record.update(stamp=digest(raw), stampTick=counter(stamp["tick"]), rider=rider, mount=mount,
                          stampProfile=profile(stamp["profile"]), stampState=sha(stamp["digest"]))
            if reference is None:
                record["association"] = "stamp only"
            if (root/"pair.png").is_file():
                self.add(tag,"diagnostic","motion",stamp["profile"],media(root/"pair.png",self.store),
                         ticks=[stamp["tick"]]*2, rider=rider, mount=mount)
            else:
                self.gap(tag, "Missing public diagnostic sheet")
        if record["association"] == "supplied":
            self.gap(tag, "Motion build lacks an export or diagnostic stamp")
        elif record.get("collection") and not record.get("motionManifest"):
            self.gap(tag, "Supply the matching export to link motion with collection evidence")
        for p in profiles:
            folder = root/p
            if not (folder/"result.json").is_file():
                self.gap(tag, "Missing motion record · " + p)
                continue
            raw = read(folder/"result.json")
            d = parse(raw)
            need(d["method"]["compact"] is (p == "compact"), "wrong motion profile")
            ids = {k:sha(d["source"][k]) for k in ("client","scene","code","manifest")}
            need(reference is None or reference == ids, "motion source mismatch")
            reference = ids
            t, roster = d["timeline"], d["roster"]
            if record.get("stampProfile") == p:
                saddle = [v for v in d["temporal"] if v["name"] == "saddle"]
                need(len(saddle) == 1 and saddle[0]["tick"] == record["stampTick"],
                     "public diagnostic tick disagrees with the sweep")
            checks = {
                "roster": counter(roster["expected"]) > 0 and
                    roster["expected"] == counter(roster["allocated"]) == counter(t["allocatedUnique"]) and
                    all(roster[k] == [] for k in ("missing","unexpected","duplicates")),
                "contacts": counter(t["hooves"]["samples"]) > 8000 and counter(t["boots"]["samples"]) > 20000 and
                    number(t["hooves"]["p95"]) < .0001 and number(t["boots"]["p95"]) < .002,
                "attachments": t["issues"] == [] and counter(t["motion"]["missingAttachments"]) == 0
                    and number(t["seatMax"]) < .001 and number(t["stirrupMax"]) < .001,
                "replay": d["replay"]["sameRoster"] is True and
                    d["replay"]["end"] == d["replay"]["skipped"] == sha(d["replay"]["digest"]),
                "holds": bool(d["temporal"]) and all(counter(v["invalid"]) == 0 and
                    counter(v["copied"]) == counter(v["pixels"]) > 0 and v["unchanged"] is True and
                    counter(v["motionPixels"]) > 0 and number(v["blend"]["mean"]) < .002 and
                    counter(v["settled"]["above"]) == 0 and counter(v["settled"]["largestRetainedGroup"]) <= 2
                    for v in d["temporal"]),
                "banners": bool(d["banners"]) and all(number(v["visible"]) >= .8 and
                    number(v["contrast"]) > 1.5 and counter(v["matched"]) >= 500 and v["unchanged"] is True
                    for v in d["banners"]),
            }
            for k, ok in checks.items():
                if not ok:
                    self.gap(tag, f"Motion check failed · {p} · {k}", True)
            record["motion"][p] = dict(record=digest(raw), source=ids, checks=checks,
                allocated=roster["allocated"], expected=roster["expected"], samples=counter(t["sampled"]),
                moving=counter(t["movingMounts"]), boots=number(t["boots"]["p95"])*1000,
                hooves=number(t["hooves"]["p95"])*1000, seat=number(t["seatMax"])*1000)
            def capture(case, file, **fields):
                path = folder/(ident(file)+".png")
                if not path.is_file():
                    self.gap(tag, f"Missing motion frame · {case} · {p}")
                    return
                item = media(path, self.store)
                need(item["size"] == [d["source"]["width"],d["source"]["height"]], "motion dimensions mismatch")
                self.add(tag,case,"motion",p,item,**fields)
            for v in d["temporal"]:
                pair = {}
                if v["name"] == "saddle" and p == record.get("stampProfile"):
                    pair = dict(rider=record["rider"],mount=record["mount"])
                capture(v["name"],v["name"],ticks=[counter(v["tick"])]*2,
                    settled=counter(v["settled"]["above"]), motionPixels=counter(v["motionPixels"]),**pair)
            for v in d["banners"]:
                owner = str(counter(v["owner"]))
                capture("formation-"+owner,"standard-"+owner,ticks=[counter(v["tick"])]*2,
                    visible=number(v["visible"]), contrast=number(v["contrast"]))
            for name in ("approach","parent-valley","child-valley"):
                if (folder/(name+".png")).is_file():
                    capture(name,name)


def render(data):
    template = Path(__file__).with_name("presentation.html").read_text(encoding="utf8")
    need(template.count("REVIEW_DATA") == 1, "invalid template")
    js = template.split("<script>")[1].split("</script>")[0]
    signature = base64.b64encode(hashlib.sha256(js.encode()).digest()).decode()
    return template.replace("VIEWER_HASH",signature).replace("REVIEW_DATA", encode(data).replace("<", "\\u003c")).encode()


def check_pack(folder):
    raw = read(folder/"review.json")
    data = parse(raw)
    need(data["schema"] == 1 and data["human"] == "pending", "invalid review metadata")
    need(read(folder/"index.html") == render(data), "viewer or record has changed")
    known = {"index.html", "review.json", "media"}
    missing, failed = data["missing"], data["failed"]
    need(data["machine"] == ("failed" if failed else "incomplete" if missing else "collected"),
         "inconsistent machine summary")
    for item in data["items"]:
        src = item["file"]
        need(re.fullmatch(r"media/[0-9a-f]{64}[.](png|wav|ogg|mp4|webm)", src), "invalid media path")
        need(src.startswith("media/" + sha(item["sha256"]) + "."), "content address mismatch")
        path = folder/src
        need(not path.is_symlink() and path.is_file() and
             path.stat().st_size == item["bytes"] and digest(read(path, 256 << 20)) == item["sha256"],
             f"missing or changed media {src}")
        known.add(src)
    actual = {p.relative_to(folder).as_posix() for p in folder.rglob("*")}
    need(actual == known and not any(p.is_symlink() for p in folder.rglob("*")), "unexpected pack contents")
    return data


def assemble(plan, out):
    need(not out.exists() and not out.is_symlink(), "choose a new output directory")
    out.parent.mkdir(parents=True,exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix=".review-",dir=out.parent))
    try:
        data = Pack(plan.resolve().parent, tmp, parse(read(plan))).out
        (tmp/"index.html").write_bytes(render(data))
        (tmp/"review.json").write_text(json.dumps(data,ensure_ascii=True,allow_nan=False,indent=2)+"\n",
                                       encoding="utf8")
        check_pack(tmp)
        tmp.rename(out)
        return data
    finally:
        if tmp.exists():
            shutil.rmtree(tmp)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("input",type=Path,help="local plan or a pack directory with --check")
    p.add_argument("output",nargs="?",type=Path)
    p.add_argument("--check",action="store_true",help="check pack integrity without collecting again")
    a = p.parse_args()
    if a.check != (a.output is None):
        p.error("supply PLAN OUTPUT or --check PACK")
    try:
        data = check_pack(a.input) if a.check else assemble(a.input, a.output)
        print(encode(dict(machine=data["machine"],human=data["human"],games=len(data["games"]),
            media=len(data["items"]),missing=data["missing"],failed=data["failed"])))
        return {"collected":0,"incomplete":3,"failed":4}[data["machine"]]
    except (OSError,ValueError,KeyError,TypeError,IndexError,OverflowError,zlib.error,wave.Error,EOFError) as exc:
        print(encode(dict(error=str(exc))),file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
