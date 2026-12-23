#!/usr/bin/env python3
"""Build the browser player's offline text from the locked runtime, never game data."""
import argparse
from functools import lru_cache
from html.parser import HTMLParser
import sys
from pathlib import Path

if __package__:
    from . import release_licenses as licenses
else:
    import release_licenses as licenses

ROOT = Path(__file__).resolve().parents[1]
NAME = "THIRD-PARTY-NOTICES.txt"
RUSTC = "58cf8f9c35b355199727627d07ae34a4e2846d67"
LIBRARY = "rust/COPYRIGHT-library.html"
LIBRARY_FILES = {
    LIBRARY: "5647be074c8edf7339fd863055923a8fc80bc5610a8d4661ec3b767b9d392c27",
    "rust/licenses/Apache-2.0.txt": "074e6e32c86a4c0ef8b3ed25b721ca23aca83df277cd88106ef7177c354615ff",
    "rust/licenses/MIT.txt": "b85dcd3e453d05982552c52b5fc9e0bdd6d23c6f8e844b984a88af32570b0cc0",
}
require = licenses.require


def read(root, name):
    path = Path(root)
    require(path.is_dir() and not path.is_symlink(), "invalid input directory")
    for part in licenses.portable(name).split("/"):
        path /= part
        require(not path.is_symlink(), "symlink in " + name)
    require(path.is_file(), "missing input " + name)
    return path.read_bytes()


def append_text(lines, title, raw):
    # Preserve the original UTF-8 text byte for byte, including its line endings.
    text = raw.decode()
    require(text.strip() and "\0" not in text, "invalid text for " + title)
    lines.extend(["", title, "-" * len(title), text])


class LibraryText(HTMLParser):
    """Keep nested file exceptions and map each <pre> to its exact decoded text."""
    def __init__(self):
        super().__init__()
        self.lines, self.texts = [], {}
        self.inline, self.depth, self.pre = "", 0, None
        self.headings = self.refs = 0

    def flush(self):
        if self.inline.strip():
            self.lines.append("  " * self.depth + " ".join(self.inline.split()))
        self.inline = ""

    def handle_starttag(self, tag, attrs):
        if tag in ("b", "a", "code"):
            return
        self.flush()
        if tag in ("h1", "h2", "h3"):
            self.lines.append("")
            self.headings += int(tag == "h3")
        elif tag == "div":
            self.depth += 1
        elif tag == "pre":
            self.pre = ""

    def handle_endtag(self, tag):
        if tag in ("b", "a", "code"):
            return
        self.flush()
        if tag == "div":
            self.depth -= 1
        elif tag == "pre":
            ref = self.texts.setdefault(self.pre, f"R{len(self.texts) + 1:03d}")
            self.lines.append(f"  See [{ref}] below.")
            self.pre = None
            self.refs += 1

    def handle_data(self, data):
        if self.pre is None:
            self.inline += data
        else:
            self.pre += data


@lru_cache(maxsize=1)
def render_library(raw):
    require(licenses.digest(raw) == LIBRARY_FILES[LIBRARY], "unrecognized Rust library notice")
    parser = LibraryText()
    parser.feed(raw.decode())
    parser.close()
    parser.flush()
    require((parser.depth, parser.headings, parser.refs, len(parser.texts)) == (0, 141, 264, 66),
            "incomplete Rust library notice")
    for text, ref in parser.texts.items():
        append_text(parser.lines, f"[{ref}] Rust library dependency", text.encode())
    return "\n".join(parser.lines)


def render(book, root=ROOT):
    first = read(root, "LICENSE")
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
    append_text(lines, "PsychoEngine and first-party code", first)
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
    require(rust["commit"] == RUSTC and
            {k: licenses.digest(book.files[k]) for k in rust["notices"]} == LIBRARY_FILES,
            "review the Rust library notices for this compiler")
    lines += ["", "Rust " + rust["version"] + " · " + rust["commit"]]
    for key in rust["notices"]:
        if key != LIBRARY:
            lines.append(f"  [{ref(key)}] {key}")
    lines += ["", "License and attribution texts", "============================="]
    for raw, label in texts.items():
        append_text(lines, f"[{label}]", raw)
    lines += ["", "Rust library copyright and license details",
              "==========================================",
              render_library(book.files[LIBRARY])]
    body = ("\n".join(lines) + "\n").encode()
    require(not licenses.PRIVATE.search(body), "machine path in web notices")
    return body


def check(root, book):
    body = render(book, root)
    require(read(root, "web/" + NAME) == body,
            "Web notices differ. Review then run scripts/browser_notices.py --write")
    return body


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="refresh the tracked file after review")
    args = parser.parse_args()
    book = licenses.collect()
    if args.write:
        path = ROOT / "web" / NAME
        require(not path.is_symlink(), "linked browser notice")
        path.write_bytes(render(book))
    body = check(ROOT, book)
    print(licenses.encoded(dict(bytes=len(body), sha256=licenses.digest(body), verified=True)).decode(), end="")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, licenses.InventoryError) as error:
        sys.exit(str(error))
