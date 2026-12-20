#!/usr/bin/env python3
"""Build the desktop player's offline notice from the locked runtime, never game data."""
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
    used = {k: p for k, p in licenses.packages(book.data).items()
            if {"desktop", "desktop-build"}.intersection(p["uses"])}
    require({"psychoscript", "wgpu", "winit", "cpal"} <= {p["name"] for p in used.values()},
            "incomplete desktop dependency graph")
    lines = ["PsychoEngine desktop player for " + book.data["target"],
             "=" * (31 + len(book.data["target"])), "",
             "This notice covers the engine software supplied with the game.",
             "Game content, third-party plugins and imported assets keep their own terms.",
             "First-party plugin code is included under the same MIT license as the engine."]
    guests.append_text(lines, "PsychoEngine and first-party code", first)
    lines += ["", "Dependency index", "================",
              "Each entry identifies the source archive, declared terms and the notices",
              "reproduced below. Build dependencies are included for completeness.",
              "Some source packages contain notices for optional features or other platforms.", ""]
    texts = {}
    open_items = {}
    for blocker in book.data["blockers"]:
        open_items.setdefault(blocker["component"], []).append(blocker["code"])

    def ref(key):
        raw = book.files[key]
        return texts.setdefault(raw, "N%03d" % (1 + len(texts)))

    for identity, pkg in sorted(used.items()):
        keys = (pkg["notices"] + [r["notice"] for r in pkg["embedded"]]
                + pkg.get("upstream", []) + pkg.get("attributions", []))
        require(pkg["license"], "review desktop dependency " + identity)
        lines += [f"{identity}  ({pkg['license']})  {', '.join(r for r in pkg['uses'] if r.startswith('desktop'))}",
                  "  " + pkg["source"], "  SHA-256 " + pkg["sourceSha256"]]
        for path in keys:
            lines.append(f"  [{ref(path)}] {path}")
        if not keys:
            lines.append("  No notice file in the source archive. See the declared terms above.")
        if identity in open_items:
            lines.append("  Open review items: " + ", ".join(sorted(set(open_items[identity]))))
    lines += ["", "Fonts", "====="]
    for font in sorted(book.data["fonts"], key=lambda f: f["face"]):
        lines += [f"{font['face']}  [{ref(font['notice'])}]", *font["copyright"]]
    rust = book.data["rust"]
    lines += ["", "Rust " + rust["version"] + " · " + rust["commit"]]
    for key in rust["notices"]:
        if key != guests.LIBRARY:
            lines.append(f"  [{ref(key)}] {key}")
    lines += ["", "License and attribution texts", "============================="]
    for raw, label in texts.items():
        guests.append_text(lines, f"[{label}]", raw)
    if guests.LIBRARY in book.files:
        lines += ["", "Rust library copyright and license details",
                  "==========================================",
                  guests.render_library(book.files[guests.LIBRARY])]
    body = ("\n".join(lines) + "\n").encode()
    require(not licenses.PRIVATE.search(body), "machine path in desktop notices")
    return body, sorted(k for k in open_items if k in used)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="Rust target triple of the player. Defaults to the host.")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    body, review = render(licenses.collect(args.target))
    args.output.write_bytes(body)
    print(licenses.encoded(dict(bytes=len(body), sha256=licenses.digest(body), reviewRequired=review)).decode(), end="")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, licenses.InventoryError) as error:
        sys.exit(str(error))
