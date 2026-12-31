"""Package verified web players and captured cover frames for ordinary static hosting."""
import argparse
import hashlib
from html import escape
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from author import root
from release_env import verify as verify_build_paths


def read(path):
    return json.loads(path.read_text())


def digest(path):
    with path.open("rb") as f:
        h = hashlib.sha256()
        for block in iter(lambda: f.read(1024*1024), b""):
            h.update(block)
        return h.hexdigest()


def verify(engine, path):
    run = subprocess.run([engine, "verify", path.resolve()], capture_output=True, text=True, cwd=root, timeout=240)
    if run.returncode:
        raise ValueError(run.stdout[:800] + run.stderr[:500])
    return json.loads(run.stdout)


def check_id(name):
    if not re.fullmatch("[A-Za-z0-9][A-Za-z0-9._-]{0,95}", name):
        raise ValueError("Invalid game or capture ID")
    return name


def copy_game(src, dst, manifest):
    # A local export can share its parent with earlier builds. Follow the
    # current manifest only. Do not transfer projects, sessions or evidence.
    dst.mkdir(parents=True)
    items = [manifest["entry"], *manifest["files"].values(),
             {"path":"manifest.json"}, {"path":"app-"+manifest["build"]+"/manifest.json"}]
    for row in items:
        br = row.get("brotli")
        exts = [".br"] if isinstance(br, dict) and br.get("only") == 1 else (["", ".gz", ".br"] if br else ["", ".gz"])
        # A stream over the host's limit lies there in pieces, and a file in pieces has no other copies.
        cut = br if exts == [".br"] else row
        if isinstance(cut, dict) and cut.get("piece"):
            exts = [exts[0]+"."+str(i) for i in range(-(-cut["bytes"]//cut["piece"]))]
        for ext in exts:
            name = row["path"]+ext
            source = (src/name).resolve(strict=True)
            if Path(name).is_absolute() or ".." in Path(name).parts or src not in source.parents:
                raise ValueError("Unexpected file path")
            dest = dst/name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, dest)


def player(engine, folder, out, meta):
    receipt = read(folder/"author.json")
    if receipt.get("preview") is not False or receipt.get("complete") is not True:
        raise ValueError("Finish an export before packaging " + meta["id"])
    game = check_id(meta["id"])
    build = receipt["build"]
    src = Path(receipt["export"]).resolve(strict=True)
    runs = [(r["name"], r["runner"]) for r in receipt["routes"]]
    pairs = {(name, mode) for name, _ in runs for mode in ("native", "browser")}
    if ".engine" in src.parts or not runs or len(runs) != len(pairs) or set(runs) != pairs or \
        any(r["verdict"]!="pass" for r in receipt["routes"]):
        raise ValueError("Expected an exported game with passing native and browser routes")
    checked = verify(engine, src)
    manifest = read(src/"manifest.json")
    if manifest["project"]!=game or checked["build"]!=build or \
        checked["manifestSha256"]!=receipt["verification"]["manifestSha256"]:
        raise ValueError("Mismatched game or seal in "+game)
    frames = folder.with_name(folder.name+"-device")
    proof = read(frames/"proof.json")
    if proof.get("errors") or not proof["actions"] or \
        any(proof[name]!=receipt[name] for name in ["revision", "build"]):
        raise ValueError("Missing matching input evidence for "+game)
    shot = check_id(meta["cover"])
    state = read(frames/(shot+".json"))
    if state["build"]!=build or state["phase"]!="playing" or not state["tick"]:
        raise ValueError("Use a gameplay frame for "+game)
    src_cover = frames/(shot+".png")
    capture=proof["captures"][shot]
    if capture["build"]!=build or capture["phase"]!=["playing","playing"] or \
        capture["ticks"][1]!=state["tick"] or capture["sha256"]!=digest(src_cover) or \
        capture["stateSha256"]!=digest(frames/(shot+".json")):
        raise ValueError("Captured frame does not match the action log for "+game)
    if src_cover.read_bytes()[:8]!=b"\x89PNG\r\n\x1a\n":
        raise ValueError("A PNG capture is required")
    target = out/"covers"/(game+".png")
    shutil.copyfile(src_cover, target)
    dst = out/"games"/game
    copy_game(src, dst, manifest)
    verify_build_paths(dst/('app-'+build)/'player_bg.wasm')
    result = dict(id=game, build=build, manifestSha256=checked["manifestSha256"], coverSha256=digest(target))
    return result, "credits.txt" in manifest["files"]


def card(index, meta, row, credits):
    game = row["id"]
    link = "games/"+game+"/"
    name = escape(meta["title"])
    credit = ('<a class="credits" href="'+link+'app-'+row["build"]+'/credits.txt">Credits</a>') if credits else ""
    return f"""<article>
      <a class="scene" href="{link}" aria-label="Play {name}">
        <img src="covers/{game}.png" alt="" decoding="async">
        <span class="play"><span aria-hidden="true">▶</span> Play</span>
      </a>
      <div class="copy">
        <div class="index"><span>{index:02d}</span> {escape(meta['category'])}</div>
        <h2><a href="{link}">{name}</a></h2>
        <p>{escape(meta['description'])}</p>
        <div class="links">
          <details><summary>Controls</summary><p>{escape(meta['controls'])}</p></details>
          {credit}
        </div>
      </div>
    </article>"""


def collect(args):
    spec = read(args.spec)
    source = {}
    for path in args.reports:
        folder = path.resolve()
        receipt = read(folder/"author.json")
        key = read(Path(receipt["export"])/"manifest.json")["project"]
        if key in source:
            raise ValueError("Duplicate project in receipts "+key)
        source[key] = folder
    if sorted(source)!=sorted(m["id"] for m in spec["games"]):
        raise ValueError("Supply one matching receipt for each listed game")
    engine = args.engine.resolve()
    dest = args.out.resolve()
    if dest.exists():
        raise FileExistsError("Choose a new directory for this release")
    dest.parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(dir=dest.parent,prefix=".packing-") as tmp:
        base = Path(tmp)/"web"
        (base/"covers").mkdir(parents=True)
        cards, games = [], []
        for i, meta in enumerate(spec["games"],1):
            row, credits = player(engine, source[meta["id"]], base, meta)
            games.append(row)
            cards.append(card(i,meta,row,credits))
        template = (root/"scripts"/"collection.html").read_text()
        # Replace the three template tokens only once, before inserting text.
        tokens = dict(title=escape(spec["title"]), label=escape(spec["label"]), cards="\n".join(cards))
        html = re.sub(r"\{\{(title|label|cards)\}\}", lambda m:tokens[m.group(1)], template)
        index = base/"index.html"
        index.write_text(html)
        info = dict(kind="webgpu-collection", schema=1, indexSha256=digest(index), games=games)
        (base/"collection.json").write_text(json.dumps(info,indent=2)+"\n")
        report = verify(engine, base)
        base.rename(dest)
        print(json.dumps(report,indent=2))


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--engine",type=Path,default=root/"target/release/engine")
    p.add_argument("--spec",type=Path,required=True)
    p.add_argument("--out",type=Path,required=True)
    p.add_argument("reports",type=Path,nargs="+")
    collect(p.parse_args())
