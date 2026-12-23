#!/usr/bin/env python3
"""Build the desktop player's offline notice from the locked runtime, never game data."""
import argparse
import re
import subprocess
import sys
from pathlib import Path

if __package__:
    from . import browser_notices as common, release_licenses as licenses
else:
    import browser_notices as common
    import release_licenses as licenses

ROOT = Path(__file__).resolve().parents[1]
require = licenses.require


def zig_runtime(prefix=None):
    """Notices of the C runtime that Zig links into a windows-gnu player.

    The linker map is not read. Every notice in the runtime's source that names
    a copyright holder is kept, linked or not.
    """
    if prefix is None:
        try:
            text = subprocess.run(["zig", "env"], capture_output=True, text=True, check=True).stdout
        except (OSError, subprocess.CalledProcessError):
            raise licenses.InventoryError("Zig is required for the notices of a windows-gnu player")
        found = re.search(r'"?lib_dir"?\s*[=:]\s*"([^"]+)"', text)
        require(found, "could not locate Zig's library folder")
        prefix = Path(found[1])
    grant = next((p for p in (prefix.parent / "LICENSE", prefix.parent.parent / "LICENSE") if p.is_file()), None)
    require(grant, "missing Zig license")
    rows = [("Zig compiler runtime", grant.read_bytes())]
    for name, title in [("libcxx", "LLVM C++ library"), ("libcxxabi", "LLVM C++ ABI library"), ("libunwind", "LLVM unwinder")]:
        rows.append((title, (prefix / name / "LICENSE.TXT").read_bytes()))
    mingw = prefix / "libc/mingw"
    rows.append(("MinGW-w64 runtime", (mingw / "COPYING").read_bytes()))
    seen = {}
    for path in sorted(p for p in mingw.rglob("*") if p.suffix in (".c", ".h", ".S") and p.is_file()):
        for comment in re.findall(rb"/\*.*?\*/", path.read_bytes(), re.S):
            if re.search(rb"(?i)copyright\s*(?:\(c\)|\d{4})", comment):
                seen.setdefault(comment, path.relative_to(mingw).as_posix())
    require(len(seen) > 5, "incomplete MinGW-w64 source notices")
    return rows + [("MinGW-w64 " + name, comment) for comment, name in seen.items()]


def render(book, root=ROOT, runtime=()):
    first = common.read(root, "LICENSE")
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
    common.append_text(lines, "PsychoEngine and first-party code", first)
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
        if key != common.LIBRARY:
            lines.append(f"  [{ref(key)}] {key}")
    if runtime:
        lines += ["", "C and C++ runtime", "Linked into the program from Zig's distribution of MinGW-w64 and LLVM."]
        for title, raw in runtime:
            lines.append(f"  [{texts.setdefault(raw, 'N%03d' % (1 + len(texts)))}] {title}")
    lines += ["", "License and attribution texts", "============================="]
    for raw, label in texts.items():
        common.append_text(lines, f"[{label}]", raw)
    if common.LIBRARY in book.files:
        lines += ["", "Rust library copyright and license details",
                  "==========================================",
                  common.render_library(book.files[common.LIBRARY])]
    body = ("\n".join(lines) + "\n").encode()
    require(not licenses.PRIVATE.search(body), "machine path in desktop notices")
    return body, sorted(k for k in open_items if k in used)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", help="Rust target triple of the player. Defaults to the host.")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    book = licenses.collect(args.target)
    body, review = render(book, runtime=zig_runtime() if book.data["target"].endswith("-windows-gnu") else ())
    args.output.write_bytes(body)
    print(licenses.encoded(dict(bytes=len(body), sha256=licenses.digest(body), reviewRequired=review)).decode(), end="")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, licenses.InventoryError) as error:
        sys.exit(str(error))
