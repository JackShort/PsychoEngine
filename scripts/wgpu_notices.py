#!/usr/bin/env python3
"""List the crates in the graphics library (ffi/wgpu/native) with their license texts.

    python3 -B scripts/wgpu_notices.py          # check licenses/ffi/wgpu-crates.txt
    python3 -B scripts/wgpu_notices.py --write  # write it, and pin it in licenses/third-party.json

Run it after a change to ffi/wgpu/native/Cargo.lock. It needs cargo and the crates.
"""
import hashlib
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "ffi/wgpu/native/Cargo.toml"
CATALOG = ROOT / "licenses/third-party.json"
NAME = "ffi/wgpu-crates.txt"
TEXTS = ("LICEN", "COPYING", "UNLICENSE", "NOTICE")


def linked():
    """Every crate that ends up in the library on some platform, without build tools."""
    args = ["cargo", "metadata", "--format-version", "1", "--locked", "--manifest-path", str(MANIFEST)]
    data = json.loads(subprocess.check_output(args))
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    root = data["resolve"]["root"]
    seen, todo = set(), [root]
    while todo:
        at = todo.pop()
        if at in seen:
            continue
        seen.add(at)
        todo += [d["pkg"] for d in nodes[at]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((p for p in data["packages"] if p["id"] in seen - {root}), key=lambda p: (p["name"], p["version"]))


def render(crates):
    lines = ["Crates in PsychoEngine's graphics library, ffi/wgpu/native, on all platforms.", ""]
    texts = {}
    for p in crates:
        who = ", ".join(a.split("<")[0].strip() for a in p["authors"])
        lines.append(f"{p['name']} {p['version']}  {p['license']}" + (f"  {who}" if who else ""))
        lines.append(f"  {p['repository'] or 'https://crates.io/crates/' + p['name']}")
        folder = Path(p["manifest_path"]).parent
        for f in sorted(folder.iterdir()):
            if f.is_file() and f.name.upper().startswith(TEXTS):
                text = "\n".join(l.rstrip() for l in f.read_text(encoding="utf-8").strip().splitlines())
                texts.setdefault(text, []).append(f"{p['name']} {p['version']}")
    for text, names in sorted(texts.items(), key=lambda t: t[1]):
        lines += ["", "=" * 78, ", ".join(dict.fromkeys(names)), "=" * 78, "", text]
    return ("\n".join(lines) + "\n").encode()


def main():
    made, path = render(linked()), ROOT / "licenses" / NAME
    if "--write" not in sys.argv:
        if not path.is_file() or path.read_bytes() != made:
            sys.exit(f"licenses/{NAME} is out of date: run scripts/wgpu_notices.py --write")
        return
    path.write_bytes(made)
    catalog = json.loads(CATALOG.read_text(encoding="utf-8"))
    catalog["files"][NAME] = {"bytes": len(made), "sha256": hashlib.sha256(made).hexdigest()}
    CATALOG.write_text(json.dumps(catalog, indent=2, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
