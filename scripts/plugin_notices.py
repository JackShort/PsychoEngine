#!/usr/bin/env python3
"""Generate or verify per-plugin notices from local, pinned software license inputs.

Use --from-source to prepare text before packaging, then --registry DIR on
staged archives for the definitive archive-to-notice hash map. No network,
guest execution or modifications to plugin sources, archives or registry.
"""

import argparse
from functools import lru_cache
from html.parser import HTMLParser
import io
import json
from pathlib import Path
import re
import stat
import sys
import zipfile

if __package__:
    from .release_licenses import (InventoryError, REGISTRY, digest, encoded, locked,
                                   portable, require, verify, write)
else:
    from release_licenses import (InventoryError, REGISTRY, digest, encoded, locked,
                                  portable, require, verify, write)

ROOT = Path(__file__).resolve().parents[1]
NAME = "THIRD-PARTY-NOTICES.txt"
SHARED = set("atmosphere character-animation cloth crowds destruction fluids ocean vegetation vehicles".split())
RUST = SHARED | {"audio", "vfx"}
PLUGINS = RUST | {"capacitor", "phase", "rhythm"}
MIB = 1024 * 1024

# Each cook profile pins the Cargo.lock and the sorted list of crate identity,
# SPDX, archive checksum and all (path, notice checksum) pairs. Review changes
# when upgrading a cooker. The main CLI's unrelated dependencies are excluded.
COOK = {
    "shared": ("tools/cookguest/Cargo.lock",
               "79e76c97f3ef13977d6083772d7d7fa30add1b71963f00a4676e58db799efe91",
               "31a71d40b01aeb7711693b6b221d25cac5f3d4b6807fb27115a917e778bbf20c"),
    "vfx": ("plugins/vfx/cook/Cargo.lock",
            "64cfc4e311986748eee004a5aa3244abb272e43a779712ff40442fa934a2f3d2",
            "acc0d50a8821513a8525fe86a5927d8d33da782269bd2d317eaa7812b6bb9bbc"),
    "audio": ("plugins/audio/cook/Cargo.lock",
              "78e45ba4ab29a825de9c146b86be48a8062b96fcd19d0d17aee0de2f0a5212cb",
              "357631efee027463c87cd79ca04bcf67fc36673c7b608c52e9b9dd50476749b9"),
}
RUSTC = "58cf8f9c35b355199727627d07ae34a4e2846d67"
LIBRARY = "rust/COPYRIGHT-library.html"
LIBRARY_FILES = {
    LIBRARY: "5647be074c8edf7339fd863055923a8fc80bc5610a8d4661ec3b767b9d392c27",
    "rust/licenses/Apache-2.0.txt": "074e6e32c86a4c0ef8b3ed25b721ca23aca83df277cd88106ef7177c354615ff",
    "rust/licenses/MIT.txt": "b85dcd3e453d05982552c52b5fc9e0bdd6d23c6f8e844b984a88af32570b0cc0",
}


def read(root, name):
    path = Path(root)
    require(path.is_dir() and not path.is_symlink(), "invalid input directory")
    for part in portable(name).split("/"):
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
    require(digest(raw) == LIBRARY_FILES[LIBRARY], "unrecognized Rust library notice")
    parser = LibraryText()
    parser.feed(raw.decode())
    parser.close()
    parser.flush()
    require((parser.depth, parser.headings, parser.refs, len(parser.texts)) == (0, 141, 264, 66),
            "incomplete Rust library notice")
    for text, ref in parser.texts.items():
        append_text(parser.lines, f"[{ref}] Rust library dependency", text.encode())
    return "\n".join(parser.lines)


def rust_text(source, licenses, group):
    path, lock_pin, inventory_pin = COOK[group]
    raw = read(source, path)
    require(digest(raw) == lock_pin, "review cooker lock change in " + path)
    lock = locked(raw)
    manifest = json.loads(read(licenses, "manifest.json"))

    def checked(name):
        data = read(licenses, name)
        pin = manifest["files"][name]
        require(len(data) == pin["bytes"] and digest(data) == pin["sha256"],
                "notice integrity mismatch for " + name)
        return data

    std = manifest["rust"]
    require(std["commit"] == RUSTC and std["version"] == "1.99.1"
            and sorted(std["notices"]) == sorted(LIBRARY_FILES), "review plugin Rust toolchain")
    libs = {n: checked(n) for n in LIBRARY_FILES}
    require({k: digest(v) for k, v in libs.items()} == LIBRARY_FILES, "changed Rust notices")
    crates = {(r["name"], r["version"]): r for r in manifest["packages"]}
    require(len(crates) == len(manifest["packages"]), "duplicate license record")
    pending = {issue["component"] for issue in manifest["blockers"]}
    lines = ["", "Cooker dependencies", "===================",
             "The list covers every third-party crate in the cooker's lockfile,",
             "including build and target-specific dependencies. Entries may share",
             "identical license texts. Each source hash identifies a crates.io archive.",
             "", path + "  SHA-256 " + lock_pin]
    texts, reviewed = {}, []
    for key, item in sorted(lock.items()):
        if not item.get("source"):
            continue  # First-party crate in the pinned lock.
        component = "-".join(key)
        require(key in crates and component not in pending, "missing or unresolved notices for " + component)
        entry = crates[key]
        require(item["source"] == REGISTRY and item["checksum"] == entry["sourceSha256"]
                and not entry["dirty"] and not entry["embedded"] and entry["notices"],
                "review source inputs for " + component)
        lines.extend(["", component + "  " + entry["license"], "  SHA-256 " + item["checksum"]])
        refs = []
        for name in entry["notices"]:
            data = checked(name)
            refs.append((name, digest(data)))
            ref = texts.setdefault(data, f"C{len(texts) + 1:03d}")
            lines.append(f"  [{ref}] {name}")
        reviewed.append([*key, entry["license"], item["checksum"], refs])
    require(digest(encoded(reviewed)) == inventory_pin, "review changed " + group + " cooker notice set")
    for raw, ref in texts.items():
        append_text(lines, f"[{ref}] Cooker dependency", raw)
    lines.extend(["", "Rust standard library", "=====================",
                  "Rust " + std["version"] + "  " + std["commit"],
                  "The Rust library notices follow in plain text. Identical license",
                  "blocks are printed once and referenced by number.",
                  LIBRARY + "  SHA-256 " + LIBRARY_FILES[LIBRARY]])
    for path, data in libs.items():
        if path != LIBRARY:
            append_text(lines, path, data)
    lines.append(render_library(libs[LIBRARY]))
    return "\n".join(lines)


def profile(plugin):
    pid = plugin["id"]
    require(pid in PLUGINS, "unreviewed plugin")
    require(plugin["license"] in {"MIT", "UNLICENSED"}, "unexpected plugin terms for " + pid)
    require(re.fullmatch(r"\d+\.\d+\.\d+", plugin["version"]), "invalid plugin version for " + pid)
    sim = {"audio": None, "phase": "src/main.wat", "rhythm": "src/main.wat",
           "vfx": "bin/guest.wasm"}.get(pid, "lib/" + pid + ".wasm")
    cook = {"bin/cook.wasm"} if pid in RUST else set()
    tools = plugin.get("authoring", {}).get("tools", {})
    require(plugin["wasm"].get("entry") == sim and {v["entry"] for v in tools.values()} == cook,
            "review module entries for " + pid)
    modules = cook | ({sim} if sim else set())
    require({n for n in plugin["files"] if n.lower().endswith((".wat", ".wasm"))} == modules,
            "review module inventory for " + pid)
    return modules


def notice(source, licenses, plugin, first_party=None):
    """Return prepackaging bytes. Version and archive hash go in the external map."""
    modules = profile(plugin)
    pid = plugin["id"]
    lines = ["PsychoEngine software notices", "Plugin " + pid, "Modules " + ", ".join(sorted(modules))]
    if first_party is not None:
        append_text(lines, "First-party license", first_party)
    if pid in RUST:
        lines.append(rust_text(source, licenses, "shared" if pid in SHARED else pid))
    elif pid == "capacitor":
        lines.extend(["", "This freestanding C example links no third-party runtime library."])
    else:
        lines.extend(["", "This example supplies WebAssembly text without a third-party runtime library."])
    if plugin.get("dependencies"):
        lines.append("Separately installed plugins carry their own notices.")
    data = ("\n".join(lines) + "\n").encode()
    require(len(data) <= 2 * MIB, "plugin notice exceeds file limit")
    return data


def archive_files(registry, row):
    pid = row["id"]
    archive = "archives/" + pid + "-" + row["version"] + ".zip"
    require(pid in PLUGINS and row["archive"] == archive and 0 < row["bytes"] <= 5 * MIB,
            "invalid plugin archive metadata")
    raw = read(registry, archive)
    require(len(raw) == row["bytes"] and digest(raw) == row["sha256"], "archive mismatch for " + pid)
    with zipfile.ZipFile(io.BytesIO(raw)) as z:
        entries = z.infolist()
        require(0 < len(entries) <= 256 and sum(i.file_size for i in entries) <= 4 * MIB,
                "archive exceeds source limits for " + pid)
        require(len({i.filename.casefold() for i in entries}) == len(entries), "duplicate archive entry")
        contents = {}
        for i in entries:
            require(i.filename == i.orig_filename and not i.is_dir()
                    and not stat.S_ISLNK(i.external_attr >> 16) and i.file_size <= 2 * MIB
                    and i.compress_type == zipfile.ZIP_STORED and not i.flag_bits & 1,
                    "unexpected archive member for " + pid)
            contents[portable(i.filename)] = z.read(i)
    plugin = json.loads(contents["plugin.json"])
    require(all(plugin[k] == row[k] for k in ("id", "version", "license", "dependencies"))
            and len(plugin["files"]) + 1 == len(contents)
            and set(plugin["files"]) | {"plugin.json"} == contents.keys(),
            "archive contents differ from metadata for " + pid)
    return plugin, contents


def staged(registry, source):
    rows = json.loads(read(registry, "index.json"))["packages"]
    pins = json.loads(read(source, "index.json"))["packages"]
    approved = {(p["id"], p["version"]): p for p in pins}
    require(len(approved) == len(pins), "ambiguous source index")
    require(len(rows) == len(PLUGINS) and {p["id"] for p in rows} == PLUGINS,
            "expected one staged release for each reviewed plugin")
    for row in rows:
        require(approved.get((row["id"], row["version"])) == row, "staged entry differs from source index")
    archives = Path(registry) / "archives"
    require(not archives.is_symlink() and archives.is_dir()
            and {"archives/" + file.name for file in archives.iterdir() if file.suffix.lower() == ".zip"}
            == {p["archive"] for p in rows}, "unexpected or missing staged ZIP")
    return {p["id"]: p for p in rows}


def build(source, licenses, registry=None, first_party=None):
    """Return a flat mapping suitable for release_licenses.write and verify."""
    files, reports = {}, []
    if first_party is not None:
        require(first_party == read(source, "LICENSE"), "first-party license differs from source")
    rows = staged(registry, source) if registry is not None else {}
    for pid in sorted(PLUGINS):
        source_folder = f"plugins/{pid}/"
        if registry is not None:
            plugin, contents = archive_files(registry, rows[pid])
        else:
            plugin = json.loads(read(source, source_folder + "plugin.json"))
            require(plugin["id"] == pid, "plugin ID mismatch for " + pid)
        data = notice(source, licenses, plugin, first_party)
        stem = pid + "-" + plugin["version"]
        path = stem + "-" + NAME
        files[path] = data
        row = {"id": pid, "version": plugin["version"], "license": plugin["license"],
               "notice": path, "noticeSha256": digest(data), "noticeBytes": len(data), "modules": {}}
        if first_party is not None:
            row["firstPartyLicenseSha256"] = digest(first_party)
        for entry in sorted(profile(plugin)):
            raw = read(source, source_folder + entry)
            if registry is not None:
                require(contents[entry] == raw, "staged module differs from source for " + pid)
            if entry.endswith(".wasm"):
                require(raw.startswith(b"\0asm\x01\0\0\0"), "invalid Wasm header for " + pid)
                markers = set(re.findall(rb"/rustc/([a-f0-9]{40})/", raw))
                require(markers <= ({RUSTC.encode()} if pid in RUST else set()),
                        "review new toolchain for " + pid)
            row["modules"][entry] = digest(raw)
        if pid in RUST:
            lock, pin, _ = COOK["shared" if pid in SHARED else pid]
            row.update(cookLock=lock, cookLockSha256=pin, rustCommit=RUSTC)
        if registry is not None:
            row.update(archive=rows[pid]["archive"], archiveSha256=rows[pid]["sha256"],
                       archiveBytes=rows[pid]["bytes"], embedded=NAME in contents)
            if plugin["license"] == "MIT":
                require("LICENSE" in contents and contents["LICENSE"] == read(source, "LICENSE")
                        and contents["LICENSE"].strip(), "missing or mismatched first-party LICENSE for " + pid)
                require(row["embedded"], "missing embedded notice for " + pid)
                row["licenseSha256"] = digest(contents["LICENSE"])
            if row["embedded"]:
                # The independent companion can include the owner license. A new
                # archive has its own LICENSE and only the third-party text here.
                embedded = notice(source, licenses, plugin) if first_party is not None else data
                require(contents[NAME] == embedded, "mismatched embedded notice for " + pid)
        reports.append(row)
    files["plugin-notices.json"] = encoded({"schema": 1, "staged": registry is not None, "packages": reports})
    return files


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--source", type=Path, default=ROOT)
    cli.add_argument("--licenses", type=Path, required=True, help="verified engine licenses directory")
    cli.add_argument("--output", type=Path, required=True)
    cli.add_argument("--verify", action="store_true", help="compare with an existing notice directory")
    cli.add_argument("--first-party", type=Path, help="also include the source LICENSE in each companion")
    group = cli.add_mutually_exclusive_group(required=True)
    group.add_argument("--registry", type=Path, help="staged registry containing index.json and archives/")
    group.add_argument("--from-source", action="store_true", help="generate notices to embed before packaging")
    args = cli.parse_args(argv)
    try:
        first_party = read(args.first_party.parent, args.first_party.name) if args.first_party else None
        files = build(args.source, args.licenses, args.registry, first_party)
        (verify if args.verify else write)(args.output, files)
    except (InventoryError, OSError, ValueError, TypeError, KeyError, zipfile.BadZipFile) as exc:
        print(f"plugin notices: {exc}", file=sys.stderr)
        return 1
    print(json.dumps({"plugins": len(files) - 1, "verified": args.verify,
                      "staged": args.registry is not None, "sha256": digest(files["plugin-notices.json"])}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
