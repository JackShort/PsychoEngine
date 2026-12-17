#!/usr/bin/env python3
"""Build the browser player's offline text from the locked runtime, never game data."""
import argparse
import sys
from pathlib import Path

if __package__:
    from . import plugin_notices as guests, release_licenses as licenses
else:
    import plugin_notices as guests
    import release_licenses as licenses

ROOT = Path(__file__).resolve().parents[1]
require = licenses.require


def render(book, root=ROOT):
    first = guests.read(root, "LICENSE")
    require(first.startswith(b"MIT License\n") and b"Copyright (c) 2026 John Osman-Short\n" in first,
            "review the first-party license change")
    web = {k: p for k, p in licenses.packages(book.data).items()
           if {"web", "web-build"}.intersection(p["uses"])}
    require({"psychoscript", "wasm-bindgen"} <= {p["name"] for p in web.values()},
            "incomplete WebGPU dependency graph")
    lines = ["PsychoEngine WebGPU player", "==========================", "",
             "This notice covers the engine software supplied with the game.",
             "Game content, third-party plugins and imported assets keep their own terms.",
             "First-party plugin code is included under the same MIT license as the engine."]
    guests.append_text(lines, "PsychoEngine and first-party code", first)
    lines += ["", "Dependency index", "================",
              "Each entry identifies the source archive, declared terms and the notices",
              "reproduced below. Build dependencies are included for completeness.",
              "Some source packages contain notices for optional features.", ""]
    texts = {}

    def ref(key):
        raw = book.files[key]
        return texts.setdefault(raw, "N%03d" % (1 + len(texts)))

    for identity, pkg in sorted(web.items()):
        keys = (pkg["notices"] + [r["notice"] for r in pkg["embedded"]]
                + pkg.get("upstream", []) + pkg.get("attributions", []))
        require(keys and pkg["license"] and not pkg.get("sourceArchive"),
                "review web dependency " + identity)
        lines += [f"{identity}  ({pkg['license']})  {', '.join(r for r in pkg['uses'] if r.startswith('web'))}",
                  "  " + pkg["source"], "  SHA-256 " + pkg["sourceSha256"]]
        for path in keys:
            lines.append(f"  [{ref(path)}] {path}")
    lines += ["", "Additional source credits", "=========================",
              "Taffy credits num-traits for no_std float helpers. Wasmi credits",
              "dtolnay’s typeid for a TypeId technique. The WebAssembly parser cites",
              "the validation algorithm in the WebAssembly specification."]
    lines += ["", "Fonts", "====="]
    for font in sorted(book.data["fonts"], key=lambda f: f["face"]):
        lines += [f"{font['face']}  [{ref(font['notice'])}]", *font["copyright"]]
    rust = book.data["rust"]
    require(rust["commit"] == guests.RUSTC and
            {k: licenses.digest(book.files[k]) for k in rust["notices"]} == guests.LIBRARY_FILES,
            "review the Rust library notices for this compiler")
    lines += ["", "Rust " + rust["version"] + " · " + rust["commit"]]
    for key in rust["notices"]:
        if key != guests.LIBRARY:
            lines.append(f"  [{ref(key)}] {key}")
    lines += ["", "License and attribution texts", "============================="]
    for raw, label in texts.items():
        guests.append_text(lines, f"[{label}]", raw)
    lines += ["", "Rust library copyright and license details",
              "==========================================",
              guests.render_library(book.files[guests.LIBRARY])]
    body = ("\n".join(lines) + "\n").encode()
    require(not licenses.PRIVATE.search(body), "machine path in web notices")
    return body


def check(root, book):
    body = render(book, root)
    require(guests.read(root, "web/" + guests.NAME) == body,
            "Web notices differ. Review then run scripts/browser_notices.py --write")
    return body


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="refresh the tracked file after review")
    args = parser.parse_args()
    book = licenses.collect()
    if args.write:
        path = ROOT / "web" / guests.NAME
        require(not path.is_symlink(), "linked browser notice")
        path.write_bytes(render(book))
    body = check(ROOT, book)
    print(licenses.encoded(dict(bytes=len(body), sha256=licenses.digest(body), verified=True)).decode(), end="")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, licenses.InventoryError) as error:
        sys.exit(str(error))
